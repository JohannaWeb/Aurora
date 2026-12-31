//! Scripts that page script creates and inserts: fetched, run (in insertion
//! order unless `async`), then `load` or `error` fired at them.
//!
//! <https://html.spec.whatwg.org/multipage/scripting.html#prepare-the-script-element>,
//! for classic scripts. Parser-inserted scripts are run by the page loader
//! instead, except `async` ones ([`parsed`]), and innerHTML never runs scripts, so only elements made with
//! `createElement("script")` start here. External ones load and run later;
//! inline ones run during the insertion that connected them (see
//! [`run_inline`]). Not covered yet: module scripts, clones of unstarted
//! scripts, and inline scripts that get their text from a `textContent` or
//! `text` assignment after being connected empty.

use super::registry::NodeRegistry;
use super::tree::mutation::is_connected_to;
use crate::blitz_document::TextLoad;
use crate::dom::NodePtr;
use std::collections::BTreeMap;
use std::rc::Rc;

#[derive(Default)]
pub(super) struct Scripts {
    /// Script-created scripts that have not started, by node id, with whether
    /// they are still "non-blocking" (async until `async` is set to false).
    unstarted: BTreeMap<u32, bool>,
    /// Started external scripts, in the order they started.
    loading: Vec<LoadingScript>,
    /// Started inline scripts, for the inserting call to run before it
    /// returns.
    inline: Vec<NodePtr>,
    /// The `load` event is due once the `async` scripts of the markup ran.
    load_event_waits: bool,
}

struct LoadingScript {
    node: NodePtr,
    /// `None` when there is nothing to load from, which fails the script.
    load: Option<TextLoad>,
    /// Runs after the in-order scripts that started before it.
    in_order: bool,
    /// The `load` event of the page waits for it.
    delays_load_event: bool,
}

impl LoadingScript {
    fn is_finished(&self) -> bool {
        self.load.as_ref().is_none_or(TextLoad::is_finished)
    }
}

fn child_text(node: &NodePtr) -> String {
    node.read_children(|children| children.iter().filter_map(NodePtr::text).collect())
}

/// `createElement("script")` made `node`.
pub(super) fn created(registry: &Rc<NodeRegistry>, node: &NodePtr) {
    let id = registry.register(node.clone());
    registry.scripts.borrow_mut().unstarted.insert(id, true);
}

/// <https://html.spec.whatwg.org/multipage/scripting.html#dom-script-async>
pub(super) fn is_async(registry: &Rc<NodeRegistry>, node: &NodePtr) -> bool {
    let id = registry.register(node.clone());
    let non_blocking = registry
        .scripts
        .borrow()
        .unstarted
        .get(&id)
        .copied()
        .unwrap_or(false);
    non_blocking || node.attribute("async").is_some()
}

/// Setting `async` from script clears "non-blocking".
pub(super) fn async_set(registry: &Rc<NodeRegistry>, node: &NodePtr) {
    let id = registry.register(node.clone());
    if let Some(non_blocking) = registry.scripts.borrow_mut().unstarted.get_mut(&id) {
        *non_blocking = false;
    }
}

/// Call after inserting `roots`: starts the scripts among them and their
/// descendants that became connected.
pub(super) fn inserted(registry: &Rc<NodeRegistry>, roots: &[NodePtr]) {
    // A script's children changed: one connected empty may now have text.
    for root in roots {
        if let Some(parent) = root.parent().filter(NodePtr::is_script) {
            prepare(registry, &parent);
        }
    }
    for node in roots.iter().flat_map(NodePtr::subtree_with_shadow_trees) {
        if node.is_script() {
            prepare(registry, &node);
        }
    }
}

/// Call after `src` was set: a connected script that has not started starts.
pub(super) fn src_set(registry: &Rc<NodeRegistry>, node: &NodePtr) {
    if node.is_script() {
        prepare(registry, node);
    }
}

