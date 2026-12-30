//! Keys: the events the page gets, and then what the key does.
//! <https://w3c.github.io/uievents/#events-keyboardevents>

use std::rc::Rc;

use crate::dom::NodePtr;
use crate::js_engine::{KeyInput, KeyOutcome};
use crate::js_v8::dom_impl::{body_or_root, dispatch_trusted_event};
use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;

use super::actions::{Action, is_chord, perform, typed};
use super::events::{Scope, init};
use super::is_text_control;

/// A key went down or up. The focused element gets it, or the body.
pub(in crate::js_v8) fn dispatch_key(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    key: &KeyInput,
) -> KeyOutcome {
    if key.released {
        let allowed = fire(scope, registry, key, "keyup", None);
        return outcome(registry, allowed);
    }
    let mut allowed = fire(scope, registry, key, "keydown", None);
    let character = match key.key.as_str() {
        "Enter" if !is_chord(key) => Some('\r'),
        _ => typed(key).and_then(|text| text.chars().next()),
    };
    if allowed && character.is_some() {
        allowed = fire(scope, registry, key, "keypress", character);
    }
    // The handlers may have moved the focus.
    if allowed
        && let Some(field) = focused_field(registry)
        && let Some(action) = Action::of(key)
    {
        perform(scope, registry, &field, action);
    }
    outcome(registry, allowed)
}

/// The text field that has the focus.
fn focused_field(registry: &NodeRegistry) -> Option<NodePtr> {
    let focused = registry.focused.borrow().clone();
    focused.filter(is_text_control)
}

fn outcome(registry: &NodeRegistry, allowed: bool) -> KeyOutcome {
    KeyOutcome {
        default_prevented: !allowed,
        editable_target: focused_field(registry).is_some(),
    }
}

/// Fires a `KeyboardEvent` and returns whether the page allows what the key
/// does. A `keypress` is about the `character` that is typed.
fn fire(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    key: &KeyInput,
    kind: &str,
    character: Option<char>,
) -> bool {
    let focused = registry.focused.borrow().clone();
    let Some(target) = focused.or_else(|| body_or_root(registry)) else {
        return true;
    };
    let char_code = character.map_or(0, u32::from);
    let key_code = character.map_or(key.key_code, u32::from);
    let flags = [
        ("bubbles", true),
        ("cancelable", true),
        ("composed", true),
        ("shiftKey", key.shift),
        ("ctrlKey", key.ctrl),
        ("altKey", key.alt),
        ("metaKey", key.meta),
    ];
    let numbers = [
        ("keyCode", key_code),
        ("charCode", char_code),
        ("which", key_code),
    ];
    let mut members: Vec<(&str, v8::Local<v8::Value>)> = Vec::new();
    for (name, value) in flags {
        members.push((name, v8::Boolean::new(scope, value).into()));
    }
    for (name, value) in numbers {
        members.push((name, v8::Number::new(scope, f64::from(value)).into()));
    }
    members.push(("key", v8_str(scope, &key.key).into()));
    members.push(("code", v8_str(scope, &key.code).into()));
    let window = scope.get_current_context().global(scope);
    members.push(("view", window.into()));
    let init = init(scope, &members);
    dispatch_trusted_event(scope, registry, &target, "KeyboardEvent", kind, init)
}
