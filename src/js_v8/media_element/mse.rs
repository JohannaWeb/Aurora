//! Where media elements and the engine's `MediaSource` script meet.

use super::{element_id, run};
use crate::js_v8::internals;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;
use crate::media::mse::ReadyState;
use std::rc::Rc;

pub(super) fn install(scope: &mut v8::PinScope<'_, '_>) {
    internals::set_fn(scope, "__aurora_mse_update__", updated);
    internals::set_fn(scope, "__aurora_mse_error__", failed);
    internals::set_fn(scope, "__aurora_media_set_size__", set_size);
}

/// Call a function of `__aurora_mse__`, which `js_media_source.js` defines.
/// `None` if it throws.
pub(super) fn call<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
    args: &[v8::Local<'s, v8::Value>],
) -> Option<v8::Local<'s, v8::Value>> {
    let mse = internals::get(scope, "__aurora_mse__")?.to_object(scope)?;
    let key = v8_str(scope, name);
    let function = mse.get(scope, key.into())?;
    let function = v8::Local::<v8::Function>::try_from(function).ok()?;
    v8::tc_scope!(let scope, scope);
    function.call(scope, mse.into(), args)
}

pub(super) fn attach(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    id: u32,
    source: v8::Local<v8::Object>,
) -> bool {
    let Some(wrapper) = super::wrapper(scope, registry, id) else {
        return false;
    };
    let source = v8::Local::new(scope, source);
    call(scope, "attach", &[source.into(), wrapper.into()]).is_some_and(|ok| ok.is_true())
}

pub(super) fn detach(scope: &mut v8::PinScope<'_, '_>, source: v8::Local<v8::Object>) {
    let source = v8::Local::new(scope, source);
    call(scope, "detach", &[source.into()]);
}

/// The contents of `object` if it is a `Blob`.
pub(in crate::js_v8) fn blob_bytes(
    scope: &mut v8::PinScope<'_, '_>,
    object: v8::Local<v8::Object>,
) -> Option<Vec<u8>> {
    let key = v8_str(scope, "_bytes");
    let bytes = object.get(scope, key.into())?;
    let bytes = v8::Local::<v8::Uint8Array>::try_from(bytes).ok()?;
    let mut contents = vec![0; bytes.byte_length()];
    bytes.copy_contents(&mut contents);
    Some(contents)
}

/// The registry, and the element in the first argument if it still plays a
/// `MediaSource`.
fn attached(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Option<(Rc<NodeRegistry>, u32)> {
    let id = element_id(scope, args.get(0))?;
    let registry = scope.get_current_context().get_slot::<NodeRegistry>()?;
    let is_attached = {
        let elements = registry.media.elements.borrow();
        elements.get(&id)?.media_source.is_some()
    };
    is_attached.then_some((registry, id))
}

/// `(element, duration, hasMetadata, ended)`: the state of its `MediaSource`.
fn updated(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some((registry, id)) = attached(scope, &args) else {
        return;
    };
    let duration = args.get(1).number_value(scope).unwrap_or(f64::NAN);
    let has_metadata = args.get(2).boolean_value(scope);
    let ended = args.get(3).boolean_value(scope);
    run(scope, &registry, id, |steps| {
        if !duration.is_nan() {
            steps.set_duration(duration);
        }
        if has_metadata {
            steps.set_ready_state(steps.ready_state.max(ReadyState::Metadata));
        }
        if ended {
            steps.media_source_ended();
        }
    });
}

/// `(element, kind)`: `endOfStream(kind)` was called.
fn failed(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some((registry, id)) = attached(scope, &args) else {
        return;
    };
    let is_network = args.get(1).to_rust_string_lossy(scope) == "network";
    run(scope, &registry, id, |steps| {
        if is_network {
            steps.load_failed("The MediaSource ended with a network error");
        } else {
            steps.decode_failed("The MediaSource ended with a decode error");
        }
    });
}

/// `(element, width, height)`: the size of its first video track.
fn set_size(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some((registry, id)) = attached(scope, &args) else {
        return;
    };
    let width = args.get(1).uint32_value(scope).unwrap_or(0);
    let height = args.get(2).uint32_value(scope).unwrap_or(0);
    run(scope, &registry, id, |steps| {
        steps.set_size((width, height))
    });
}
