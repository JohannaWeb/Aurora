//! `navigator.mediaDevices`, a `MediaDevices`
//! <https://w3c.github.io/mediacapture-main/#mediadevices>, on secure pages.
//!
//! Aurora can't record sound or pictures, which to a page is a computer
//! without microphones and cameras: the list of devices is empty, asking for
//! one finds none, and there are no constraints to choose one by.
//! `getDisplayMedia()` is left out so that pages don't offer screen sharing.

use crate::js_v8::receiver::in_own_window;
use std::rc::Rc;

use super::super::location::accessor;
use super::super::node_create::v8_str;
use super::super::registry::NodeRegistry;
use super::super::window_members::is_secure;
use super::interface::{
    Failure, event_handler, illegal_invocation, inherit_event_target, interface, settle,
};
use super::{prototype_of, this_navigator};

/// The `MediaDevices` object, for brand checks.
struct IntrinsicMediaDevices {
    instance: v8::Global<v8::Object>,
}

/// Defines `mediaDevices` and its interface if the current window is a secure
/// context and doesn't have them yet. To be called when its URL is known.
pub(in crate::js_v8) fn expose_if_secure(scope: &mut v8::PinScope<'_, '_>) {
    let context = scope.get_current_context();
    let secure = context
        .get_slot::<NodeRegistry>()
        .is_some_and(|registry| is_secure(&registry));
    if !secure || context.get_slot::<IntrinsicMediaDevices>().is_some() {
        return;
    }
    let global = context.global(scope);
    let (template, prototype) = interface(scope, global, "MediaDevices");
    let instance = template.instance_template(scope).new_instance(scope);
    let (Some(instance), Some(prototype), Some(navigator)) =
        (instance, prototype, prototype_of(scope))
    else {
        return;
    };
    inherit_event_target(scope, global, prototype, "MediaDevices");
    event_handler(scope, prototype, "MediaDevices", "ondevicechange").start(scope, instance);
    let method = |name, callback: v8::FunctionCallback| {
        let function = v8::Function::builder_raw(callback)
            .constructor_behavior(v8::ConstructorBehavior::Throw)
            .build(scope)
            .expect("operation function");
        let key = v8_str(scope, name);
        function.set_name(key);
        prototype.set(scope, key.into(), function.into());
    };
    method("enumerateDevices", in_own_window(enumerate_devices));
    method(
        "getSupportedConstraints",
        in_own_window(get_supported_constraints),
    );
    method("getUserMedia", in_own_window(get_user_media));
    let _ = instance.set_prototype(scope, prototype.into());
    context.set_slot(Rc::new(IntrinsicMediaDevices {
        instance: v8::Global::new(scope, instance),
    }));
    let getter = in_own_window(media_devices_get);
    accessor(scope, navigator, "mediaDevices", getter, None, None, true);
}

fn media_devices<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::Object>> {
    let slot = scope
        .get_current_context()
        .get_slot::<IntrinsicMediaDevices>()?;
    Some(v8::Local::new(scope, &slot.instance))
}

fn media_devices_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if this_navigator(scope, &args).is_some()
        && let Some(instance) = media_devices(scope)
    {
        rv.set(instance.into());
    }
}

/// `Err` unless `this` is the `MediaDevices`.
fn check_this(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Result<(), Failure> {
    if media_devices(scope) == Some(args.this()) {
        return Ok(());
    }
    Err(Failure::Type("Illegal invocation".into()))
}

fn enumerate_devices<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    rv: v8::ReturnValue,
) {
    settle(scope, rv, "'enumerateDevices' on 'MediaDevices'", |scope| {
        check_this(scope, &args)?;
        Ok(v8::Array::new(scope, 0).into())
    });
}

/// The constraints that can pick a device: none.
fn get_supported_constraints(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if check_this(scope, &args).is_err() {
        return illegal_invocation(scope);
    }
    rv.set(v8::Object::new(scope).into());
}

/// <https://w3c.github.io/mediacapture-main/#dom-mediadevices-getusermedia>
fn get_user_media<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    rv: v8::ReturnValue,
) {
    settle(scope, rv, "'getUserMedia' on 'MediaDevices'", |scope| {
        check_this(scope, &args)?;
        let audio = wants(scope, args.get(0), "audio")?;
        let video = wants(scope, args.get(0), "video")?;
        if !audio && !video {
            let message = "At least one of audio and video must be requested";
            return Err(Failure::Type(message.into()));
        }
        Err(Failure::Dom("NotFoundError", "Requested device not found"))
    });
}

/// Whether `constraints` ask for the `kind` of track: with `true` or with
/// constraints for it.
fn wants(
    scope: &mut v8::PinScope<'_, '_>,
    constraints: v8::Local<v8::Value>,
    kind: &str,
) -> Result<bool, Failure> {
    if constraints.is_null_or_undefined() {
        return Ok(false);
    }
    let Ok(constraints) = v8::Local::<v8::Object>::try_from(constraints) else {
        let message = "The provided value is not of type 'MediaStreamConstraints'.";
        return Err(Failure::Type(message.into()));
    };
    let key = v8_str(scope, kind);
    let value = constraints.get(scope, key.into()).ok_or(Failure::Thrown)?;
    Ok(value.is_null() || value.boolean_value(scope))
}
