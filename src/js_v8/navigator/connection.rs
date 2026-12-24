//! `navigator.connection`, a `NetworkInformation`
//! <https://wicg.github.io/netinfo/#networkinformation-interface>.
//!
//! Aurora does not measure the network, so it reports the values the spec
//! suggests for an unknown fast connection, as Chrome does before it has
//! samples; `change` never fires.

use crate::js_v8::receiver::in_own_window;
use std::rc::Rc;

use super::super::location::accessor;
use super::super::node_create::v8_str;
use super::interface::{event_handler, illegal_invocation, inherit_event_target, interface};

/// The `NetworkInformation` object, for brand checks.
struct IntrinsicConnection {
    instance: v8::Global<v8::Object>,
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
        }));
    let Some(prototype) = prototype else {
        return instance;
    };
    inherit_event_target(scope, global, prototype, "NetworkInformation");
    for (index, (name, _)) in ATTRIBUTES.iter().enumerate() {
        let data = v8::Integer::new(scope, index as i32);
        accessor(
            scope,
            prototype,
            name,
            in_own_window(attribute_get),
            None,
            Some(data.into()),
            true,
        );
    }
    event_handler(scope, prototype, "NetworkInformation", "onchange").start(scope, instance);
    let _ = instance.set_prototype(scope, prototype.into());
    instance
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