fn prepare(registry: &Rc<NodeRegistry>, node: &NodePtr) {
    if !registry.frame_policy.scripts_allowed {
        return;
    }
    let id = registry.register(node.clone());
    let Some(non_blocking) = registry.scripts.borrow().unstarted.get(&id).copied() else {
        return;
    };
    let document = registry.document.borrow().clone();
    if !document.is_some_and(|document| is_connected_to(&document, node)) {
        return;
    }
    if !crate::runner::scripts::is_classic_script_type(node.attribute("type").as_deref()) {
        return;
    }
    let Some(src) = node.attribute("src") else {
        // An inline script with no text stays unstarted until it gets some.
        if !child_text(node).is_empty() {
            let mut scripts = registry.scripts.borrow_mut();
            scripts.unstarted.remove(&id);
            scripts.inline.push(node.clone());
        }
        return;
    };
    registry.scripts.borrow_mut().unstarted.remove(&id);
    let load = (!src.is_empty())
        .then(|| registry.load_script(&src))
        .flatten();
    let in_order = !non_blocking && node.attribute("async").is_none();
    registry.scripts.borrow_mut().loading.push(LoadingScript {
        node: node.clone(),
        load,
        in_order,
        delays_load_event: false,
    });
}

/// The page loader is downloading `node`, an `async` script of the markup.
pub(super) fn parsed(registry: &NodeRegistry, node: NodePtr, load: TextLoad) {
    registry.scripts.borrow_mut().loading.push(LoadingScript {
        node,
        load: Some(load),
        in_order: false,
        delays_load_event: true,
    });
}

/// Everything else that the `load` event waits for is done.
pub(super) fn end_page_load(registry: &NodeRegistry) {
    registry.scripts.borrow_mut().load_event_waits = true;
}

/// Whether the `load` event is still to come, after [`end_page_load`].
pub(super) fn load_event_waits(registry: &NodeRegistry) -> bool {
    registry.scripts.borrow().load_event_waits
}

/// Whether to fire the `load` event now. Says so once.
pub(super) fn take_load_event(registry: &NodeRegistry) -> bool {
    let mut scripts = registry.scripts.borrow_mut();
    let is_due = scripts.load_event_waits && !scripts.loading.iter().any(|it| it.delays_load_event);
    if is_due {
        scripts.load_event_waits = false;
    }
    is_due
}

/// Runs the inline scripts that the last insertion started, in tree order,
/// each as `document.currentScript` and named by the document's URL. Their
/// exceptions are logged and do not reach the inserting call.
pub(super) fn run_inline(scope: &mut v8::PinScope<'_, '_>, registry: &Rc<NodeRegistry>) {
    super::runtime::frames::activate_pending(scope, registry);
    loop {
        let next = {
            let mut scripts = registry.scripts.borrow_mut();
            (!scripts.inline.is_empty()).then(|| scripts.inline.remove(0))
        };
        let Some(node) = next else {
            return;
        };
        let source = child_text(&node);
        let url = super::location::url(registry).to_string();
        let previous = registry.current_script.replace(Some(node));
        {
            v8::tc_scope!(let scope, scope);
            if let Err(error) = super::runtime::compile_and_run_at(scope, &source, Some(&url)) {
                log::warn!(target: "aurora::js", "inserted inline script threw: {error}");
            }
        }
        *registry.current_script.borrow_mut() = previous;
    }
}

/// Whether there is a script to wait for. Until the page loader is done with
/// the others, that doesn't go for `async` ones of the markup.
pub(super) fn has_pending(registry: &NodeRegistry) -> bool {
    let scripts = registry.scripts.borrow();
    scripts.load_event_waits || scripts.loading.iter().any(|it| !it.delays_load_event)
}

pub(super) fn has_ready(registry: &NodeRegistry) -> bool {
    let scripts = registry.scripts.borrow();
    let first_in_order = scripts.loading.iter().find(|script| script.in_order);
    scripts
        .loading
        .iter()
        .any(|script| !script.in_order && script.is_finished())
        || first_in_order.is_some_and(LoadingScript::is_finished)
}

/// Takes the scripts that may run now, in order, with their source or why
/// they failed: async ones that finished, and finished in-order ones not
/// waiting on an earlier in-order one.
pub(super) fn take_ready(registry: &NodeRegistry) -> Vec<(NodePtr, Result<String, String>)> {
    let mut ready = Vec::new();
    let mut blocked = false;
    registry.scripts.borrow_mut().loading.retain(|script| {
        let finished = script.is_finished();
        if script.in_order && (blocked || !finished) {
            blocked = true;
            return true;
        }
        if !finished {
            return true;
        }
        let result = match &script.load {
            Some(load) => load.take().unwrap_or_else(|| Err("taken twice".into())),
            None => Err("no URL to load".into()),
        };
        ready.push((script.node.clone(), result));
        false
    });
    ready
}
