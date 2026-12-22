//! Resource selection and fetching:
//! <https://html.spec.whatwg.org/multipage/media.html#concept-media-load-algorithm>.

use super::{Steps, attribute, has_attribute, mse, node_of, run};
use crate::dom::NodePtr;
use crate::js_v8::dom_impl::fire_event;
use crate::js_v8::internals;
use crate::js_v8::media_source::can_play_type;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;
use crate::media::direct::{MediaAccess, MediaResource};
use crate::media::element::Task;
use std::rc::Rc;

pub(super) enum Resource {
    MediaSource(v8::Global<v8::Object>),
    /// A URL, or the contents of a `Blob`.
    File(MediaResource),
}

/// The rest of the resource selection algorithm, in a stable state.
pub(super) fn select(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    id: u32,
    selection: u64,
) {
    let chosen = {
        let elements = registry.media.elements.borrow();
        let element = elements
            .get(&id)
            .filter(|element| element.steps.is_selecting(selection));
        element.map(|element| (element.node.clone(), element.src_object.clone()))
    };
    let Some((node, src_object)) = chosen else {
        return;
    };
    if let Some(object) = src_object {
        run(scope, registry, id, |steps| steps.resource_selected(false));
        let object = v8::Local::new(scope, object);
        let resource = from_object(scope, object);
        start(scope, registry, id, String::new(), resource);
    } else if let Some(src) = attribute(&node, "src") {
        run(scope, registry, id, |steps| steps.resource_selected(false));
        match resolve(scope, registry, &src) {
            Some((url, resource)) => start(scope, registry, id, url, resource),
            None => fail(scope, registry, id, "Empty or invalid src attribute"),
        }
    } else if let Some(source) = next_source(&node, 0) {
        run(scope, registry, id, |steps| steps.resource_selected(true));
        try_source(scope, registry, id, source);
    } else {
        run(scope, registry, id, Steps::no_resource);
    }
}

fn fail(scope: &mut v8::PinScope<'_, '_>, registry: &Rc<NodeRegistry>, id: u32, message: &str) {
    run(scope, registry, id, |steps| steps.load_failed(message));
}

/// What `url` names, and the URL for `currentSrc`.
fn resolve(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    url: &str,
) -> Option<(String, Resource)> {
    if url.trim().is_empty() {
        return None;
    }
    let resolve = internals::hook(scope, "__aurora_resolve_object_url__")?;
    let undefined = v8::undefined(scope).into();
    let key = v8_str(scope, url).into();
    if let Some(object) = resolve
        .call(scope, undefined, &[key])
        .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
    {
        return Some((url.to_string(), from_object(scope, object)));
    }
    let url = String::from(registry.base_url().join(url).ok()?);
    let resource = Resource::File(MediaResource::Url(url.clone()));
    Some((url, resource))
}

/// A `Blob` or `MediaSource`.
fn from_object(scope: &mut v8::PinScope<'_, '_>, object: v8::Local<v8::Object>) -> Resource {
    match mse::blob_bytes(scope, object) {
        Some(bytes) => Resource::File(MediaResource::Bytes(bytes.into())),
        None => Resource::MediaSource(v8::Global::new(scope, object)),
    }
}

/// Load `resource`, or leave it for `play()`.
fn start(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    id: u32,
    url: String,
    resource: Resource,
) {
    let is_media_source = matches!(resource, Resource::MediaSource(_));
    if let Some(element) = registry.media.elements.borrow_mut().get_mut(&id) {
        element.resource = Some(resource);
    }
    let preload_none = node_of(registry, id)
        .and_then(|node| attribute(&node, "preload"))
        .is_some_and(|preload| preload.eq_ignore_ascii_case("none"));
    let autoplay = has_attribute(registry, id, "autoplay");
    run(scope, registry, id, |steps| {
        steps.current_src = url;
        if is_media_source {
            steps.queue(Task::Attach);
        } else {
            steps.fetch(preload_none, autoplay);
        }
    });
}

/// Start loading the chosen file.
pub(super) fn fetch(registry: &NodeRegistry, id: u32) {
    let mut elements = registry.media.elements.borrow_mut();
    let Some(element) = elements.get_mut(&id) else {
        return;
    };
    let Some(Resource::File(resource)) = element.resource.take() else {
        return;
    };
    let access = MediaAccess {
        capabilities: registry.capabilities.borrow().clone(),
        document_url: registry.url.borrow().to_string(),
    };
    let mut players = registry.media_players.borrow_mut();
    let player = players.entry(id).or_default();
    player.load(resource, access, !element.steps.paused);
    apply_settings(player, &element.steps);
}

