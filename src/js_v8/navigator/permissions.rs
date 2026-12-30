//! `navigator.permissions`, a `Permissions`, and `PermissionStatus`
//! <https://w3c.github.io/permissions/#permissions-interface>.
//!
//! Aurora never asks the user for a permission and lacks most features that
//! need one, so the permissions it knows are `denied`, except to write to the
//! clipboard, which a press of the user's allows. `change` never fires. A
//! feature that arrives has to report its own state here.

use crate::js_v8::receiver::in_own_window;
use std::rc::Rc;

use super::super::location::{accessor, interface_template};
use super::super::node_create::v8_str;
use super::interface::{
    EventHandler, Failure, event_handler, expose, illegal_invocation, inherit_event_target,
    interface, operation, settle,
};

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
/// Holds the realm's `Permissions`, which script can't put there.
const BRAND_FIELD: usize = 1;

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
        for (name, getter) in [
            ("name", in_own_window(name_get)),
            ("state", in_own_window(state_get)),
        ] {
            accessor(scope, prototype, name, getter, None, None, true);
        }
        event_handler(scope, prototype, "PermissionStatus", "onchange");
    }
    scope
        .get_current_context()
        .set_slot(Rc::new(IntrinsicPermissions {
            instance: v8::Global::new(scope, instance),
            status: v8::Global::new(scope, status),
        }));
    instance
}

/// <https://w3c.github.io/permissions/#query-method>
fn query<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    rv: v8::ReturnValue,
) {
    settle(scope, rv, "'query' on 'Permissions'", |scope| {
        let name = requested_name(scope, &args)?;
        permission_status(scope, name)
            .map(Into::into)
            .ok_or(Failure::Thrown)
    });
}

/// The permission that the descriptor in `args` names.
fn requested_name(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Result<&'static str, Failure> {
    let fail = |message: &str| Err(Failure::Type(message.into()));
    let is_ours = scope
        .get_current_context()
        .get_slot::<IntrinsicPermissions>()
        .is_some_and(|slot| v8::Local::new(scope, &slot.instance) == args.this());
    if !is_ours {
        return fail("Illegal invocation");
    }
    if args.length() == 0 {
        return fail("1 argument required, but only 0 present.");
    }
    let Ok(descriptor) = v8::Local::<v8::Object>::try_from(args.get(0)) else {
        return fail("parameter 1 is not of type 'object'.");
    };
    let context = "Failed to read the 'name' property from 'PermissionDescriptor'";
    let key = v8_str(scope, "name");
    let name = descriptor.get(scope, key.into()).ok_or(Failure::Thrown)?;
    if name.is_undefined() {
        return fail(&format!("{context}: Required member is undefined."));
    }
    let name = name.to_string(scope).ok_or(Failure::Thrown)?;
    let name = name.to_rust_string_lossy(scope);
    if let Some(known) = NAMES.into_iter().find(|known| *known == name) {
        return Ok(known);
    }
    fail(&format!(
        "{context}: The provided value '{name}' is not a valid enum value of type PermissionName."
    ))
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
    EventHandler::new(scope, "PermissionStatus", "onchange").start(scope, status);
    let brand = v8::Local::new(scope, &slot.instance);
    status.set_internal_field(BRAND_FIELD, brand.into());
    Some(status)
}

/// The name `this` is the status of; throws if it isn't one.
fn status_name<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments<'s>,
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
    this.get_internal_field(scope, NAME_FIELD)?.try_into().ok()
}

fn name_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue,
) {
    if let Some(name) = status_name(scope, &args) {
        rv.set(name);
    }
}

fn state_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue,
) {
    if let Some(name) = status_name(scope, &args) {
        let granted = name.to_rust_string_lossy(scope) == "clipboard-write";
        rv.set(v8_str(scope, if granted { "granted" } else { "denied" }).into());
    }
}
