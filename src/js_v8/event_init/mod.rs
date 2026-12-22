//! The methods that set up an event made by `document.createEvent()`:
//! `initEvent()` and its counterparts on the other event interfaces.
//! <https://dom.spec.whatwg.org/#dom-event-initevent>,
//! <https://w3c.github.io/uievents/#legacy-event-initializers>

use super::internals;
use super::node_create::v8_str;
use super::runtime::type_error;

mod convert;
use convert::Kind::{self, *};
use convert::convert;

struct Method {
    interface: &'static str,
    name: &'static str,
    /// The event's fields that the arguments after `type`, `bubbles` and
    /// `cancelable` set.
    fields: &'static [(&'static str, Kind)],
}

const METHODS: [Method; 8] = [
    Method {
        interface: "Event",
        name: "initEvent",
        fields: &[],
    },
    Method {
        interface: "CustomEvent",
        name: "initCustomEvent",
        fields: &[("detail", Any)],
    },
    Method {
        interface: "UIEvent",
        name: "initUIEvent",
        fields: &[("view", Window), ("detail", Long)],
    },
    Method {
        interface: "MouseEvent",
        name: "initMouseEvent",
        fields: &[
            ("view", Window),
            ("detail", Long),
            ("screenX", Long),
            ("screenY", Long),
            ("clientX", Long),
            ("clientY", Long),
            ("ctrlKey", Boolean),
            ("altKey", Boolean),
            ("shiftKey", Boolean),
            ("metaKey", Boolean),
            ("button", Short),
            ("relatedTarget", Target),
        ],
    },
    Method {
        interface: "KeyboardEvent",
        name: "initKeyboardEvent",
        fields: &[
            ("view", Window),
            ("key", Text),
            ("location", UnsignedLong),
            ("ctrlKey", Boolean),
            ("altKey", Boolean),
            ("shiftKey", Boolean),
            ("metaKey", Boolean),
        ],
    },
    Method {
        interface: "CompositionEvent",
        name: "initCompositionEvent",
        fields: &[("view", Window), ("data", Text)],
    },
    Method {
        interface: "MessageEvent",
        name: "initMessageEvent",
        fields: &[
            ("data", Any),
            ("origin", ScalarText),
            ("lastEventId", Text),
            ("source", Source),
            ("ports", Ports),
        ],
    },
    Method {
        interface: "StorageEvent",
        name: "initStorageEvent",
        fields: &[
            ("key", NullableText),
            ("oldValue", NullableText),
            ("newValue", NullableText),
            ("url", ScalarText),
            ("storageArea", Storage),
        ],
    },
];

/// Define the methods on the interfaces' prototypes. Call after the script
/// that defines the interfaces.
pub(super) fn install(scope: &mut v8::PinScope<'_, '_>) {
    let global = scope.get_current_context().global(scope);
    for (index, method) in METHODS.iter().enumerate() {
        let Some(prototype) = object_member(scope, global, method.interface)
            .and_then(|interface| object_member(scope, interface, "prototype"))
        else {
            continue;
        };
        let index = v8::Integer::new_from_unsigned(scope, index as u32);
        let data = v8::Array::new_with_elements(scope, &[index.into(), prototype.into()]);
        let name = v8_str(scope, method.name);
        if let Some(function) = v8::Function::builder(init)
            .data(data.into())
            .length(1)
            .constructor_behavior(v8::ConstructorBehavior::Throw)
            .build(scope)
        {
            function.set_name(name);
            prototype.set(scope, name.into(), function.into());
        }
    }
}

fn init<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    _: v8::ReturnValue,
) {
    // A missing result has thrown.
    let _ = run(scope, &args);
}

