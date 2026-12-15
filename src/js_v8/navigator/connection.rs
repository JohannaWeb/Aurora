//! `navigator.connection`, a `NetworkInformation`
//! <https://wicg.github.io/netinfo/#networkinformation-interface>.
//!
//! Aurora does not measure the network, so it reports the values the spec
//! suggests for an unknown fast connection, as Chrome does before it has
//! samples; `change` never fires.

use std::cell::RefCell;
use std::rc::Rc;

use v8::MapFnTo;

use super::super::location::accessor;
use super::super::node_create::v8_str;
use super::super::registry::NodeRegistry;
use super::{illegal_invocation, interface};

/// The `NetworkInformation` object, for brand checks, and its `onchange`.
struct IntrinsicConnection {
    instance: v8::Global<v8::Object>,
    onchange: RefCell<Option<v8::Global<v8::Value>>>,
}

/// Read-only attributes and their values; the getter's `data` is the index.
const ATTRIBUTES: [(&str, Value); 4] = [
    ("effectiveType", Value::Str("4g")),
    ("rtt", Value::Number(50.0)),
    ("downlink", Value::Number(10.0)),
    ("saveData", Value::Bool(false)),
];

enum Value {
    Str(&'static str),
    Number(f64),
    Bool(bool),
}

/// Install `NetworkInformation`, an `EventTarget`, and return its instance.
pub(super) fn install<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
) -> v8::Local<'s, v8::Object> {
    let (template, prototype) = interface(scope, global, "NetworkInformation");
    let instance = template
        .instance_template(scope)
        .new_instance(scope)
        .expect("NetworkInformation instance");
    scope
        .get_current_context()
        .set_slot(Rc::new(IntrinsicConnection {
            instance: v8::Global::new(scope, instance),
            onchange: RefCell::new(None),
        }));
    let Some(prototype) = prototype else {
        return instance;
    };
    inherit_event_target(scope, global, prototype);
    for (index, (name, _)) in ATTRIBUTES.iter().enumerate() {
        let data = v8::Integer::new(scope, index as i32);
        accessor(
            scope,
            prototype,
            name,
            attribute_get.map_fn_to(),
            None,
            Some(data.into()),
            true,
        );
    }
    accessor(
        scope,
        prototype,
        "onchange",
        onchange_get.map_fn_to(),
        Some(onchange_set.map_fn_to()),
        None,
        true,
    );
    let _ = instance.set_prototype(scope, prototype.into());
    instance
}

/// Chain the interface object and its prototype to `EventTarget`'s.
fn inherit_event_target<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
    prototype: v8::Local<'s, v8::Object>,
) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let Some(parent) = registry
        .interface_prototypes
        .borrow()
        .get("EventTarget")
        .map(|parent| v8::Local::new(scope, parent))
    else {
        return;
    };
    let _ = prototype.set_prototype(scope, parent.into());
    let key = v8_str(scope, "NetworkInformation");
    let (Some(ctor), Some(parent_ctor)) = (
        global.get(scope, key.into()),
        global.get(scope, v8_str(scope, "EventTarget").into()),
    ) else {
        return;
    };
    if let Ok(ctor) = v8::Local::<v8::Object>::try_from(ctor) {
        let _ = ctor.set_prototype(scope, parent_ctor);
    }
}

fn this_connection(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Option<Rc<IntrinsicConnection>> {
    let slot = scope
        .get_current_context()
        .get_slot::<IntrinsicConnection>()
        .filter(|slot| v8::Local::new(scope, &slot.instance) == args.this());
    if slot.is_none() {
        illegal_invocation(scope);
    }
    slot
}

fn attribute_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if this_connection(scope, &args).is_none() {
        return;
    }
    let Some((_, value)) = args
        .data()
        .int32_value(scope)
        .and_then(|index| ATTRIBUTES.get(usize::try_from(index).ok()?))
    else {
        return;
    };
    match value {
        Value::Str(text) => rv.set(v8_str(scope, text).into()),
        Value::Number(number) => rv.set_double(*number),
        Value::Bool(flag) => rv.set_bool(*flag),
    }
}

fn onchange_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(slot) = this_connection(scope, &args) else {
        return;
    };
    match &*slot.onchange.borrow() {
        Some(handler) => rv.set(v8::Local::new(scope, handler)),
        None => rv.set_null(),
    }
}

/// An event handler IDL attribute: a callable object is kept, anything
/// else clears it.
fn onchange_set(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(slot) = this_connection(scope, &args) else {
        return;
    };
    let value = args.get(0);
    let handler = value.is_function().then(|| v8::Global::new(scope, value));
    *slot.onchange.borrow_mut() = handler;
}
