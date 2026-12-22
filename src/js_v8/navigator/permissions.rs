//! `navigator.permissions`, a `Permissions`, and `PermissionStatus`
//! <https://w3c.github.io/permissions/#permissions-interface>.
//!
//! Aurora has none of the features that need a permission and never asks the
//! user for one, so every permission it knows is `denied`, and `change` never
//! fires. A feature that arrives has to report its own state here.

use std::rc::Rc;

use v8::MapFnTo;

use super::super::location::{accessor, interface_template};
use super::super::node_create::v8_str;
use super::interface::{expose, illegal_invocation, inherit_event_target, interface, operation};

/// The names of <https://w3c.github.io/permissions-registry/> that browsers
/// know without a flag. Not `storage-access`: Aurora lacks that API, but a page
/// does have its own storage, so `denied` would be wrong.
const NAMES: [&str; 21] = [
    "accelerometer",
    "background-fetch",
    "background-sync",
    "camera",
    "clipboard-read",
    "clipboard-write",
    "display-capture",
    "geolocation",
    "gyroscope",
    "idle-detection",
    "local-fonts",
    "magnetometer",
    "microphone",
    "midi",
    "notifications",
    "payment-handler",
    "periodic-background-sync",
    "persistent-storage",
    "push",
    "screen-wake-lock",
    "window-management",
];

/// Internal fields of a `PermissionStatus`.
const NAME_FIELD: usize = 0;
const ONCHANGE_FIELD: usize = 1;
/// Holds the realm's `Permissions`, which script can't put there.
const BRAND_FIELD: usize = 2;

/// The `Permissions` object, for brand checks, and what makes a
/// `PermissionStatus`.
struct IntrinsicPermissions {
    instance: v8::Global<v8::Object>,
    status: v8::Global<v8::FunctionTemplate>,
}

/// Install both interfaces and return the `Permissions` instance.
pub(super) fn install<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
) -> v8::Local<'s, v8::Object> {
    let (template, prototype) = interface(scope, global, "Permissions");
    let instance = template
        .instance_template(scope)
        .new_instance(scope)
        .expect("Permissions instance");
    if let Some(prototype) = prototype {
        operation(scope, prototype, "query", 1, query, None);
        let _ = instance.set_prototype(scope, prototype.into());
    }
    let status = interface_template(scope, "PermissionStatus");
    status
        .instance_template(scope)
        .set_internal_field_count(BRAND_FIELD + 1);
    if let Some(prototype) = expose(scope, global, status, "PermissionStatus") {
        inherit_event_target(scope, global, prototype, "PermissionStatus");
        for (name, getter, setter) in [
            ("name", name_get.map_fn_to(), None),
            ("state", state_get.map_fn_to(), None),
            (
                "onchange",
                onchange_get.map_fn_to(),
                Some(onchange_set.map_fn_to()),
            ),
        ] {
            accessor(scope, prototype, name, getter, setter, None, true);
        }
    }
    scope
        .get_current_context()
        .set_slot(Rc::new(IntrinsicPermissions {
            instance: v8::Global::new(scope, instance),
            status: v8::Global::new(scope, status),
        }));
    instance
}

/// Why a query failed: with this message, or with what script threw.
enum Failure {
    TypeError(String),
    Thrown(v8::Global<v8::Value>),
}

/// <https://w3c.github.io/permissions/#query-method>: a promise for the
/// `PermissionStatus`, which also carries every error.
fn query<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue,
) {
    let Some(resolver) = v8::PromiseResolver::new(scope) else {
        return;
    };
    rv.set(resolver.get_promise(scope).into());
    let name = {
        v8::tc_scope!(let tc, scope);
        match requested_name(tc, &args) {
            Ok(name) => Ok(name),
            Err(message) => Err(match tc.exception() {
                Some(exception) => Failure::Thrown(v8::Global::new(tc, exception)),
                None => Failure::TypeError(message),
            }),
        }
    };
    match name {
        Ok(name) => {
            if let Some(status) = permission_status(scope, name) {
                resolver.resolve(scope, status.into());
            }
        }
        Err(Failure::Thrown(exception)) => {
            let exception = v8::Local::new(scope, exception);
            resolver.reject(scope, exception);
        }
        Err(Failure::TypeError(message)) => {
            let message = format!("Failed to execute 'query' on 'Permissions': {message}");
            let message = v8_str(scope, &message);
            let error = v8::Exception::type_error(scope, message);
            resolver.reject(scope, error);
        }
    }
}

