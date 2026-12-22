//! One-shot callbacks for decoded video frames submitted to the compositor.
use std::collections::BTreeMap;

use crate::js_v8::node_create::{this_interface, v8_str};
use crate::js_v8::registry::NodeRegistry;
use crate::media::video_frame::DecodedVideoFrame;

#[derive(Default)]
pub(in crate::js_v8) struct VideoFrameCallbacks {
    next_id: u32,
    presented_frames: u32,
    pending: BTreeMap<u32, v8::Global<v8::Function>>,
    // Keep request order even when the unsigned handle counter wraps.
    order: Vec<u32>,
}

pub(in crate::js_v8) fn request(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(data) = this_interface(scope, &args, "HTMLVideoElement") else {
        return;
    };
    let Ok(callback) = v8::Local::<v8::Function>::try_from(args.get(0)) else {
        return crate::js_v8::runtime::type_error(scope, "Expected a video frame callback");
    };
    let node_id = data.registry.register(data.node);
    let mut callbacks = data.registry.video_frame_callbacks.borrow_mut();
    let state = callbacks.entry(node_id).or_default();
    let id = loop {
        state.next_id = state.next_id.wrapping_add(1);
        if !state.pending.contains_key(&state.next_id) {
            break state.next_id;
        }
    };
    state.pending.insert(id, v8::Global::new(scope, callback));
    state.order.push(id);
    retval.set_uint32(id);
}

pub(in crate::js_v8) fn cancel(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(data) = this_interface(scope, &args, "HTMLVideoElement") else {
        return;
    };
    if args.length() == 0 {
        return crate::js_v8::runtime::type_error(scope, "Expected a video frame callback handle");
    }
    let Some(id) = args.get(0).uint32_value(scope) else {
        return;
    };
    let Some(node_id) = data.registry.node_id(&data.node) else {
        return;
    };
    if let Some(state) = data
        .registry
        .video_frame_callbacks
        .borrow_mut()
        .get_mut(&node_id)
    {
        state.pending.remove(&id);
        state.order.retain(|&queued| queued != id);
    }
}

pub(super) fn submitted(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    node_id: u32,
    frame: FrameMetadata,
) {
    let (batch, presented_frames) = {
        let mut callbacks = registry.video_frame_callbacks.borrow_mut();
        let state = callbacks.entry(node_id).or_default();
        state.presented_frames = state.presented_frames.wrapping_add(1);
        (std::mem::take(&mut state.order), state.presented_frames)
    };
    if batch.is_empty() {
        return;
    }

    // Window callbacks run immediately before painting. Aurora does not yet
    // have a display-time prediction from the compositor, so use submission
    // time for both timestamps.
    let now = registry.performance.borrow().now_ms();
    for id in batch {
        let callback = registry
            .video_frame_callbacks
            .borrow_mut()
            .get_mut(&node_id)
            .and_then(|state| state.pending.remove(&id));
        let Some(callback) = callback else {
            // An earlier callback in this batch cancelled this one.
            continue;
        };
        v8::tc_scope!(let scope, scope);
        let callback = v8::Local::new(scope, callback);
        let metadata = v8::Object::new(scope);
        for (key, value) in [
            ("presentationTime", now),
            ("expectedDisplayTime", now),
            ("width", f64::from(frame.width)),
            ("height", f64::from(frame.height)),
            ("mediaTime", frame.media_time),
            ("presentedFrames", f64::from(presented_frames)),
        ] {
            let key = v8_str(scope, key);
            let value = v8::Number::new(scope, value);
            metadata.create_data_property(scope, key.into(), value.into());
        }
        let timestamp = v8::Number::new(scope, now);
        let receiver = v8::undefined(scope);
        if callback
            .call(scope, receiver.into(), &[timestamp.into(), metadata.into()])
            .is_none()
        {
            log::warn!(target: "aurora::js", "video frame callback: {}", crate::js_v8::runtime::exception_message(scope, "threw"));
        }
    }
}

pub(super) struct FrameMetadata {
    width: u32,
    height: u32,
    media_time: f64,
}

impl From<&DecodedVideoFrame> for FrameMetadata {
    fn from(frame: &DecodedVideoFrame) -> Self {
        Self {
            width: frame.width,
            height: frame.height,
            media_time: frame.pts_secs,
        }
    }
}
