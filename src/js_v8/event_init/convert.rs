//! Conversion of the arguments to their WebIDL types.

use super::object_member;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::runtime::type_error;
use crate::js_v8::web_url::sequence;

/// An argument's WebIDL type, with the default of an optional one.
#[derive(Clone, Copy)]
pub(super) enum Kind {
    /// `any`, null by default.
    Any,
    Boolean,
    Long,
    Short,
    UnsignedLong,
    /// `DOMString`, empty by default.
    Text,
    NullableText,
    /// `USVString`, empty by default.
    ScalarText,
    /// `WindowProxy?`
    Window,
    /// `EventTarget?`
    Target,
    /// `Storage?`
    Storage,
    /// `MessageEventSource?`
    Source,
    /// `sequence<MessagePort>`, empty by default.
    Ports,
}
use Kind::*;

/// `value` as `kind`, or `None` with an exception pending.
pub(super) fn convert<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    kind: Kind,
    place: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let missing = value.is_undefined();
    let null = v8::null(scope).into();
    let (interface, accepted) = match kind {
        Any => return Some(if missing { null } else { value }),
        Boolean => {
            let value = value.boolean_value(scope);
            return Some(v8::Boolean::new(scope, value).into());
        }
        Long => return Some(v8::Integer::new(scope, value.int32_value(scope)?).into()),
        Short => {
            let value = value.int32_value(scope)? as i16;
            return Some(v8::Integer::new(scope, value.into()).into());
        }
        UnsignedLong => {
            let value = value.uint32_value(scope)?;
            return Some(v8::Integer::new_from_unsigned(scope, value).into());
        }
        NullableText if value.is_null_or_undefined() => return Some(null),
        Text | ScalarText if missing => return Some(v8::String::empty(scope).into()),
        Text | NullableText => return Some(value.to_string(scope)?.into()),
        ScalarText => {
            // Lone surrogates become U+FFFD on the way through Rust.
            let text = value.to_string(scope)?.to_rust_string_lossy(scope);
            return Some(v8_str(scope, &text).into());
        }
        Ports => return ports(scope, value, place),
        Window | Target | Storage | Source if value.is_null_or_undefined() => return Some(null),
        Window => ("Window", is_window(scope, value)),
        Target => (
            "EventTarget",
            is_window(scope, value) || implements(scope, value, "EventTarget"),
        ),
        Storage => ("Storage", implements(scope, value, "Storage")),
        Source => (
            "MessageEventSource",
            is_window(scope, value) || implements(scope, value, "MessagePort"),
        ),
    };
    if !accepted {
        type_error(scope, &format!("{place} is not of type '{interface}'."));
        return None;
    }
    Some(value)
}

/// A frozen array of the ports in `value`.
fn ports<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    place: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let mut ports = Vec::new();
    if !value.is_undefined() {
        let items = match v8::Local::<v8::Object>::try_from(value) {
            Ok(object) => sequence(scope, object, place)?,
            Err(_) => None,
        };
        let Some(items) = items else {
            type_error(scope, &format!("{place} is not iterable."));
            return None;
        };
        ports = items;
    }
    for port in &ports {
        if !implements(scope, *port, "MessagePort") {
            type_error(
                scope,
                &format!("{place} holds a value that is not of type 'MessagePort'."),
            );
            return None;
        }
    }
    let ports = v8::Array::new_with_elements(scope, &ports);
    ports.set_integrity_level(scope, v8::IntegrityLevel::Frozen)?;
    Some(ports.into())
}

fn is_window(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<v8::Value>) -> bool {
    v8::Local::<v8::Object>::try_from(value).is_ok_and(|object| {
        object
            .get_creation_context(scope)
            .is_some_and(|context| context.global(scope) == object)
    })
}

/// Whether `value` is an instance of the interface in its own realm.
fn implements(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<v8::Value>, name: &str) -> bool {
    let Ok(object) = v8::Local::<v8::Object>::try_from(value) else {
        return false;
    };
    object
        .get_creation_context(scope)
        .map(|context| context.global(scope))
        .and_then(|global| object_member(scope, global, name))
        .and_then(|interface| object.instance_of(scope, interface))
        .unwrap_or(false)
}