/// The permission the descriptor in `args` names. After an Err, `tc` holds
/// the exception if reading the descriptor threw one.
fn requested_name(
    tc: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Result<&'static str, String> {
    let is_ours = tc
        .get_current_context()
        .get_slot::<IntrinsicPermissions>()
        .is_some_and(|slot| v8::Local::new(tc, &slot.instance) == args.this());
    if !is_ours {
        return Err("Illegal invocation".into());
    }
    if args.length() == 0 {
        return Err("1 argument required, but only 0 present.".into());
    }
    let Ok(descriptor) = v8::Local::<v8::Object>::try_from(args.get(0)) else {
        return Err("parameter 1 is not of type 'object'.".into());
    };
    let context = "Failed to read the 'name' property from 'PermissionDescriptor'";
    let key = v8_str(tc, "name");
    let name = descriptor.get(tc, key.into()).ok_or("")?;
    if name.is_undefined() {
        return Err(format!("{context}: Required member is undefined."));
    }
    let name = name.to_string(tc).ok_or("")?.to_rust_string_lossy(tc);
    NAMES.into_iter().find(|known| *known == name).ok_or_else(|| {
        format!(
            "{context}: The provided value '{name}' is not a valid enum value of type PermissionName."
        )
    })
}

fn permission_status<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
) -> Option<v8::Local<'s, v8::Object>> {
    let slot = scope
        .get_current_context()
        .get_slot::<IntrinsicPermissions>()?;
    let template = v8::Local::new(scope, &slot.status);
    let status = template.instance_template(scope).new_instance(scope)?;
    let name = v8_str(scope, name);
    status.set_internal_field(NAME_FIELD, name.into());
    let none = v8::null(scope);
    status.set_internal_field(ONCHANGE_FIELD, none.into());
    let brand = v8::Local::new(scope, &slot.instance);
    status.set_internal_field(BRAND_FIELD, brand.into());
    Some(status)
}

/// The value of an internal `field` of `this`; throws if that is not a
/// `PermissionStatus`.
fn field<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments<'s>,
    field: usize,
) -> Option<v8::Local<'s, v8::Value>> {
    let this = args.this();
    let is_status = this.internal_field_count() == BRAND_FIELD + 1
        && scope
            .get_current_context()
            .get_slot::<IntrinsicPermissions>()
            .is_some_and(|slot| {
                let brand = this
                    .get_internal_field(scope, BRAND_FIELD)
                    .and_then(|brand| v8::Local::<v8::Value>::try_from(brand).ok());
                brand.is_some_and(|brand| brand == v8::Local::new(scope, &slot.instance))
            });
    if !is_status {
        illegal_invocation(scope);
        return None;
    }
    args.this()
        .get_internal_field(scope, field)?
        .try_into()
        .ok()
}

fn name_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue,
) {
    if let Some(name) = field(scope, &args, NAME_FIELD) {
        rv.set(name);
    }
}

fn state_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue,
) {
    if field(scope, &args, NAME_FIELD).is_some() {
        rv.set(v8_str(scope, "denied").into());
    }
}

fn onchange_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue,
) {
    if let Some(handler) = field(scope, &args, ONCHANGE_FIELD) {
        rv.set(handler);
    }
}

/// An event handler IDL attribute: an object is kept, anything else clears it.
fn onchange_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    _: v8::ReturnValue,
) {
    if field(scope, &args, ONCHANGE_FIELD).is_none() {
        return;
    }
    let handler = match args.get(0) {
        handler if handler.is_object() => handler,
        _ => v8::null(scope).into(),
    };
    args.this()
        .set_internal_field(ONCHANGE_FIELD, handler.into());
}
