//! `HTMLMediaElement`: connects the steps in [`crate::media::element`] to the
//! DOM, script and the player.
//!
//! State belongs to the node, not to its script object, so markup loads and
//! plays without script. Two kinds of work wait for a moment when script can
//! run: DOM changes until the DOM call that made them returns
//! ([`run_pending`]), and the spec's "await a stable state" until a microtask.

mod callbacks;
mod error;
mod mse;
mod resource;
mod tasks;

use super::node_create::{NODE_ID, private_key};
use super::registry::NodeRegistry;
use super::tree::mutation::{is_connected_to, is_in_template_contents};
use crate::dom::{Node, NodePtr};
use crate::media::element::{Effect, MediaElement, MediaError, NetworkState, PlayerCommand};
use crate::media::mse::MediaTickUpdate;
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

pub(super) use callbacks::{
    buffered_get, error_get, play, played_get, seekable_get, src_object_get, src_object_set,
    video_playback_quality,
};

pub(super) type Steps = MediaElement<v8::Global<v8::PromiseResolver>>;

pub(super) struct Element {
    node: NodePtr,
    pub(super) steps: Steps,
    /// What was chosen to load, until it is.
    resource: Option<resource::Resource>,
    /// The attached `MediaSource`.
    media_source: Option<v8::Global<v8::Object>>,
    src_object: Option<v8::Global<v8::Object>>,
    /// The last error script saw, and its object.
    error: Option<(MediaError, v8::Global<v8::Object>)>,
    /// The `<source>` being tried, and its place among the children.
    source: Option<(NodePtr, usize)>,
}

/// A change to the DOM that a media element reacts to.
enum Change {
    /// A media element with something to load was parsed, created or inserted.
    Appeared(NodePtr),
    SrcSet(NodePtr),
    /// A `<source>` child was added to this media element.
    SourceAdded(NodePtr),
    Removed(u32),
}

/// Steps that await a stable state, by element.
enum Stable {
    Select(u32, u64),
    Removed(u32),
}

/// The document's media elements, by node id.
#[derive(Default)]
pub(super) struct MediaElements {
    elements: RefCell<BTreeMap<u32, Element>>,
    changes: RefCell<VecDeque<Change>>,
    stable: RefCell<VecDeque<Stable>>,
}

impl MediaElements {
    /// Whether DOM changes wait for [`run_pending`].
    pub(super) fn has_pending(&self) -> bool {
        !self.changes.borrow().is_empty() || !self.stable.borrow().is_empty()
    }
}

/// Install `MediaError`, and what the engine's scripts and the event loop
/// call.
pub(super) fn install(scope: &mut v8::PinScope<'_, '_>) {
    let global = scope.get_current_context().global(scope);
    error::install(scope, global);
    mse::install(scope);
    tasks::install(scope);
}

fn is_media(node: &NodePtr) -> bool {
    matches!(&*node.borrow(), Node::Element(el) if matches!(el.tag_name.as_str(), "video" | "audio"))
}

fn attribute(node: &NodePtr, name: &str) -> Option<String> {
    node.borrow().as_element()?.attributes.get(name).cloned()
}

/// Call `f` with the element's state. Changing `steps` is for [`run`].
pub(super) fn with_element<R>(
    registry: &NodeRegistry,
    node: &NodePtr,
    f: impl FnOnce(&mut Element) -> R,
) -> R {
    let id = registry.register(node.clone());
    let mut elements = registry.media.elements.borrow_mut();
    let element = elements.entry(id).or_insert_with(|| Element {
        node: node.clone(),
        steps: Steps::new(attribute(node, "muted").is_some()),
        resource: None,
        media_source: None,
        src_object: None,
        error: None,
        source: None,
    });
    f(element)
}

