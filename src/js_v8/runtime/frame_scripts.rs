//! Script and readiness tasks for child documents.
use std::rc::Rc;

use crate::dom::{Node, NodePtr};
use crate::js_v8::{internals, script_load};

use super::{NodeRegistry, frames::Frame};

pub(super) fn prepare(registry: &Rc<NodeRegistry>, document: &NodePtr) {
    let mut nodes = vec![document.clone()];
    while let Some(node) = nodes.pop() {
        let borrowed = node.borrow();
        match &*borrowed {
            Node::Element(element) => {
                if element.tag_name == "script" {
                    script_load::created(registry, &node);
                    script_load::async_set(registry, &node);
                }
                nodes.extend(element.children.iter().rev().cloned());
            }
            Node::Document { children, .. } => nodes.extend(children.iter().rev().cloned()),
            _ => {}
        }
    }
    script_load::inserted(
        registry,
        &crate::js_v8::node_create::child_nodes_of(document),
    );
}

pub(super) fn run(isolate: &mut v8::OwnedIsolate, frame: &Frame) -> bool {
    let registry = &frame.registry;
    if registry.ready_state.get() == "complete" && !script_load::has_ready(registry) {
        return false;
    }
    v8::scope_with_context!(let scope, &mut *isolate, &frame.context);
    script_load::run_inline(scope, registry);
    let global = scope.get_current_context().global(scope);
    let hook = internals::hook(scope, "__aurora_fire_load_event__");
    let ready = script_load::take_ready(registry);
    for (node, source) in &ready {
        let loaded = source.is_ok();
        if let Ok(source) = source {
            let previous = registry.current_script.replace(Some(node.clone()));
            v8::tc_scope!(let scope, scope);
            let url = registry.url.borrow().to_string();
            if let Err(error) = super::compile_and_run_at(scope, source, Some(&url)) {
                log::warn!(target: "aurora::js", "iframe script: {error}");
            }
            registry.current_script.replace(previous);
        }
        let document = registry.document.borrow().clone();
        if let Some(hook) = hook
            && let Some(document) = document
        {
            v8::tc_scope!(let scope, scope);
            let element =
                crate::js_v8::node_create::create_js_node(scope, node.clone(), registry, &document);
            let loaded = v8::Boolean::new(scope, loaded);
            hook.call(scope, global.into(), &[element.into(), loaded.into()]);
        }
    }
    let mut progressed = !ready.is_empty();
    if registry.ready_state.get() == "loading" && !script_load::has_pending(registry) {
        registry.ready_state.set("interactive");
        dispatch_readiness(scope, global, "DOMContentLoaded");
        progressed = true;
    }
    if registry.ready_state.get() == "interactive"
        && !script_load::has_pending(registry)
        && !super::frames::has_pending_loads(registry)
    {
        registry.ready_state.set("complete");
        dispatch_readiness(scope, global, "load");
        progressed = true;
    }
    progressed
}

fn dispatch_readiness(scope: &mut v8::PinScope<'_, '_>, global: v8::Local<v8::Object>, name: &str) {
    if let Some(hook) = internals::hook(scope, "__aurora_iframe_readiness__") {
        v8::tc_scope!(let scope, scope);
        let name = super::v8_str(scope, name);
        hook.call(scope, global.into(), &[name.into()]);
    }
}
