//! The events that tell the page about edits and selections.

use std::rc::Rc;

use crate::dom::NodePtr;
use crate::js_v8::capture::{TimerEntry, WindowCapture};
use crate::js_v8::dom_impl::dispatch_trusted_event;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;

use super::field;

pub(super) type Scope<'a, 's, 'p> = &'a mut v8::PinScope<'s, 'p>;

/// An event's init dictionary.
pub(super) fn init<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    members: &[(&str, v8::Local<'s, v8::Value>)],
) -> v8::Local<'s, v8::Object> {
    let init = v8::Object::new(scope);
    for (name, value) in members {
        let key = v8_str(scope, name);
        init.set(scope, key.into(), *value);
    }
    init
}

/// Fires `beforeinput` or `input` and returns whether the page allows it.
/// <https://w3c.github.io/input-events/>
pub(super) fn fire_input(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    target: &NodePtr,
    kind: &str,
    (input_type, data): (&str, Option<&str>),
) -> bool {
    let yes = v8::Boolean::new(scope, true).into();
    let cancelable = v8::Boolean::new(scope, kind == "beforeinput").into();
    let input_type = v8_str(scope, input_type).into();
    let data = match data {
        Some(data) => v8_str(scope, data).into(),
        None => v8::null(scope).into(),
    };
    let init = init(
        scope,
        &[
            ("bubbles", yes),
            ("composed", yes),
            ("cancelable", cancelable),
            ("inputType", input_type),
            ("data", data),
        ],
    );
    dispatch_trusted_event(scope, registry, target, "InputEvent", kind, init)
}

/// Fires `change` if the user changed the field since the last one: the
/// field loses the focus, or Enter was pressed.
pub(in crate::js_v8) fn commit_change(scope: Scope, registry: &Rc<NodeRegistry>, node: &NodePtr) {
    let id = registry.register(node.clone());
    let changed = registry
        .editing
        .fields
        .borrow_mut()
        .get_mut(&id)
        .is_some_and(|field| {
            let before = field.before_change.take();
            before.is_some_and(|before| before != field.edit.text())
        });
    if changed {
        fire_bubbling(scope, registry, node, "change");
    }
}

fn fire_bubbling(scope: Scope, registry: &Rc<NodeRegistry>, node: &NodePtr, kind: &str) {
    let yes = v8::Boolean::new(scope, true).into();
    let init = init(scope, &[("bubbles", yes)]);
    dispatch_trusted_event(scope, registry, node, "Event", kind, init);
}

/// The selection in the field changed: the page hears about it in a task.
/// `select` is only for selected text, unless script did it.
pub(super) fn selection_changed(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    by_script: bool,
) {
    let selected = field::with(registry, node, |field| !field.edit.range().is_empty());
    if by_script || selected {
        queue(scope, registry, node, "select");
    }
    queue(scope, registry, node, "selectionchange");
}

/// Queues a task that fires the event `kind`, unless one is waiting already.
fn queue(scope: Scope, registry: &Rc<NodeRegistry>, node: &NodePtr, kind: &'static str) {
    let id = registry.register(node.clone());
    let window = scope
        .get_current_context()
        .get_slot::<std::cell::RefCell<WindowCapture>>();
    let (Some(window), Some(callback)) = (window, v8::Function::new(scope, run_queued)) else {
        return;
    };
    if !registry.editing.queued.borrow_mut().insert((id, kind)) {
        return;
    }
    let id: v8::Local<v8::Value> = v8::Number::new(scope, f64::from(id)).into();
    let kind: v8::Local<v8::Value> = v8_str(scope, kind).into();
    let arguments = vec![v8::Global::new(scope, id), v8::Global::new(scope, kind)];
    window.borrow_mut().add_timer(TimerEntry {
        callback: v8::Global::new(scope, callback),
        arguments,
        deadline: crate::clock::now(),
        interval: None,
    });
}

/// `(node id, event type)`
fn run_queued(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let kind = args.get(1).to_rust_string_lossy(scope);
    registry
        .editing
        .queued
        .borrow_mut()
        .retain(|(waiting, waiting_kind)| (*waiting, *waiting_kind) != (id, kind.as_str()));
    let node = registry.nodes.borrow().get(&id).cloned();
    if let Some(node) = node {
        fire_bubbling(scope, &registry, &node, &kind);
    }
}
