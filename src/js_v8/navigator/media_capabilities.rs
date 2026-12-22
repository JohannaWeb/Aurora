//! `navigator.mediaCapabilities`, a `MediaCapabilities`
//! <https://w3c.github.io/media-capabilities/#media-capabilities-interface>:
//! whether Aurora's decoders handle a configuration, and how well. It has no
//! encoders and no key systems.

use std::rc::Rc;

use super::super::media_source::{MediaType, codec_named};
use super::super::node_create::v8_str;
use super::interface::{illegal_invocation, interface, operation};
use crate::media::coded_frame::{CodecId, TrackType};
use crate::media::decoder_producers::{
    DecoderCapabilities, audio_capabilities, video_capabilities,
};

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
        match capabilities(tc, config, decoding) {
            Ok(capabilities) => Ok(capabilities),
            Err(message) => Err(tc
                .exception()
                .map(|exception| v8::Global::new(tc, exception))
                .ok_or(message)),
        }
    };
    match outcome {
        Ok(capabilities) => {
            let result = v8::Object::new(scope);
            for (key, flag) in [
                ("supported", capabilities.is_some()),
                ("smooth", capabilities.is_some_and(|c| c.smooth)),
                (
                    "powerEfficient",
                    capabilities.is_some_and(|c| c.power_efficient),
                ),
            ] {
                let key = v8_str(scope, key);
                let flag = v8::Boolean::new(scope, flag);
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

/// How well Aurora handles a valid `config`, or None if it does not; Err with
/// why it is invalid, or with an exception caught in `tc` if reading it threw.
fn capabilities<'s>(
    tc: &mut v8::PinScope<'s, '_>,
    config: v8::Local<'s, v8::Value>,
    decoding: bool,
) -> Result<Option<DecoderCapabilities>, &'static str> {
    let Ok(config) = v8::Local::<v8::Object>::try_from(config) else {
        return Err("parameter 1 is not an object.");
    };
    let audio = member(tc, config, "audio")?;
    let video = member(tc, config, "video")?;
    let key_system = member(tc, config, "keySystemConfiguration")?;
    let kind = member(tc, config, "type")?.ok_or("required member type is undefined.")?;
    let kind = kind.to_string(tc).ok_or("")?.to_rust_string_lossy(tc);
    let types: &[&str] = if decoding {
        &DECODING_TYPES
    } else {
        &ENCODING_TYPES
    };
    if !types.contains(&kind.as_str()) {
        return Err("invalid type.");
    }
    if video.is_none() && audio.is_none() {
        return Err("must specify video or audio configuration.");
    }
    let rtp = kind == "webrtc";
    if rtp && decoding && key_system.is_some() {
        return Err("keySystemConfiguration is not applicable to type webrtc.");
    }
    let mut parts = Vec::new();
    if let Some(audio) = audio {
        parts.push(audio_part(tc, audio, &kind)?);
    }
    if let Some(video) = video {
        parts.push(video_part(tc, video, &kind)?);
    }
    if !decoding || key_system.is_some() {
        return Ok(None);
    }
    let combined = parts.into_iter().reduce(|a, b| {
        let (a, b) = (a?, b?);
        Some(DecoderCapabilities {
            smooth: a.smooth && b.smooth,
            power_efficient: a.power_efficient && b.power_efficient,
        })
    });
    Ok(combined.flatten())
}

/// A `VideoConfiguration`.
fn video_part<'s>(
    tc: &mut v8::PinScope<'s, '_>,
    config: v8::Local<'s, v8::Value>,
    kind: &str,
) -> Result<Option<DecoderCapabilities>, &'static str> {
    let config = dictionary(config)?;
    number(tc, config, "bitrate")?;
    let media_type = content_type(tc, config, TrackType::Video, kind == "webrtc")?;
    let framerate = number(tc, config, "framerate")?;
    let height = number(tc, config, "height")?;
    let width = number(tc, config, "width")?;
    if !framerate.is_finite() || framerate <= 0.0 {
        return Err("framerate must be finite and greater than 0.");
    }
    Ok(decoded_codec(&media_type, kind)
        .and_then(|codec| video_capabilities(codec, width as u32, height as u32, framerate)))
}

/// An `AudioConfiguration`.
fn audio_part<'s>(
    tc: &mut v8::PinScope<'s, '_>,
    config: v8::Local<'s, v8::Value>,
    kind: &str,
) -> Result<Option<DecoderCapabilities>, &'static str> {
    let config = dictionary(config)?;
    let media_type = content_type(tc, config, TrackType::Audio, kind == "webrtc")?;
    Ok(decoded_codec(&media_type, kind).and_then(audio_capabilities))
}

/// The codec to decode, if Aurora can demux it from a source of this `kind`.
/// RTP is not supported.
fn decoded_codec(media_type: &MediaType, kind: &str) -> Option<CodecId> {
    match (kind, media_type.single_codec()) {
        ("media-source", Some(codec)) => media_type.codec_id(codec),
        ("file", Some(codec)) => media_type.file_codec_id(codec),
        ("file", None) => media_type.implied_codec(),
        _ => None,
    }
}

/// The `contentType` of a `track` configuration, checked per
/// <https://w3c.github.io/media-capabilities/#check-mime-type-validity>.
fn content_type<'s>(
    tc: &mut v8::PinScope<'s, '_>,
    config: v8::Local<'s, v8::Object>,
    track: TrackType,
    rtp: bool,
) -> Result<MediaType, &'static str> {
    let value =
        member(tc, config, "contentType")?.ok_or("required member contentType is undefined.")?;
    let value = value.to_string(tc).ok_or("")?.to_rust_string_lossy(tc);
    let media_type = MediaType::parse(&value).ok_or("contentType is not a valid media type.")?;
    let (kind, wrong_kind) = match track {
        TrackType::Audio => ("audio", "contentType is not an audio type."),
        _ => ("video", "contentType is not a video type."),
    };
    if media_type.kind() != kind && media_type.kind() != "application" {
        return Err(wrong_kind);
    }
    if rtp {
        return Ok(media_type);
    }
    if media_type.implies_its_codec() {
        if media_type.has_parameters() {
            return Err("contentType must not have parameters for a single-codec format.");
        }
        return Ok(media_type);
    }
    let codec = media_type
        .single_codec()
        .ok_or("contentType must have a codecs parameter with one codec, and no other.")?;
    let codec = codec_named(&codec.to_ascii_lowercase());
    if codec.is_some_and(|codec| codec.track_type() != track) {
        return Err(wrong_kind);
    }
    Ok(media_type)
}

fn dictionary<'s>(
    value: v8::Local<'s, v8::Value>,
) -> Result<v8::Local<'s, v8::Object>, &'static str> {
    v8::Local::<v8::Object>::try_from(value).map_err(|_| "configuration is not an object.")
}

/// The required number `object[name]`.
fn number<'s>(
    tc: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<f64, &'static str> {
    member(tc, object, name)?
        .ok_or("a required member of the video configuration is undefined.")?
        .number_value(tc)
        .ok_or("")
}

/// `object[name]`, or None if it is undefined. Err if reading it threw.
fn member<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<Option<v8::Local<'s, v8::Value>>, &'static str> {
    let key = v8_str(scope, name);
    let value = object.get(scope, key.into()).ok_or("")?;
    Ok(Some(value).filter(|value| !value.is_undefined()))
}
