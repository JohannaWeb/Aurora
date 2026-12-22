use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::text_encoding::buffer_source_bytes;
use crate::media::coded_frame::TrackType;

use super::mime::is_mime_supported;

pub(super) fn mse_is_type_supported_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let val = args.get(0);
    if val.is_undefined() || val.is_null() {
        rv.set(v8::Boolean::new(scope, false).into());
        return;
    }
    let mime = val
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    rv.set(v8::Boolean::new(scope, is_mime_supported(&mime)).into());
}

pub(super) fn element_node_id(
    scope: &mut v8::PinScope<'_, '_>,
    val: v8::Local<v8::Value>,
) -> Option<u32> {
    let obj = val.to_object(scope)?;
    let key = crate::js_v8::node_create::private_key(scope, crate::js_v8::node_create::NODE_ID);
    let id = obj.get_private(scope, key)?.uint32_value(scope)?;
    (id > 0).then_some(id)
}

pub(super) fn sb_add_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(node_id) = element_node_id(scope, args.get(0)) else {
        rv.set(v8::Boolean::new(scope, false).into());
        return;
    };
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        rv.set(v8::Boolean::new(scope, false).into());
        return;
    };
    let sb_id = args.get(1).uint32_value(scope).unwrap_or(0);
    let mime = args
        .get(2)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let mut players = registry.media_players.borrow_mut();
    let player = players.entry(node_id).or_default();
    let ok = player.add_source_buffer(sb_id, &mime).is_ok();
    rv.set(v8::Boolean::new(scope, ok).into());
}

pub(super) fn sb_remove_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _rv: v8::ReturnValue,
) {
    let Some(node_id) = element_node_id(scope, args.get(0)) else {
        return;
    };
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let sb_id = args.get(1).uint32_value(scope).unwrap_or(0);
    if let Some(player) = registry.media_players.borrow_mut().get_mut(&node_id) {
        player.remove_source_buffer(sb_id);
    }
}

pub(super) fn sb_prepare_append_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(node_id) = element_node_id(scope, args.get(0)) else {
        rv.set(v8::Boolean::new(scope, true).into());
        return;
    };
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        rv.set(v8::Boolean::new(scope, true).into());
        return;
    };
    let sb_id = args.get(1).uint32_value(scope).unwrap_or(0);
    let byte_len = args.get(2).uint32_value(scope).unwrap_or(0) as usize;
    let ok = registry
        .media_players
        .borrow_mut()
        .get_mut(&node_id)
        .is_none_or(|p| p.prepare_append(sb_id, byte_len).is_ok());
    if !ok {
        log::warn!(
            target: "aurora::media",
            "[MSE] QuotaExceededError on node={node_id} sb={sb_id} (requested={byte_len} bytes)"
        );
    }
    rv.set(v8::Boolean::new(scope, ok).into());
}

