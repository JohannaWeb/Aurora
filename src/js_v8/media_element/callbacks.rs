//! Members whose types the IDL generator does not know.

use super::{error, mse, run_on, with_element};
use crate::js_v8::node_create::{NodeData, this_interface, v8_str};

fn this_media(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Option<NodeData> {
    this_interface(scope, args, "HTMLMediaElement")
}

/// `play()`. WebIDL turns exceptions of a promise operation into rejections.
pub(in crate::js_v8) fn play(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(resolver) = v8::PromiseResolver::new(scope) else {
        return;
    };
    rv.set(resolver.get_promise(scope).into());
    v8::tc_scope!(let scope, scope);
    match this_media(scope, &args) {
        Some(this) => {
            let promise = v8::Global::new(scope, resolver);
            run_on(scope, &this.registry, &this.node, |steps| {
                steps.play(promise)
            });
        }
        None => {
            if let Some(exception) = scope.exception() {
                scope.reset();
                resolver.reject(scope, exception);
            }
        }
    }
}

pub(in crate::js_v8) fn error_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(this) = this_media(scope, &args) else {
        return;
    };
    rv.set_null();
    let current = with_element(&this.registry, &this.node, |el| {
        let error = el.steps.error.clone()?;
        // The same object until the error changes.
        let object = el.error.as_ref().filter(|(known, _)| *known == error);
        Some((error, object.map(|(_, object)| object.clone())))
    });
    let object = match current {
        None => return,
        Some((_, Some(object))) => v8::Local::new(scope, object),
        Some((error, None)) => {
            let object = error::create(scope, &error);
            let known = (error, v8::Global::new(scope, object));
            with_element(&this.registry, &this.node, |el| el.error = Some(known));
            object
        }
    };
    rv.set(object.into());
}

pub(in crate::js_v8) fn src_object_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(this) = this_media(scope, &args) else {
        return;
    };
    match with_element(&this.registry, &this.node, |el| el.src_object.clone()) {
        Some(object) => rv.set(v8::Local::new(scope, object).into()),
        None => rv.set_null(),
    }
}

pub(in crate::js_v8) fn src_object_set(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(this) = this_media(scope, &args) else {
        return;
    };
    let value = v8::Local::new(scope, args.get(0));
    let object = if value.is_null_or_undefined() {
        None
    } else {
        let is_provider = mse::call(scope, "isProvider", &[value]).is_some_and(|ok| ok.is_true());
        let Some(object) = value.to_object(scope).filter(|_| is_provider) else {
            let message = "The provided value is not a MediaSource or Blob.";
            return crate::js_v8::runtime::type_error(scope, message);
        };
        Some(v8::Global::new(scope, object))
    };
    with_element(&this.registry, &this.node, |el| el.src_object = object);
    run_on(scope, &this.registry, &this.node, |steps| steps.load(false));
}

/// Which `TimeRanges` to make.
enum Ranges {
    Buffered,
    Seekable,
}

fn ranges(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
    rv: &mut v8::ReturnValue,
    which: Ranges,
) {
    let Some(this) = this_media(scope, args) else {
        return;
    };
    let (source, duration) = with_element(&this.registry, &this.node, |el| {
        (el.media_source.clone(), el.steps.duration)
    });
    let value = match (source, which) {
        (Some(source), which) => {
            let name = match which {
                Ranges::Buffered => "buffered",
                Ranges::Seekable => "seekable",
            };
            let source = v8::Local::new(scope, source);
            mse::call(scope, name, &[source.into()])
        }
        (None, Ranges::Buffered) => {
            let id = this.registry.register(this.node.clone());
            let buffered = {
                let players = this.registry.media_players.borrow();
                players.get(&id).map(|player| player.direct_buffered())
            };
            time_ranges(scope, &buffered.unwrap_or_default())
        }
        (None, Ranges::Seekable) if duration.is_finite() && duration > 0.0 => {
            time_ranges(scope, &[(0.0, duration)])
        }
        (None, Ranges::Seekable) => time_ranges(scope, &[]),
    };
    if let Some(value) = value {
        rv.set(value);
    }
}

fn time_ranges<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    ranges: &[(f64, f64)],
) -> Option<v8::Local<'s, v8::Value>> {
    let ranges = crate::js_v8::media_source::ranges_to_js(scope, ranges);
    mse::call(scope, "timeRanges", &[ranges.into()])
}

pub(in crate::js_v8) fn buffered_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    ranges(scope, &args, &mut rv, Ranges::Buffered);
}

pub(in crate::js_v8) fn seekable_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    ranges(scope, &args, &mut rv, Ranges::Seekable);
}

/// Everything up to the current position: Aurora does not track what was
/// skipped.
pub(in crate::js_v8) fn played_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(this) = this_media(scope, &args) else {
        return;
    };
    let played = with_element(&this.registry, &this.node, |el| el.steps.current_time());
    let ranges = [(0.0, played)];
    if let Some(value) = time_ranges(scope, if played > 0.0 { &ranges } else { &[] }) {
        rv.set(value);
    }
}

/// `getVideoPlaybackQuality()`.
pub(in crate::js_v8) fn video_playback_quality(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(this) = this_interface(scope, &args, "HTMLVideoElement") else {
        return;
    };
    let id = this.registry.register(this.node.clone());
    let (total, dropped) = {
        let players = this.registry.media_players.borrow();
        players.get(&id).map_or((0, 0), |p| p.quality_counts())
    };
    let quality = v8::Object::new(scope);
    let now = this.registry.performance.borrow().now_ms();
    for (name, value) in [
        ("creationTime", now),
        ("totalVideoFrames", total as f64),
        ("droppedVideoFrames", dropped as f64),
        ("corruptedVideoFrames", 0.0),
    ] {
        let key = v8_str(scope, name);
        let value = v8::Number::new(scope, value);
        quality.create_data_property(scope, key.into(), value.into());
    }
    rv.set(quality.into());
}