/// Run `steps` on the element's state, then do what they left to do.
fn run<R>(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    id: u32,
    steps: impl FnOnce(&mut Steps) -> R,
) -> Option<R> {
    let (result, effects) = {
        let mut elements = registry.media.elements.borrow_mut();
        let element = elements.get_mut(&id)?;
        let result = steps(&mut element.steps);
        (result, element.steps.take_effects())
    };
    for effect in effects {
        match effect {
            Effect::Schedule(task) => tasks::schedule(scope, id, task),
            Effect::Settle(plays, error) => tasks::settle(scope, plays, error),
            Effect::SelectResource(selection) => {
                await_stable_state(scope, registry, Stable::Select(id, selection));
            }
            Effect::Fetch => resource::fetch(registry, id),
            Effect::Detach => resource::detach(scope, registry, id),
            Effect::Autoplay => {
                if has_attribute(registry, id, "autoplay") {
                    run(scope, registry, id, Steps::autoplay);
                }
            }
            Effect::Player(command) => control_player(registry, id, command),
        }
    }
    Some(result)
}

/// Like [`run`], for an element that may have no state yet.
pub(super) fn run_on<R>(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    steps: impl FnOnce(&mut Steps) -> R,
) -> R {
    with_element(registry, node, |_| ());
    let id = registry.register(node.clone());
    run(scope, registry, id, steps).expect("the element has state")
}

fn node_of(registry: &NodeRegistry, id: u32) -> Option<NodePtr> {
    let elements = registry.media.elements.borrow();
    elements.get(&id).map(|element| element.node.clone())
}

fn has_attribute(registry: &NodeRegistry, id: u32, name: &str) -> bool {
    node_of(registry, id).is_some_and(|node| attribute(&node, name).is_some())
}

fn control_player(registry: &NodeRegistry, id: u32, command: PlayerCommand) {
    let mut players = registry.media_players.borrow_mut();
    // Loading starts the player, with the settings of that moment.
    let Some(player) = players.get_mut(&id) else {
        return;
    };
    let now = crate::clock::now();
    match command {
        PlayerCommand::Play => player.play(now),
        PlayerCommand::Pause => player.pause(now),
        PlayerCommand::Seek(time) => player.seek(time, now),
        PlayerCommand::Rate(rate) => player.set_playback_rate(rate, now),
        PlayerCommand::Volume(volume) => player.set_volume(volume),
        PlayerCommand::Muted(muted) => player.set_muted(muted),
    }
}

/// Follow what the player of element `id` reports.
pub(super) fn follow_player(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    id: u32,
    update: &MediaTickUpdate,
) {
    let looping = has_attribute(registry, id, "loop");
    run(scope, registry, id, |steps| steps.follow(update, looping));
}

// --- DOM changes -----------------------------------------------------------

fn changed(registry: &NodeRegistry, change: Change) {
    registry.media.changes.borrow_mut().push_back(change);
}

/// `node` got its script object, which for `cloneNode`, `new Audio(url)` and
/// the like is the first sign of it.
pub(super) fn created(registry: &NodeRegistry, node: &NodePtr) {
    if is_media(node) {
        // The `muted` attribute counts now, and not when it is set later.
        with_element(registry, node, |_| ());
        appeared(registry, node);
    }
}

fn appeared(registry: &NodeRegistry, node: &NodePtr) {
    // Checked now: a `src` set later is a change of its own.
    if attribute(node, "src").is_some() || resource::next_source(node, 0).is_some() {
        changed(registry, Change::Appeared(node.clone()));
    }
}

/// Call after inserting `roots`.
pub(super) fn inserted(registry: &NodeRegistry, roots: &[NodePtr]) {
    for root in roots {
        let is_source =
            matches!(&*root.borrow(), Node::Element(el) if el.tag_name.as_str() == "source");
        if is_source && let Some(parent) = crate::dom::parent_ptr(root).filter(is_media) {
            changed(registry, Change::SourceAdded(parent));
        }
    }
    let mut stack: Vec<NodePtr> = roots.to_vec();
    while let Some(node) = stack.pop() {
        if is_media(&node) {
            appeared(registry, &node);
        }
        match &*node.borrow() {
            Node::Document { children, .. } => stack.extend(children.iter().cloned()),
            Node::Element(el) => {
                stack.extend(el.shadow_root.iter().cloned());
                stack.extend(el.children.iter().cloned());
            }
            _ => {}
        }
    }
}