fn run<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments<'s>,
) -> Option<()> {
    let data = v8::Local::<v8::Object>::try_from(args.data()).ok()?;
    let index = data.get_index(scope, 0)?.uint32_value(scope)?;
    let prototype = data.get_index(scope, 1)?;
    let method = METHODS.get(index as usize)?;

    let state = state_of(scope, args.this());
    let state = state.filter(|_| inherits(scope, args.this(), prototype));
    let Some(state) = state else {
        type_error(scope, "Illegal invocation");
        return None;
    };
    let context = format!(
        "Failed to execute '{}' on '{}'",
        method.name, method.interface
    );
    if args.length() < 1 {
        let message = format!("{context}: 1 argument required, but only 0 present.");
        type_error(scope, &message);
        return None;
    }

    // Every argument is converted before the event is looked at.
    let event_type = args.get(0).to_string(scope)?;
    let bubbles = args.get(1).boolean_value(scope);
    let cancelable = args.get(2).boolean_value(scope);
    let mut values = Vec::with_capacity(method.fields.len());
    for (position, (field, kind)) in (3..).zip(method.fields) {
        let place = format!("{context}: parameter {}", position + 1);
        values.push((*field, convert(scope, args.get(position), *kind, &place)?));
    }

    if flag(scope, state, "dispatching") {
        return None;
    }
    let null = v8::null(scope).into();
    set(scope, state, "type", event_type.into());
    set(scope, state, "target", null);
    for (name, value) in [
        ("bubbles", bubbles),
        ("cancelable", cancelable),
        ("stop", false),
        ("immediateStop", false),
        ("defaultPrevented", false),
        ("isTrusted", false),
    ] {
        let value = v8::Boolean::new(scope, value).into();
        set(scope, state, name, value);
    }
    for (name, value) in values {
        set(scope, state, name, value);
    }
    if method.interface == "MouseEvent" {
        derive_mouse_fields(scope, state)?;
    }
    Some(())
}

/// The fields of a `MouseEvent` that follow from its position and button.
fn derive_mouse_fields(
    scope: &mut v8::PinScope<'_, '_>,
    state: v8::Local<v8::Object>,
) -> Option<()> {
    let global = scope.get_current_context().global(scope);
    for (client, scroll, viewport, page) in [
        ("clientX", "scrollX", "x", ["pageX", "layerX"]),
        ("clientY", "scrollY", "y", ["pageY", "layerY"]),
    ] {
        let position = number(scope, state, client)?;
        let scrolled = number(scope, global, scroll)?;
        let value = v8::Number::new(scope, position).into();
        set(scope, state, viewport, value);
        for name in page {
            let value = v8::Number::new(scope, position + scrolled).into();
            set(scope, state, name, value);
        }
    }
    let button = number(scope, state, "button")?;
    let which = v8::Number::new(scope, button + 1.0).into();
    set(scope, state, "which", which);
    Some(())
}

fn inherits(
    scope: &mut v8::PinScope<'_, '_>,
    object: v8::Local<v8::Object>,
    prototype: v8::Local<v8::Value>,
) -> bool {
    let mut current = object.get_prototype(scope);
    while let Some(value) = current {
        if value == prototype {
            return true;
        }
        current = v8::Local::<v8::Object>::try_from(value)
            .ok()
            .and_then(|object| object.get_prototype(scope));
    }
    false
}

/// The engine's record of `event`, which the event interfaces keep in script.
fn state_of<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    event: v8::Local<v8::Object>,
) -> Option<v8::Local<'s, v8::Object>> {
    let receiver = v8::undefined(scope).into();
    let state =
        internals::hook(scope, "__aurora_event_state__")?.call(scope, receiver, &[event.into()])?;
    state.try_into().ok()
}

fn object_member<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<v8::Object>,
    name: &str,
) -> Option<v8::Local<'s, v8::Object>> {
    let name = v8_str(scope, name);
    object.get(scope, name.into())?.try_into().ok()
}

fn flag(scope: &mut v8::PinScope<'_, '_>, object: v8::Local<v8::Object>, name: &str) -> bool {
    let name = v8_str(scope, name);
    object
        .get(scope, name.into())
        .is_some_and(|value| value.boolean_value(scope))
}

fn number(
    scope: &mut v8::PinScope<'_, '_>,
    object: v8::Local<v8::Object>,
    name: &str,
) -> Option<f64> {
    let name = v8_str(scope, name);
    object.get(scope, name.into())?.number_value(scope)
}

fn set(
    scope: &mut v8::PinScope<'_, '_>,
    object: v8::Local<v8::Object>,
    name: &str,
    value: v8::Local<v8::Value>,
) {
    let name = v8_str(scope, name);
    object.set(scope, name.into(), value);
}
