//! Event handler content attributes (`onclick="..."`): their text becomes a
//! function when the handler is first asked for.
//! <https://html.spec.whatwg.org/multipage/webappapis.html#getting-the-current-value-of-the-event-handler>

use v8::script_compiler::{CompileOptions, NoCacheReason, Source, compile_function};

use crate::dom::NodePtr;

use super::dom_impl::form_owner;
use super::event_handlers;
use super::node_create::{create_js_node, v8_str};
use super::registry::NodeRegistry;
use super::templates::node_handle;
use super::tree::mutation::is_inert;
use std::rc::Rc;

/// The handlers that `<body>` sets for the window although every element has
/// them. <https://html.spec.whatwg.org/multipage/webappapis.html#window-reflecting-body-element-event-handler-set>
const OF_THE_WINDOW: &[&str] = &[
    "onblur", "onerror", "onfocus", "onload", "onresize", "onscroll",
];

/// The object that has the handler `name` of `target`: the window for some of
/// those of `<body>`.
pub(super) fn handler_target<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    target: v8::Local<v8::Object>,
    name: &str,
) -> v8::Local<'s, v8::Object> {
    let is_body = OF_THE_WINDOW.contains(&name)
        && node_handle(scope, target)
            .is_some_and(|it| is_body_element(&it.node) && !is_inert(&it.registry, &it.node));
    if is_body {
        scope.get_current_context().global(scope)
    } else {
        v8::Local::new(scope, target)
    }
}

fn is_body_element(node: &NodePtr) -> bool {
    node.is_tag("body") || node.is_tag("frameset")
}

/// The element whose attribute `name` is a handler of `target`.
fn attribute_owner(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    target: v8::Local<v8::Object>,
    name: &str,
) -> Option<NodePtr> {
    if target != scope.get_current_context().global(scope) {
        return node_handle(scope, target)
            .map(|it| it.node)
            .filter(NodePtr::is_element);
    }
    if !OF_THE_WINDOW.contains(&name) && !event_handlers::WINDOW.contains(&name) {
        return None;
    }
    let document = registry.document.borrow().clone()?;
    let html = document.children().into_iter().find(NodePtr::is_element)?;
    html.children().into_iter().find(is_body_element)
}

/// The text of the content attribute for the handler `name` of `target`.
pub(super) fn source(
    scope: &mut v8::PinScope<'_, '_>,
    target: v8::Local<v8::Object>,
    name: &str,
) -> Option<String> {
    let registry = scope.get_current_context().get_slot::<NodeRegistry>()?;
    attribute_owner(scope, &registry, target, name)?.attribute(name)
}

/// Whether handlers of `target` may run: not in a frame that may not run
/// scripts, nor in a tree where nothing runs.
pub(super) fn may_run(scope: &mut v8::PinScope<'_, '_>, target: v8::Local<v8::Object>) -> bool {
    scope
        .get_current_context()
        .get_slot::<NodeRegistry>()
        .is_some_and(|registry| {
            registry.frame_policy.scripts_allowed
                && node_handle(scope, target).is_none_or(|it| !is_inert(&registry, &it.node))
        })
}

/// The function `source` stands for; a syntax error is reported.
pub(super) fn compile<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    target: v8::Local<'s, v8::Object>,
    name: &str,
    source: &str,
) -> Option<v8::Local<'s, v8::Function>> {
    let registry = scope.get_current_context().get_slot::<NodeRegistry>()?;
    let element = node_handle(scope, target).map(|it| it.node);
    let parameters: &[&str] = match element {
        None if name == "onerror" => &["event", "source", "lineno", "colno", "error"],
        _ => &["event"],
    };
    let parameters: Vec<_> = parameters.iter().map(|it| v8_str(scope, it)).collect();
    // What names in the text can mean, the innermost last.
    let mut scopes = Vec::new();
    if let Some(element) = element {
        let document = registry.document.borrow().clone()?;
        for node in [Some(document), form_owner(&element)].into_iter().flatten() {
            scopes.push(wrapper(scope, &registry, node));
        }
        scopes.push(target);
    }
    let text = v8_str(scope, source);
    v8::tc_scope!(let scope, scope);
    scope.set_verbose(true);
    let function = compile_function(
        scope,
        &mut Source::new(text, None),
        &parameters,
        &scopes,
        CompileOptions::NoCompileOptions,
        NoCacheReason::NoReason,
    )?;
    function.set_name(v8_str(scope, name));
    Some(function)
}

fn wrapper<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    registry: &Rc<NodeRegistry>,
    node: NodePtr,
) -> v8::Local<'s, v8::Object> {
    create_js_node(scope, node.clone(), registry, &node)
}