/// Call before removing `root`.
pub(super) fn removing(registry: &NodeRegistry, root: &NodePtr) {
    let elements = registry.media.elements.borrow();
    let document = registry.document.borrow();
    for (&id, element) in elements.iter().filter(|(_, el)| !el.steps.paused) {
        if is_connected_to(root, &element.node)
            && document
                .as_ref()
                .is_some_and(|document| is_connected_to(document, root))
        {
            changed(registry, Change::Removed(id));
        }
    }
}

/// Call after `src` was set, even to the same value.
pub(super) fn src_set(registry: &NodeRegistry, node: &NodePtr) {
    if is_media(node) {
        changed(registry, Change::SrcSet(node.clone()));
    }
}

/// React to DOM changes. Call when script can run, but before script that
/// made a change goes on.
pub(super) fn run_pending(scope: &mut v8::PinScope<'_, '_>, registry: &Rc<NodeRegistry>) {
    loop {
        let change = registry.media.changes.borrow_mut().pop_front();
        match change {
            None => return,
            Some(Change::Removed(id)) => await_stable_state(scope, registry, Stable::Removed(id)),
            Some(Change::Appeared(node) | Change::SrcSet(node) | Change::SourceAdded(node))
                if is_in_template_contents(&node) => {}
            Some(Change::SrcSet(node)) => {
                run_on(scope, registry, &node, |steps| steps.load(false));
            }
            Some(Change::Appeared(node)) => select_if_empty(scope, registry, &node),
            Some(Change::SourceAdded(node)) => {
                if run_on(scope, registry, &node, Steps::source_added) {
                    let id = registry.register(node);
                    resource::try_next_source(scope, registry, id);
                } else if attribute(&node, "src").is_none() {
                    select_if_empty(scope, registry, &node);
                }
            }
        }
    }
}

fn select_if_empty(scope: &mut v8::PinScope<'_, '_>, registry: &Rc<NodeRegistry>, node: &NodePtr) {
    run_on(scope, registry, node, |steps| {
        if steps.network_state == NetworkState::Empty {
            steps.select_resource();
        }
    });
}

fn await_stable_state(scope: &mut v8::PinScope<'_, '_>, registry: &NodeRegistry, steps: Stable) {
    registry.media.stable.borrow_mut().push_back(steps);
    if let Some(callback) = super::internals::hook(scope, tasks::STABLE_STATE) {
        scope.enqueue_microtask(callback);
    }
}

/// Run the steps that awaited a stable state.
pub(super) fn run_stable_steps(scope: &mut v8::PinScope<'_, '_>, registry: &Rc<NodeRegistry>) {
    loop {
        let steps = registry.media.stable.borrow_mut().pop_front();
        match steps {
            None => return,
            Some(Stable::Select(id, selection)) => {
                resource::select(scope, registry, id, selection);
            }
            Some(Stable::Removed(id)) => {
                let document = registry.document.borrow().clone();
                let is_connected = document
                    .zip(node_of(registry, id))
                    .is_some_and(|(document, node)| is_connected_to(&document, &node));
                if !is_connected {
                    run(scope, registry, id, Steps::stop);
                }
            }
        }
    }
}

/// The media element a script object stands for.
fn element_id(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<v8::Value>) -> Option<u32> {
    let key = private_key(scope, NODE_ID);
    let id = value.to_object(scope)?.get_private(scope, key)?;
    id.uint32_value(scope).filter(|&id| id > 0)
}

fn wrapper<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    registry: &Rc<NodeRegistry>,
    id: u32,
) -> Option<v8::Local<'s, v8::Object>> {
    let node = node_of(registry, id)?;
    let document = registry.document.borrow().clone()?;
    Some(super::node_create::create_js_node(
        scope, node, registry, &document,
    ))
}