fn apply_settings(player: &mut crate::media::mse::MseMediaPlayer, steps: &Steps) {
    player.set_volume(steps.volume);
    player.set_muted(steps.muted);
    player.set_playback_rate(steps.rate, crate::clock::now());
}

/// <https://w3c.github.io/media-source/#mediasource-attach>
pub(super) fn attach(scope: &mut v8::PinScope<'_, '_>, registry: &Rc<NodeRegistry>, id: u32) {
    let source = {
        let mut elements = registry.media.elements.borrow_mut();
        let Some(element) = elements.get_mut(&id) else {
            return;
        };
        let Some(Resource::MediaSource(source)) = element.resource.take() else {
            return;
        };
        let mut players = registry.media_players.borrow_mut();
        let player = players.entry(id).or_default();
        player.attach_media_source(!element.steps.paused);
        apply_settings(player, &element.steps);
        element.media_source = Some(source.clone());
        source
    };
    let source = v8::Local::new(scope, source);
    let selection = selection(registry, id);
    let attached = mse::attach(scope, registry, id, source);
    // Attaching fires `sourceopen`, whose listeners can load something else.
    if !attached && selection == self::selection(registry, id) {
        if let Some(element) = registry.media.elements.borrow_mut().get_mut(&id) {
            element.media_source = None;
        }
        fail(scope, registry, id, "The MediaSource cannot be attached");
    }
}

/// Stop loading and playing whatever is loaded.
pub(super) fn detach(scope: &mut v8::PinScope<'_, '_>, registry: &NodeRegistry, id: u32) {
    let source = {
        let mut elements = registry.media.elements.borrow_mut();
        elements.get_mut(&id).and_then(|element| {
            element.resource = None;
            element.source = None;
            element.media_source.take()
        })
    };
    if let Some(source) = source {
        let source = v8::Local::new(scope, source);
        mse::detach(scope, source);
    }
    if let Some(player) = registry.media_players.borrow_mut().get_mut(&id) {
        player.reset();
    }
}

fn selection(registry: &NodeRegistry, id: u32) -> Option<u64> {
    let elements = registry.media.elements.borrow();
    elements.get(&id).map(|element| element.steps.selection())
}

// --- <source> children -----------------------------------------------------

/// The first `<source>` among the children from index `from` on.
pub(super) fn next_source(media: &NodePtr, from: usize) -> Option<(NodePtr, usize)> {
    let media = media.borrow();
    let children = &media.as_element()?.children;
    let mut rest = children.iter().enumerate().skip(from);
    rest.find_map(|(index, child)| {
        let is_source = child.borrow().as_element()?.tag_name == "source";
        is_source.then(|| (child.clone(), index))
    })
}

fn try_source(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    id: u32,
    source: (NodePtr, usize),
) {
    let node = source.0.clone();
    if let Some(element) = registry.media.elements.borrow_mut().get_mut(&id) {
        element.source = Some(source);
    }
    let is_playable = attribute(&node, "type").is_none_or(|mime| !can_play_type(&mime).is_empty());
    let resolved = attribute(&node, "src")
        .filter(|_| is_playable)
        .and_then(|src| resolve(scope, registry, &src));
    match resolved {
        Some((url, resource)) => start(scope, registry, id, url, resource),
        None => fail(scope, registry, id, "Unusable <source>"),
    }
}

/// The current `<source>` did not work: say so, and try the next one.
pub(super) fn source_failed(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    id: u32,
) {
    let source = {
        let elements = registry.media.elements.borrow();
        elements.get(&id).and_then(|element| element.source.clone())
    };
    let Some((source, _)) = source else {
        return;
    };
    let before = selection(registry, id);
    fire_event(scope, registry, &source, "error");
    // The listener may have loaded something else.
    if before == selection(registry, id) {
        try_next_source(scope, registry, id);
    }
}

/// Try the `<source>` after the one tried last, or wait for one to be added.
pub(super) fn try_next_source(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    id: u32,
) {
    let next = {
        let elements = registry.media.elements.borrow();
        elements.get(&id).and_then(|element| {
            let media = element.node.borrow();
            let children = &media.as_element()?.children;
            let from = element.source.as_ref().map_or(0, |(last, index)| {
                // If it was removed, whatever took its place is next.
                let position = children.iter().position(|child| Rc::ptr_eq(child, last));
                position.map_or(*index, |position| position + 1)
            });
            next_source(&element.node, from)
        })
    };
    match next {
        Some(source) => try_source(scope, registry, id, source),
        None => {
            run(scope, registry, id, Steps::await_source);
        }
    }
}
