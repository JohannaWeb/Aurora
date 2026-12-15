//! `navigator.mediaCapabilities`, a `MediaCapabilities`
//! <https://w3c.github.io/media-capabilities/#media-capabilities-interface>:
//! whether Aurora's decoders handle a configuration. It has no encoders and
//! no key systems.

use std::rc::Rc;

use super::super::media_source::is_mime_supported;
use super::super::node_create::v8_str;
use super::{illegal_invocation, interface, operation};

/// The `MediaCapabilities` object, for brand checks.
struct IntrinsicMediaCapabilities {
    instance: v8::Global<v8::Object>,
}

const DECODING_TYPES: [&str; 3] = ["file", "media-source", "webrtc"];
const ENCODING_TYPES: [&str; 2] = ["record", "webrtc"];

/// Install `MediaCapabilities` and return its instance.
pub(super) fn install<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
) -> v8::Local<'s, v8::Object> {
    let (template, prototype) = interface(scope, global, "MediaCapabilities");
    let instance = template
        .instance_template(scope)
        .new_instance(scope)
        .expect("MediaCapabilities instance");
    scope
        .get_current_context()
        .set_slot(Rc::new(IntrinsicMediaCapabilities {
            instance: v8::Global::new(scope, instance),
        }));
    if let Some(prototype) = prototype {
        let decoding = v8::Integer::new(scope, 0);
        operation(
            scope,
            prototype,
            "decodingInfo",
            1,
            info,
            Some(decoding.into()),
        );
        let encoding = v8::Integer::new(scope, 1);
        operation(
            scope,
            prototype,
            "encodingInfo",
            1,
            info,
            Some(encoding.into()),
        );
        let _ = instance.set_prototype(scope, prototype.into());
    }
    instance
}

/// `decodingInfo(config)` (`data` 0) and `encodingInfo(config)` (1): a
/// promise for `{supported, smooth, powerEfficient, configuration}`, or a
/// rejection when `config` is not a valid configuration.
fn info<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue,
) {
    let is_ours = scope
        .get_current_context()
        .get_slot::<IntrinsicMediaCapabilities>()
        .is_some_and(|slot| v8::Local::new(scope, &slot.instance) == args.this());
    if !is_ours {
        illegal_invocation(scope);
        return;
    }
    let Some(resolver) = v8::PromiseResolver::new(scope) else {
        return;
    };
    rv.set(resolver.get_promise(scope).into());
    let decoding = args.data().int32_value(scope) == Some(0);
    let config = args.get(0);
    let outcome = {
        v8::tc_scope!(let tc, scope);
        match supported(tc, config, decoding) {
            Ok(supported) => Ok(supported),
            Err(message) => Err(tc
                .exception()
                .map(|exception| v8::Global::new(tc, exception))
                .ok_or(message)),
        }
    };
    match outcome {
        Ok(supported) => {
            let result = v8::Object::new(scope);
            let flag = v8::Boolean::new(scope, supported);
            for key in ["supported", "smooth", "powerEfficient"] {
                let key = v8_str(scope, key);
                let _ = result.create_data_property(scope, key.into(), flag.into());
            }
            let key = v8_str(scope, "configuration");
            let _ = result.create_data_property(scope, key.into(), config);
            resolver.resolve(scope, result.into());
        }
        Err(Ok(exception)) => {
            let exception = v8::Local::new(scope, exception);
            resolver.reject(scope, exception);
        }
        Err(Err(message)) => {
            let verb = if decoding {
                "decodingInfo"
            } else {
                "encodingInfo"
            };
            let message = format!("Failed to execute '{verb}' on 'MediaCapabilities': {message}");
            let message = v8_str(scope, &message);
            let error = v8::Exception::type_error(scope, message);
            resolver.reject(scope, error);
        }
    }
}

/// Whether Aurora supports a valid `config`; Err with why it is invalid,
/// or with an exception caught in `tc` if reading it threw.
fn supported<'s>(
    tc: &mut v8::PinScope<'s, '_>,
    config: v8::Local<'s, v8::Value>,
    decoding: bool,
) -> Result<bool, &'static str> {
    let Ok(config) = v8::Local::<v8::Object>::try_from(config) else {
        return Err("parameter 1 is not an object.");
    };
    let kind = member(tc, config, "type").ok_or("required member type is undefined.")?;
    let kind = kind.to_string(tc).ok_or("")?.to_rust_string_lossy(tc);
    let types: &[&str] = if decoding {
        &DECODING_TYPES
    } else {
        &ENCODING_TYPES
    };
    if !types.contains(&kind.as_str()) {
        return Err("invalid type.");
    }
    let video = member(tc, config, "video");
    let audio = member(tc, config, "audio");
    if video.is_none() && audio.is_none() {
        return Err("must specify video or audio configuration.");
    }
    if !decoding || member(tc, config, "keySystemConfiguration").is_some() {
        return Ok(false);
    }
    if let Some(video) = video {
        let numbers = ["width", "height", "bitrate", "framerate"];
        if !content_type_supported(tc, video)? || !positive(tc, video, &numbers)? {
            return Ok(false);
        }
    }
    if let Some(audio) = audio
        && !content_type_supported(tc, audio)?
    {
        return Ok(false);
    }
    Ok(true)
}

/// `object[name]`, or None if it is undefined.
fn member<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let key = v8_str(scope, name);
    object
        .get(scope, key.into())
        .filter(|value| !value.is_undefined())
}

fn content_type_supported<'s>(
    tc: &mut v8::PinScope<'s, '_>,
    config: v8::Local<'s, v8::Value>,
) -> Result<bool, &'static str> {
    let config =
        v8::Local::<v8::Object>::try_from(config).map_err(|_| "configuration is not an object.")?;
    let Some(content_type) = member(tc, config, "contentType") else {
        return Err("required member contentType is undefined.");
    };
    let content_type = content_type
        .to_string(tc)
        .ok_or("")?
        .to_rust_string_lossy(tc);
    Ok(is_mime_supported(&content_type))
}

fn positive<'s>(
    tc: &mut v8::PinScope<'s, '_>,
    config: v8::Local<'s, v8::Value>,
    names: &[&str],
) -> Result<bool, &'static str> {
    let config =
        v8::Local::<v8::Object>::try_from(config).map_err(|_| "configuration is not an object.")?;
    for name in names {
        let value = member(tc, config, name).map_or(Some(f64::NAN), |value| value.number_value(tc));
        let value = value.ok_or("")?;
        if value.is_nan() || value <= 0.0 {
            return Ok(false);
        }
    }
    Ok(true)
}