pub(super) fn sb_append_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(node_id) = element_node_id(scope, args.get(0)) else {
        rv.set(v8::null(scope).into());
        return;
    };
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        rv.set(v8::null(scope).into());
        return;
    };
    let sb_id = args.get(1).uint32_value(scope).unwrap_or(0);
    let Some(bytes) = buffer_source_bytes(args.get(2)) else {
        rv.set(v8::null(scope).into());
        return;
    };

    let result = {
        let mut players = registry.media_players.borrow_mut();
        let player = players.entry(node_id).or_default();
        player.append_and_parse(sb_id, &bytes)
    };

    let obj = v8::Object::new(scope);
    if let Some(err) = result.append_error {
        let head: String = bytes
            .iter()
            .take(16)
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(" ");
        log::warn!(
            target: "aurora::media",
            "[MSE] appendError on node={node_id} sb={sb_id} (len={} head=[{head}]): {err}",
            bytes.len()
        );
        let k = v8_str(scope, "appendError");
        let v = v8_str(scope, &err);
        obj.set(scope, k.into(), v.into());
    }
    let ir_k = v8_str(scope, "initReceived");
    let ir_v = v8::Boolean::new(scope, result.init_segment_received);
    obj.set(scope, ir_k.into(), ir_v.into());
    if let Some(dur) = result.init_duration_secs {
        let k = v8_str(scope, "initDuration");
        let v = v8::Number::new(scope, dur);
        obj.set(scope, k.into(), v.into());
    }
    if let Some(end) = result.highest_end_secs {
        let k = v8_str(scope, "highestEnd");
        let v = v8::Number::new(scope, end);
        obj.set(scope, k.into(), v.into());
    }
    let to_k = v8_str(scope, "timestampOffset");
    let to_v = v8::Number::new(scope, result.timestamp_offset_secs);
    obj.set(scope, to_k.into(), to_v.into());
    let tou_k = v8_str(scope, "timestampOffsetUpdated");
    let tou_v = v8::Boolean::new(scope, result.timestamp_offset_updated);
    obj.set(scope, tou_k.into(), tou_v.into());
    let hb_k = v8_str(scope, "hasBuffered");
    let hb_v = v8::Boolean::new(scope, result.has_buffered_frames);
    obj.set(scope, hb_k.into(), hb_v.into());
    if !result.new_tracks.is_empty() {
        let tracks_arr = v8::Array::new(scope, result.new_tracks.len() as i32);
        for (idx, (info, _)) in result.new_tracks.iter().enumerate() {
            let t_obj = v8::Object::new(scope);
            let id_k = v8_str(scope, "id");
            let id_v = v8_str(scope, &info.id.to_string());
            t_obj.set(scope, id_k.into(), id_v.into());
            let ty_k = v8_str(scope, "type");
            let ty_str = match info.track_type {
                TrackType::Audio => "audio",
                TrackType::Video => "video",
                TrackType::Text => "text",
            };
            let ty_v = v8_str(scope, ty_str);
            t_obj.set(scope, ty_k.into(), ty_v.into());
            let lg_k = v8_str(scope, "language");
            let lg_v = v8_str(scope, &info.language);
            t_obj.set(scope, lg_k.into(), lg_v.into());
            if info.codec_config.width > 0 && info.codec_config.height > 0 {
                let w_k = v8_str(scope, "width");
                let w_v = v8::Number::new(scope, info.codec_config.width as f64);
                t_obj.set(scope, w_k.into(), w_v.into());
                let h_k = v8_str(scope, "height");
                let h_v = v8::Number::new(scope, info.codec_config.height as f64);
                t_obj.set(scope, h_k.into(), h_v.into());
            }
            tracks_arr.set_index(scope, idx as u32, t_obj.into());
        }
        let nt_k = v8_str(scope, "newTracks");
        obj.set(scope, nt_k.into(), tracks_arr.into());
    }
    rv.set(obj.into());
}

pub(super) fn sb_buffered_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let ranges = element_node_id(scope, args.get(0))
        .and_then(|node_id| {
            let registry = scope.get_current_context().get_slot::<NodeRegistry>()?;
            let sb_id = args.get(1).uint32_value(scope).unwrap_or(0);
            let players = registry.media_players.borrow();
            players.get(&node_id).map(|p| p.buffered_ranges(sb_id))
        })
        .unwrap_or_default();
    rv.set(ranges_to_js(scope, &ranges).into());
}

/// `[[start, end], …]`
pub(in crate::js_v8) fn ranges_to_js<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    ranges: &[(f64, f64)],
) -> v8::Local<'s, v8::Array> {
    let arr = v8::Array::new(scope, ranges.len() as i32);
    for (idx, (start, end)) in ranges.iter().enumerate() {
        let pair = v8::Array::new(scope, 2);
        let s = v8::Number::new(scope, *start);
        let e = v8::Number::new(scope, *end);
        pair.set_index(scope, 0, s.into());
        pair.set_index(scope, 1, e.into());
        arr.set_index(scope, idx as u32, pair.into());
    }
    arr
}
