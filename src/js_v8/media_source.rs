//! Media Source Extensions (W3C MSE): `MediaSource`, `SourceBuffer`,
//! `SourceBufferList`, `TimeRanges`, and the `URL.createObjectURL` /
//! `URL.revokeObjectURL` object registry.
//!
//! Every JS `SourceBuffer` delegates directly to a native Rust
//! [`crate::media::source_buffer_processor::SourceBufferProcessor`] hosted on
//! the attached media element's [`crate::media::mse::MseMediaPlayer`]. Byte
//! stream validation, elementary demuxing, Coded Frame Processing, Coded Frame
//! Removal, Coded Frame Eviction, and `buffered` range computation are all
//! driven by the single spec-compliant Rust pipeline.

use super::node_create::v8_str;
use super::registry::NodeRegistry;
use super::text_encoding::buffer_source_bytes;
use crate::media::coded_frame::TrackType;
use crate::media::source_buffer_processor::AppendMode;
use std::rc::Rc;
use std::time::Instant;

/// Check whether `mime` is a supported MSE container + codecs string.
///
/// Follows RFC 6381 / MSE rules: MP4 and WebM containers require an explicit,
/// non-empty `codecs` parameter whose entries are all supported by Aurora's
/// software/FFmpeg decode pipeline.
pub(crate) fn is_mime_supported(mime: &str) -> bool {
    let trimmed = mime.trim();
    if trimmed.is_empty() {
        return false;
    }

    let mut parts = trimmed.split(';');
    let essence = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let container = match essence.as_str() {
        "video/mp4" => Container::VideoMp4,
        "audio/mp4" => Container::AudioMp4,
        "video/webm" => Container::VideoWebm,
        "audio/webm" => Container::AudioWebm,
        _ => return false,
    };

    let mut codecs_param: Option<String> = None;
    for raw_param in parts {
        let param = raw_param.trim();
        if param.is_empty() {
            continue;
        }
        let Some((name, val)) = param.split_once('=') else {
            return false;
        };
        let name_lc = name.trim().to_ascii_lowercase();
        let val = val.trim();
        let unquoted = if let Some(rest) = val.strip_prefix('"') {
            let Some(inner) = rest.strip_suffix('"') else {
                return false;
            };
            inner
        } else if let Some(rest) = val.strip_prefix('\'') {
            let Some(inner) = rest.strip_suffix('\'') else {
                return false;
            };
            inner
        } else {
            val
        };
        if name_lc == "codecs" {
            if codecs_param.is_some() {
                return false;
            }
            codecs_param = Some(unquoted.to_string());
        }
    }

    let Some(codecs_str) = codecs_param else {
        return false;
    };
    codecs_str
        .split(',')
        .all(|codec| is_codec_supported(container, codec))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Container {
    VideoMp4,
    AudioMp4,
    VideoWebm,
    AudioWebm,
}

fn is_codec_supported(container: Container, codec: &str) -> bool {
    let lc = codec.trim().to_ascii_lowercase();
    if lc.is_empty() {
        return false;
    }
    let is_mp4_audio = || {
        matches!(
            lc.as_str(),
            "mp4a.40.2" | "mp4a.40.5" | "mp4a.40.29" | "mp4a.67" | "opus" | "flac"
        )
    };
    let is_mp4_video = || {
        lc == "avc1"
            || lc.starts_with("avc1.")
            || lc == "avc3"
            || lc.starts_with("avc3.")
            || lc == "vp09"
            || lc.starts_with("vp09.")
            || lc == "vp9"
            || lc == "av01"
            || lc.starts_with("av01.")
    };
    let is_webm_audio = || lc == "opus" || lc == "vorbis";
    let is_webm_video = || {
        lc == "vp8"
            || lc == "vp9"
            || lc == "vp09"
            || lc.starts_with("vp09.")
            || lc == "av01"
            || lc.starts_with("av01.")
    };

    match container {
        Container::VideoMp4 => is_mp4_video() || is_mp4_audio(),
        Container::AudioMp4 => is_mp4_audio(),
        Container::VideoWebm => is_webm_video() || is_webm_audio(),
        Container::AudioWebm => is_webm_audio(),
    }
}

// ---------------------------------------------------------------------------
// V8 native callbacks bridging JS MediaSource/SourceBuffer -> MseMediaPlayer
// ---------------------------------------------------------------------------

fn mse_is_type_supported_cb(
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

fn element_node_id(scope: &mut v8::PinScope<'_, '_>, val: v8::Local<v8::Value>) -> Option<u32> {
    let obj = val.to_object(scope)?;
    let key = v8_str(scope, "__aurora_node_id");
    let id = obj.get(scope, key.into())?.uint32_value(scope)?;
    (id > 0).then_some(id)
}

fn sb_add_cb(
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

fn sb_remove_cb(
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

fn sb_prepare_append_cb(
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

fn sb_append_cb(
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

fn sb_buffered_cb(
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

    let arr = v8::Array::new(scope, ranges.len() as i32);
    for (idx, (start, end)) in ranges.iter().enumerate() {
        let pair = v8::Array::new(scope, 2);
        let s = v8::Number::new(scope, *start);
        let e = v8::Number::new(scope, *end);
        pair.set_index(scope, 0, s.into());
        pair.set_index(scope, 1, e.into());
        arr.set_index(scope, idx as u32, pair.into());
    }
    rv.set(arr.into());
}

fn sb_remove_range_cb(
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
    let start = args.get(2).number_value(scope).unwrap_or(0.0);
    let end = args.get(3).number_value(scope).unwrap_or(0.0);
    if let Some(player) = registry.media_players.borrow_mut().get_mut(&node_id) {
        player.remove_range(sb_id, start, end);
    }
}

fn sb_abort_cb(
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
        player.abort_source_buffer(sb_id);
    }
}

fn sb_change_type_cb(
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
    let ok = registry
        .media_players
        .borrow_mut()
        .get_mut(&node_id)
        .is_some_and(|p| p.change_type(sb_id, &mime).is_ok());
    rv.set(v8::Boolean::new(scope, ok).into());
}

fn sb_set_prop_cb(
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
    let prop = args
        .get(2)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let mut players = registry.media_players.borrow_mut();
    let Some(player) = players.get_mut(&node_id) else {
        rv.set(v8::Boolean::new(scope, true).into());
        return;
    };
    match prop.as_str() {
        "mode" => {
            if player.is_sb_parsing_media_segment(sb_id) {
                rv.set(v8::Boolean::new(scope, false).into());
                return;
            }
            let val = args
                .get(3)
                .to_string(scope)
                .map(|s| s.to_rust_string_lossy(scope))
                .unwrap_or_default();
            let mode = if val == "sequence" {
                AppendMode::Sequence
            } else {
                AppendMode::Segments
            };
            player.set_sb_mode(sb_id, mode);
        }
        "timestampOffset" => {
            if player.is_sb_parsing_media_segment(sb_id) {
                rv.set(v8::Boolean::new(scope, false).into());
                return;
            }
            if let Some(v) = args.get(3).number_value(scope) {
                player.set_sb_timestamp_offset(sb_id, v);
            }
        }
        "appendWindowStart" => {
            if let Some(v) = args.get(3).number_value(scope) {
                player.set_sb_append_window_start(sb_id, v);
            }
        }
        "appendWindowEnd" => {
            if let Some(v) = args.get(3).number_value(scope) {
                player.set_sb_append_window_end(sb_id, v);
            }
        }
        _ => {}
    }
    rv.set(v8::Boolean::new(scope, true).into());
}

fn mse_highest_buffered_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let (max_start, max_end) = element_node_id(scope, args.get(0))
        .and_then(|node_id| {
            let registry = scope.get_current_context().get_slot::<NodeRegistry>()?;
            let players = registry.media_players.borrow();
            players.get(&node_id).map(|p| p.highest_buffered_bounds())
        })
        .unwrap_or((0.0, 0.0));
    let arr = v8::Array::new(scope, 2);
    let s = v8::Number::new(scope, max_start);
    let e = v8::Number::new(scope, max_end);
    arr.set_index(scope, 0, s.into());
    arr.set_index(scope, 1, e.into());
    rv.set(arr.into());
}

fn media_control_cb(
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
    let cmd = args
        .get(1)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let now = crate::clock::now();
    let mut players = registry.media_players.borrow_mut();
    if cmd == "detach" {
        if let Some(player) = players.get_mut(&node_id) {
            player.reset();
        }
        return;
    }
    let player = players.entry(node_id).or_default();
    match cmd.as_str() {
        "play" => player.play(now),
        "pause" => player.pause(now),
        "seek" => {
            if let Some(t) = args.get(2).number_value(scope) {
                player.seek(t, now);
            }
        }
        "rate" => {
            if let Some(r) = args.get(2).number_value(scope) {
                player.set_playback_rate(r, now);
            }
        }
        "volume" => {
            if let Some(v) = args.get(2).number_value(scope) {
                player.set_volume(v);
            }
        }
        "muted" => player.set_muted(args.get(2).boolean_value(scope)),
        "duration" => {
            if let Some(d) = args.get(2).number_value(scope) {
                player.set_duration(d);
            }
        }
        "ended" => player.set_media_source_ended(args.get(2).boolean_value(scope)),
        _ => {}
    }
}

fn media_quality_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let (total, dropped) = element_node_id(scope, args.get(0))
        .and_then(|node_id| {
            let registry = scope.get_current_context().get_slot::<NodeRegistry>()?;
            let players = registry.media_players.borrow();
            players.get(&node_id).map(|p| p.quality_counts())
        })
        .unwrap_or((0, 0));

    let obj = v8::Object::new(scope);
    let tk = v8_str(scope, "totalVideoFrames");
    let tv = v8::Number::new(scope, total as f64);
    obj.set(scope, tk.into(), tv.into());
    let dk = v8_str(scope, "droppedVideoFrames");
    let dv = v8::Number::new(scope, dropped as f64);
    obj.set(scope, dk.into(), dv.into());
    let ck = v8_str(scope, "corruptedVideoFrames");
    let cv = v8::Number::new(scope, 0.0);
    obj.set(scope, ck.into(), cv.into());
    rv.set(obj.into());
}

fn fullscreen_change_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _rv: v8::ReturnValue,
) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let enter = args.get(0).boolean_value(scope);
    registry.pending_fullscreen.set(Some(enter));
}

/// True if any `<video>`/`<audio>` element is currently playing or decoding frames.
pub(super) fn has_active_players(registry: &NodeRegistry) -> bool {
    registry
        .media_players
        .borrow()
        .values()
        .any(|p| p.is_active())
}

/// True if any background FFmpeg decoder producer is awaiting its first decoded frame.
pub(super) fn has_pending_decodes(registry: &NodeRegistry) -> bool {
    registry
        .media_players
        .borrow()
        .values()
        .any(|p| p.has_pending_decode())
}

/// Advance all MSE media players, upload new video frames into Blitz, and sync
/// playback state (`currentTime`, `videoWidth`/`videoHeight`, `timeupdate`, `ended`)
/// back to each JS `<video>`/`<audio>` element.
///
/// Returns `true` when at least one video frame was uploaded or JS state changed.
pub(super) fn advance_players(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    now: Instant,
) -> bool {
    if registry.media_players.borrow().is_empty() {
        return false;
    }

    let mut updates = Vec::new();
    let render_doc = registry.render_document();
    {
        let mut players = registry.media_players.borrow_mut();
        for (&node_id, player) in players.iter_mut() {
            let mut update = player.advance(now);
            if update.frame.is_none()
                && let Some(ref doc_rc) = render_doc
                && let Some(dom_node) = registry.nodes.borrow().get(&node_id).cloned()
                && !doc_rc.borrow().element_has_raster_frame(&dom_node)
                && let Some(current) = player.current_frame()
            {
                update.frame = Some(current);
            }
            updates.push((node_id, update));
        }
    }

    let mut changed = false;
    for (node_id, update) in updates {
        if let Some(frame) = update.frame
            && let Some(ref doc_rc) = render_doc
            && let Some(dom_node) = registry.nodes.borrow().get(&node_id).cloned()
            && doc_rc.borrow_mut().queue_video_frame(&dom_node, frame)
        {
            changed = true;
        }

        if (update.timeupdate_due
            || update.dimensions_changed
            || update.newly_ended
            || update.newly_waiting
            || update.newly_resumed)
            && let Some(wrapper) = registry.lookup_js_wrapper(scope, node_id)
        {
            let hook_key = v8_str(scope, "__aurora_media_sync__");
            if let Some(hook_val) = wrapper.get(scope, hook_key.into())
                && let Ok(hook_fn) = v8::Local::<v8::Function>::try_from(hook_val)
            {
                let info = v8::Object::new(scope);
                let ct_k = v8_str(scope, "currentTime");
                let ct_v = v8::Number::new(scope, update.current_time);
                info.set(scope, ct_k.into(), ct_v.into());
                let vw_k = v8_str(scope, "videoWidth");
                let vw_v = v8::Integer::new_from_unsigned(scope, update.video_width);
                info.set(scope, vw_k.into(), vw_v.into());
                let vh_k = v8_str(scope, "videoHeight");
                let vh_v = v8::Integer::new_from_unsigned(scope, update.video_height);
                info.set(scope, vh_k.into(), vh_v.into());
                let dc_k = v8_str(scope, "dimensionsChanged");
                let dc_v = v8::Boolean::new(scope, update.dimensions_changed);
                info.set(scope, dc_k.into(), dc_v.into());
                let tu_k = v8_str(scope, "timeupdate");
                let tu_v = v8::Boolean::new(scope, update.timeupdate_due);
                info.set(scope, tu_k.into(), tu_v.into());
                let en_k = v8_str(scope, "ended");
                let en_v = v8::Boolean::new(scope, update.newly_ended);
                info.set(scope, en_k.into(), en_v.into());
                let wt_k = v8_str(scope, "waiting");
                let wt_v = v8::Boolean::new(scope, update.newly_waiting);
                info.set(scope, wt_k.into(), wt_v.into());
                let rs_k = v8_str(scope, "resumed");
                let rs_v = v8::Boolean::new(scope, update.newly_resumed);
                info.set(scope, rs_k.into(), rs_v.into());

                v8::tc_scope!(let tc, scope);
                let _ = hook_fn.call(tc, wrapper.into(), &[info.into()]);
                changed = true;
            }
        }
    }

    changed
}

/// Install `TimeRanges`, `SourceBufferList`, `SourceBuffer`, `MediaSource`,
/// and the `URL.createObjectURL` / `URL.revokeObjectURL` object registry.
///
/// Must run after `v8_base.js` and `event_constructors.js` (so `EventTarget`,
/// `Event`, `DOMException`, and `URL` exist) and before `v8_post.js` (so
/// media elements and `navigator.mediaCapabilities` can bind to MSE).
pub(super) fn install(scope: &mut v8::PinScope<'_, '_>) {
    let global = scope.get_current_context().global(scope);
    macro_rules! bind_fn {
        ($name:literal, $cb:ident) => {
            if let Some(f) = v8::Function::new(scope, $cb) {
                let k = v8_str(scope, $name);
                global.set(scope, k.into(), f.into());
            }
        };
    }
    bind_fn!("__aurora_mse_is_type_supported__", mse_is_type_supported_cb);
    bind_fn!("__aurora_mse_sb_add__", sb_add_cb);
    bind_fn!("__aurora_mse_sb_remove__", sb_remove_cb);
    bind_fn!("__aurora_mse_sb_prepare_append__", sb_prepare_append_cb);
    bind_fn!("__aurora_mse_sb_append__", sb_append_cb);
    bind_fn!("__aurora_mse_sb_buffered__", sb_buffered_cb);
    bind_fn!("__aurora_mse_sb_remove_range__", sb_remove_range_cb);
    bind_fn!("__aurora_mse_sb_abort__", sb_abort_cb);
    bind_fn!("__aurora_mse_sb_change_type__", sb_change_type_cb);
    bind_fn!("__aurora_mse_sb_set_prop__", sb_set_prop_cb);
    bind_fn!("__aurora_mse_highest_buffered__", mse_highest_buffered_cb);
    bind_fn!("__aurora_media_control__", media_control_cb);
    bind_fn!("__aurora_media_quality__", media_quality_cb);
    bind_fn!("__aurora_fullscreen_change__", fullscreen_change_cb);

    v8::tc_scope!(let scope, scope);
    let source = r#"
        (function() {
            var MERGE_EPS = 1e-6;

            // Schedule on the window task queue, after the current microtask checkpoint.
            var queueTask = globalThis.setTimeout;
            function queueEvent(target, name) {
                queueTask(function() { target.dispatchEvent(new Event(name)); }, 0);
            }

            function defineToStringTag(proto, name) {
                Object.defineProperty(proto, Symbol.toStringTag, {
                    value: name,
                    configurable: true
                });
            }

            function normalizeRanges(ranges) {
                if (!ranges || !ranges.length) return [];
                var copy = [];
                for (var i = 0; i < ranges.length; i++) {
                    var r = ranges[i];
                    if (r && r.length >= 2 && isFinite(r[0]) && isFinite(r[1]) && r[1] >= r[0]) {
                        copy.push([Number(r[0]), Number(r[1])]);
                    }
                }
                if (!copy.length) return [];
                copy.sort(function(a, b) { return a[0] - b[0] || a[1] - b[1]; });
                var merged = [copy[0]];
                for (var j = 1; j < copy.length; j++) {
                    var prev = merged[merged.length - 1];
                    var cur = copy[j];
                    if (cur[0] <= prev[1] + MERGE_EPS) {
                        if (cur[1] > prev[1]) prev[1] = cur[1];
                    } else {
                        merged.push(cur);
                    }
                }
                return merged;
            }

            function intersectRanges(a, b) {
                var out = [];
                var i = 0, j = 0;
                while (i < a.length && j < b.length) {
                    var s = Math.max(a[i][0], b[j][0]);
                    var e = Math.min(a[i][1], b[j][1]);
                    if (e > s) out.push([s, e]);
                    if (a[i][1] < b[j][1]) i++;
                    else j++;
                }
                return out;
            }

            // ---------------------------------------------------------------
            // TimeRanges
            // ---------------------------------------------------------------
            function TimeRanges(ranges) {
                this._ranges = normalizeRanges(ranges);
            }
            defineToStringTag(TimeRanges.prototype, 'TimeRanges');
            Object.defineProperty(TimeRanges.prototype, 'length', {
                get: function() { return this._ranges.length; },
                enumerable: true,
                configurable: true
            });
            TimeRanges.prototype.start = function(index) {
                var i = Number(index);
                if (!isFinite(i) || i < 0 || Math.floor(i) >= this._ranges.length) {
                    throw new DOMException('Failed to execute \'start\' on \'TimeRanges\': The index provided (' + index + ') is out of range.', 'IndexSizeError');
                }
                return this._ranges[Math.floor(i)][0];
            };
            TimeRanges.prototype.end = function(index) {
                var i = Number(index);
                if (!isFinite(i) || i < 0 || Math.floor(i) >= this._ranges.length) {
                    throw new DOMException('Failed to execute \'end\' on \'TimeRanges\': The index provided (' + index + ') is out of range.', 'IndexSizeError');
                }
                return this._ranges[Math.floor(i)][1];
            };

            // ---------------------------------------------------------------
            // SourceBufferList
            // ---------------------------------------------------------------
            function SourceBufferList() {
                this._items = [];
                this.onaddsourcebuffer = null;
                this.onremovesourcebuffer = null;
            }
            SourceBufferList.prototype = Object.create(EventTarget.prototype);
            SourceBufferList.prototype.constructor = SourceBufferList;
            defineToStringTag(SourceBufferList.prototype, 'SourceBufferList');
            Object.defineProperty(SourceBufferList.prototype, 'length', {
                get: function() { return this._items.length; },
                enumerable: true,
                configurable: true
            });
            SourceBufferList.prototype._syncIndices = function(prevLen) {
                var len = this._items.length;
                for (var i = 0; i < len; i++) {
                    this[i] = this._items[i];
                }
                for (var j = len; j < prevLen; j++) {
                    delete this[j];
                }
            };
            SourceBufferList.prototype._add = function(sb) {
                var prev = this._items.length;
                this._items.push(sb);
                // Both lists follow SourceBuffer creation order, including late activation.
                this._items.sort(function(a, b) { return a._id - b._id; });
                this._syncIndices(prev);
                queueEvent(this, 'addsourcebuffer');
            };
            SourceBufferList.prototype._remove = function(sb) {
                var idx = this._items.indexOf(sb);
                if (idx < 0) return false;
                var prev = this._items.length;
                this._items.splice(idx, 1);
                this._syncIndices(prev);
                queueEvent(this, 'removesourcebuffer');
                return true;
            };
            SourceBufferList.prototype._clear = function() {
                var prev = this._items.length;
                this._items.length = 0;
                this._syncIndices(prev);
                if (prev) queueEvent(this, 'removesourcebuffer');
            };
            SourceBufferList.prototype[Symbol.iterator] = function() {
                var items = this._items.slice();
                var idx = 0;
                return {
                    next: function() {
                        if (idx < items.length) return { value: items[idx++], done: false };
                        return { value: undefined, done: true };
                    }
                };
            };

            // ---------------------------------------------------------------
            // TrackEvent, AudioTrack, VideoTrack, AudioTrackList, VideoTrackList
            // ---------------------------------------------------------------
            function TrackEvent(type, init) {
                var ev = new Event(type, init);
                ev.track = (init && init.track !== undefined) ? init.track : null;
                Object.setPrototypeOf(ev, TrackEvent.prototype);
                return ev;
            }
            TrackEvent.prototype = Object.create(Event.prototype);
            TrackEvent.prototype.constructor = TrackEvent;
            defineToStringTag(TrackEvent.prototype, 'TrackEvent');

            function queueTrackEvent(target, name, track) {
                queueTask(function() {
                    var ev = new TrackEvent(name, { track: track });
                    target.dispatchEvent(ev);
                }, 0);
            }

            function AudioTrack(id, kind, label, language, sourceBuffer) {
                this.id = String(id);
                this.kind = kind || 'main';
                this.label = label || '';
                this.language = language || '';
                this.sourceBuffer = sourceBuffer || null;
                this._enabled = false;
                this._mediaTrackList = null;
            }
            defineToStringTag(AudioTrack.prototype, 'AudioTrack');
            Object.defineProperty(AudioTrack.prototype, 'enabled', {
                get: function() { return this._enabled; },
                set: function(v) {
                    var next = !!v;
                    if (next === this._enabled) return;
                    this._enabled = next;
                    if (this._mediaTrackList) {
                        queueEvent(this._mediaTrackList, 'change');
                    }
                    if (this.sourceBuffer && this.sourceBuffer.audioTracks) {
                        queueEvent(this.sourceBuffer.audioTracks, 'change');
                    }
                    if (this.sourceBuffer && this.sourceBuffer._mediaSource) {
                        this.sourceBuffer._mediaSource._syncActiveSourceBuffers();
                    }
                },
                enumerable: true,
                configurable: true
            });

            function VideoTrack(id, kind, label, language, sourceBuffer) {
                this.id = String(id);
                this.kind = kind || 'main';
                this.label = label || '';
                this.language = language || '';
                this.sourceBuffer = sourceBuffer || null;
                this._selected = false;
                this._mediaTrackList = null;
            }
            defineToStringTag(VideoTrack.prototype, 'VideoTrack');
            Object.defineProperty(VideoTrack.prototype, 'selected', {
                get: function() { return this._selected; },
                set: function(v) {
                    var next = !!v;
                    if (next === this._selected) return;
                    if (next && this._mediaTrackList) {
                        var list = this._mediaTrackList._items;
                        for (var i = 0; i < list.length; i++) {
                            if (list[i] !== this && list[i]._selected) {
                                list[i]._selected = false;
                            }
                        }
                    }
                    this._selected = next;
                    if (this._mediaTrackList) {
                        queueEvent(this._mediaTrackList, 'change');
                    }
                    if (this.sourceBuffer && this.sourceBuffer.videoTracks) {
                        queueEvent(this.sourceBuffer.videoTracks, 'change');
                    }
                    if (this.sourceBuffer && this.sourceBuffer._mediaSource) {
                        this.sourceBuffer._mediaSource._syncActiveSourceBuffers();
                    }
                },
                enumerable: true,
                configurable: true
            });

            function installTrackListProto(Ctor, tag, isVideo) {
                Ctor.prototype = Object.create(EventTarget.prototype);
                Ctor.prototype.constructor = Ctor;
                defineToStringTag(Ctor.prototype, tag);
                Object.defineProperty(Ctor.prototype, 'length', {
                    get: function() { return this._items.length; },
                    enumerable: true,
                    configurable: true
                });
                if (isVideo) {
                    Object.defineProperty(Ctor.prototype, 'selectedIndex', {
                        get: function() {
                            for (var i = 0; i < this._items.length; i++) {
                                if (this._items[i]._selected) return i;
                            }
                            return -1;
                        },
                        enumerable: true,
                        configurable: true
                    });
                }
                Ctor.prototype._syncIndices = function(prevLen) {
                    var len = this._items.length;
                    for (var i = 0; i < len; i++) this[i] = this._items[i];
                    for (var j = len; j < prevLen; j++) delete this[j];
                };
                Ctor.prototype.getTrackById = function(id) {
                    var key = String(id);
                    for (var i = 0; i < this._items.length; i++) {
                        if (this._items[i].id === key) return this._items[i];
                    }
                    return null;
                };
                Ctor.prototype._addTrack = function(track) {
                    var prev = this._items.length;
                    this._items.push(track);
                    this._syncIndices(prev);
                    queueTrackEvent(this, 'addtrack', track);
                };
                Ctor.prototype._removeTrack = function(track) {
                    var idx = this._items.indexOf(track);
                    if (idx < 0) return false;
                    var prev = this._items.length;
                    this._items.splice(idx, 1);
                    this._syncIndices(prev);
                    queueTrackEvent(this, 'removetrack', track);
                    return true;
                };
                Ctor.prototype[Symbol.iterator] = function() {
                    var items = this._items.slice();
                    var idx = 0;
                    return {
                        next: function() {
                            if (idx < items.length) return { value: items[idx++], done: false };
                            return { value: undefined, done: true };
                        }
                    };
                };
            }

            function AudioTrackList() {
                this._items = [];
                this.onchange = null;
                this.onaddtrack = null;
                this.onremovetrack = null;
            }
            installTrackListProto(AudioTrackList, 'AudioTrackList', false);

            function VideoTrackList() {
                this._items = [];
                this.onchange = null;
                this.onaddtrack = null;
                this.onremovetrack = null;
            }
            installTrackListProto(VideoTrackList, 'VideoTrackList', true);

            // ---------------------------------------------------------------
            // SourceBuffer (backed 1:1 by Rust SourceBufferProcessor)
            // ---------------------------------------------------------------
            var nextSourceBufferId = 1;
            var nextUniqueTrackId = 1;
            function SourceBuffer(mediaSource, mimeType) {
                this._id = nextSourceBufferId++;
                this._mediaSource = mediaSource;
                this._mimeType = mimeType;
                this._mode = 'segments';
                this._updating = false;
                this._timestampOffset = 0;
                this._appendWindowStart = 0;
                this._appendWindowEnd = Infinity;
                this._hasInit = false;
                this._pendingOp = null;
                this._cachedBuffered = null;
                this.audioTracks = new AudioTrackList();
                this.videoTracks = new VideoTrackList();
                this.textTracks = [];
                this.onupdatestart = null;
                this.onupdate = null;
                this.onupdateend = null;
                this.onerror = null;
                this.onabort = null;
            }
            SourceBuffer.prototype = Object.create(EventTarget.prototype);
            SourceBuffer.prototype.constructor = SourceBuffer;
            defineToStringTag(SourceBuffer.prototype, 'SourceBuffer');

            function requireAttachedNotUpdating(sb, method) {
                if (!sb._mediaSource) {
                    throw new DOMException('Failed to execute \'' + method + '\' on \'SourceBuffer\': This SourceBuffer has been removed from the parent media source.', 'InvalidStateError');
                }
                if (sb._updating) {
                    throw new DOMException('Failed to execute \'' + method + '\' on \'SourceBuffer\': This SourceBuffer is still processing an append or remove.', 'InvalidStateError');
                }
            }

            SourceBuffer.prototype._getRanges = function() {
                if (!this._mediaSource || !this._mediaSource._mediaElement) return [];
                return globalThis.__aurora_mse_sb_buffered__(this._mediaSource._mediaElement, this._id) || [];
            };

            Object.defineProperty(SourceBuffer.prototype, 'mode', {
                get: function() { return this._mode; },
                set: function(v) {
                    var s = String(v);
                    if (s !== 'segments' && s !== 'sequence') {
                        return;
                    }
                    requireAttachedNotUpdating(this, 'mode');
                    if (this._mediaSource._readyState === 'ended') {
                        this._mediaSource._reopen();
                    }
                    if (this._mediaSource._mediaElement) {
                        var ok = globalThis.__aurora_mse_sb_set_prop__(this._mediaSource._mediaElement, this._id, 'mode', s);
                        if (!ok) {
                            throw new DOMException('Failed to set \'mode\' on \'SourceBuffer\': Cannot change mode while parsing a media segment.', 'InvalidStateError');
                        }
                    }
                    this._mode = s;
                },
                enumerable: true,
                configurable: true
            });
            Object.defineProperty(SourceBuffer.prototype, 'updating', {
                get: function() { return this._updating; },
                enumerable: true,
                configurable: true
            });
            Object.defineProperty(SourceBuffer.prototype, 'buffered', {
                get: function() {
                    if (!this._mediaSource) {
                        throw new DOMException('This SourceBuffer has been removed from the parent media source.', 'InvalidStateError');
                    }
                    var next = normalizeRanges(this._getRanges());
                    if (this._cachedBuffered) {
                        var prev = this._cachedBuffered._ranges;
                        if (prev.length === next.length) {
                            var same = true;
                            for (var i = 0; i < prev.length; i++) {
                                if (prev[i][0] !== next[i][0] || prev[i][1] !== next[i][1]) {
                                    same = false;
                                    break;
                                }
                            }
                            if (same) return this._cachedBuffered;
                        }
                    }
                    this._cachedBuffered = new TimeRanges(next);
                    return this._cachedBuffered;
                },
                enumerable: true,
                configurable: true
            });
            Object.defineProperty(SourceBuffer.prototype, 'timestampOffset', {
                get: function() { return this._timestampOffset; },
                set: function(v) {
                    var n = Number(v);
                    if (!isFinite(n)) throw new TypeError('timestampOffset must be finite');
                    requireAttachedNotUpdating(this, 'timestampOffset');
                    if (this._mediaSource._readyState === 'ended') {
                        this._mediaSource._reopen();
                    }
                    if (this._mediaSource._mediaElement) {
                        var ok = globalThis.__aurora_mse_sb_set_prop__(this._mediaSource._mediaElement, this._id, 'timestampOffset', n);
                        if (!ok) {
                            throw new DOMException('Failed to set \'timestampOffset\' on \'SourceBuffer\': Cannot change timestampOffset while parsing a media segment.', 'InvalidStateError');
                        }
                    }
                    this._timestampOffset = n;
                },
                enumerable: true,
                configurable: true
            });
            Object.defineProperty(SourceBuffer.prototype, 'appendWindowStart', {
                get: function() { return this._appendWindowStart; },
                set: function(v) {
                    var n = Number(v);
                    if (!isFinite(n) || n < 0 || n >= this._appendWindowEnd) {
                        throw new TypeError('Invalid appendWindowStart');
                    }
                    requireAttachedNotUpdating(this, 'appendWindowStart');
                    if (this._mediaSource._mediaElement) {
                        globalThis.__aurora_mse_sb_set_prop__(this._mediaSource._mediaElement, this._id, 'appendWindowStart', n);
                    }
                    this._appendWindowStart = n;
                },
                enumerable: true,
                configurable: true
            });
            Object.defineProperty(SourceBuffer.prototype, 'appendWindowEnd', {
                get: function() { return this._appendWindowEnd; },
                set: function(v) {
                    var n = Number(v);
                    if (isNaN(n) || n <= this._appendWindowStart) {
                        throw new TypeError('Invalid appendWindowEnd');
                    }
                    requireAttachedNotUpdating(this, 'appendWindowEnd');
                    if (this._mediaSource._mediaElement) {
                        globalThis.__aurora_mse_sb_set_prop__(this._mediaSource._mediaElement, this._id, 'appendWindowEnd', n);
                    }
                    this._appendWindowEnd = n;
                },
                enumerable: true,
                configurable: true
            });

            SourceBuffer.prototype.appendBuffer = function(data) {
                requireAttachedNotUpdating(this, 'appendBuffer');
                if (typeof SharedArrayBuffer === 'function'
                    && (data instanceof SharedArrayBuffer
                        || (ArrayBuffer.isView(data) && data.buffer instanceof SharedArrayBuffer))) {
                    throw new TypeError('Failed to execute \'appendBuffer\' on \'SourceBuffer\': SharedArrayBuffer is not allowed.');
                }
                var bytes;
                if (data instanceof ArrayBuffer) {
                    bytes = data.byteLength === 0 ? new Uint8Array(0) : new Uint8Array(data.slice(0));
                } else if (ArrayBuffer.isView(data)) {
                    bytes = data.byteLength === 0
                        ? new Uint8Array(0)
                        : new Uint8Array(data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength));
                } else {
                    throw new TypeError('Failed to execute \'appendBuffer\' on \'SourceBuffer\': parameter 1 is not of type \'(ArrayBuffer or ArrayBufferView)\'.');
                }
                var ms = this._mediaSource;
                if (ms._readyState === 'ended') {
                    ms._reopen();
                }
                // W3C MSE §3.5.4 Prepare Append + §3.5.12 Coded Frame Eviction
                if (ms._mediaElement) {
                    var hasSpace = globalThis.__aurora_mse_sb_prepare_append__(ms._mediaElement, this._id, bytes.byteLength);
                    if (!hasSpace) {
                        throw new DOMException('Failed to execute \'appendBuffer\' on \'SourceBuffer\': The SourceBuffer is full, and cannot free space to append additional buffers.', 'QuotaExceededError');
                    }
                }
                this._updating = true;
                var op = { aborted: false };
                this._pendingOp = op;
                var self = this;

                queueEvent(this, 'updatestart');
                queueTask(function() {
                    if (op.aborted || !self._mediaSource) return;

                    var res = ms._mediaElement
                        ? globalThis.__aurora_mse_sb_append__(ms._mediaElement, self._id, bytes)
                        : null;

                    if (res && res.appendError) {
                        // W3C MSE §3.5.3 Append Error Algorithm
                        self._updating = false;
                        self._pendingOp = null;
                        queueEvent(self, 'error');
                        queueEvent(self, 'updateend');
                        if (ms._readyState === 'open') {
                            ms.endOfStream('decode');
                        }
                        return;
                    }

                    if (res) {
                        if (res.timestampOffsetUpdated && typeof res.timestampOffset === 'number' && isFinite(res.timestampOffset)) {
                            self._timestampOffset = res.timestampOffset;
                        }
                        if (res.initReceived) {
                            var el = ms._mediaElement;
                            if (!self._hasInit) {
                                self._hasInit = true;
                                var newTracks = res.newTracks || [];
                                var audioCount = 0;
                                var videoCount = 0;
                                for (var t = 0; t < newTracks.length; t++) {
                                    if (newTracks[t].type === 'audio') audioCount++;
                                    else if (newTracks[t].type === 'video') videoCount++;
                                }
                                for (var ti = 0; ti < newTracks.length; ti++) {
                                    var info = newTracks[ti];
                                    var tid = String(info.id);
                                    if (el && el.audioTracks && el.audioTracks.getTrackById(tid)) {
                                        tid = String(nextUniqueTrackId++) + '-' + tid;
                                    } else if (el && el.videoTracks && el.videoTracks.getTrackById(tid)) {
                                        tid = String(nextUniqueTrackId++) + '-' + tid;
                                    }
                                    if (info.type === 'audio') {
                                        var kindA = audioCount === 1 ? 'main' : '';
                                        var at = new AudioTrack(tid, kindA, '', info.language || '', self);
                                        if (el && el.audioTracks) {
                                            at._mediaTrackList = el.audioTracks;
                                            if (el.audioTracks.length === 0) at._enabled = true;
                                            self.audioTracks._addTrack(at);
                                            el.audioTracks._addTrack(at);
                                        } else {
                                            at._enabled = self.audioTracks.length === 0;
                                            self.audioTracks._addTrack(at);
                                        }
                                    } else if (info.type === 'video') {
                                        var kindV = videoCount === 1 ? 'main' : '';
                                        var vt = new VideoTrack(tid, kindV, '', info.language || '', self);
                                        if (el && info.width > 0 && info.height > 0 && el.videoWidth === 0) {
                                            el.videoWidth = info.width;
                                            el.videoHeight = info.height;
                                        }
                                        if (el && el.videoTracks) {
                                            vt._mediaTrackList = el.videoTracks;
                                            if (el.videoTracks.length === 0) vt._selected = true;
                                            self.videoTracks._addTrack(vt);
                                            el.videoTracks._addTrack(vt);
                                        } else {
                                            vt._selected = self.videoTracks.length === 0;
                                            self.videoTracks._addTrack(vt);
                                        }
                                    }
                                }
                                ms._syncActiveSourceBuffers();
                            }
                            if (isNaN(ms._duration)) {
                                ms._duration = (typeof res.initDuration === 'number' && res.initDuration > 0)
                                    ? res.initDuration
                                    : Infinity;
                            }
                        }
                        if (typeof res.highestEnd === 'number' && isFinite(ms._duration) && res.highestEnd > ms._duration) {
                            ms._duration = res.highestEnd;
                        }
                    }

                    self._updating = false;
                    self._pendingOp = null;
                    ms._notifyElementUpdate(self._hasInit);
                    queueEvent(self, 'update');
                    queueEvent(self, 'updateend');
                });
            };

            SourceBuffer.prototype.remove = function(start, end) {
                var s = +start;
                var e = +end;
                if (!isFinite(s)) throw new TypeError('remove start must be finite');
                requireAttachedNotUpdating(this, 'remove');
                var duration = this._mediaSource.duration;
                if (isNaN(duration) || s < 0 || s > duration || isNaN(e) || e <= s) {
                    throw new TypeError('Failed to execute \'remove\' on \'SourceBuffer\': Invalid remove range.');
                }
                var ms = this._mediaSource;
                if (ms._readyState === 'ended') {
                    ms._reopen();
                }
                this._updating = true;
                var op = { removing: true, aborted: false };
                this._pendingOp = op;
                var self = this;

                queueEvent(this, 'updatestart');
                queueTask(function() {
                    if (op.aborted || !self._mediaSource) return;

                    if (ms._mediaElement) {
                        globalThis.__aurora_mse_sb_remove_range__(ms._mediaElement, self._id, s, e);
                    }

                    self._updating = false;
                    self._pendingOp = null;
                    ms._notifyElementUpdate(self._hasInit);
                    queueEvent(self, 'update');
                    queueEvent(self, 'updateend');
                });
            };

            SourceBuffer.prototype.abort = function() {
                if (!this._mediaSource || this._mediaSource._readyState !== 'open') {
                    throw new DOMException('Failed to execute \'abort\' on \'SourceBuffer\': The parent media source is not open.', 'InvalidStateError');
                }
                if (this._pendingOp && this._pendingOp.removing) {
                    throw new DOMException('Range removal is in progress.', 'InvalidStateError');
                }
                if (this._updating) {
                    if (this._pendingOp) this._pendingOp.aborted = true;
                    this._pendingOp = null;
                    this._updating = false;
                    queueEvent(this, 'abort');
                    queueEvent(this, 'updateend');
                }
                if (this._mediaSource._mediaElement) {
                    globalThis.__aurora_mse_sb_abort__(this._mediaSource._mediaElement, this._id);
                    globalThis.__aurora_mse_sb_set_prop__(this._mediaSource._mediaElement, this._id, 'appendWindowStart', 0);
                    globalThis.__aurora_mse_sb_set_prop__(this._mediaSource._mediaElement, this._id, 'appendWindowEnd', Infinity);
                }
                this._appendWindowStart = 0;
                this._appendWindowEnd = Infinity;
            };

            SourceBuffer.prototype.changeType = function(type) {
                var mime = arguments.length ? String(type) : '';
                if (!mime) {
                    throw new TypeError('Failed to execute \'changeType\' on \'SourceBuffer\': The type provided is empty.');
                }
                requireAttachedNotUpdating(this, 'changeType');
                if (!MediaSource.isTypeSupported(mime)) {
                    throw new DOMException('Failed to execute \'changeType\' on \'SourceBuffer\': The type provided (\'' + mime + '\') is unsupported.', 'NotSupportedError');
                }
                if (this._mediaSource._readyState === 'ended') {
                    this._mediaSource._reopen();
                }
                if (this._mediaSource._mediaElement) {
                    var ok = globalThis.__aurora_mse_sb_change_type__(this._mediaSource._mediaElement, this._id, mime);
                    if (!ok) {
                        throw new DOMException('Failed to execute \'changeType\' on \'SourceBuffer\': The type provided (\'' + mime + '\') is unsupported.', 'NotSupportedError');
                    }
                }
                this._mimeType = mime;
            };

            // ---------------------------------------------------------------
            // MediaSource
            // ---------------------------------------------------------------
            function MediaSource() {
                this._readyState = 'closed';
                this._duration = NaN;
                this._mediaElement = null;
                this._liveSeekableRange = null;
                this.sourceBuffers = new SourceBufferList();
                this.activeSourceBuffers = new SourceBufferList();
                this.onsourceopen = null;
                this.onsourceended = null;
                this.onsourceclose = null;
            }
            MediaSource.prototype = Object.create(EventTarget.prototype);
            MediaSource.prototype.constructor = MediaSource;
            defineToStringTag(MediaSource.prototype, 'MediaSource');

            MediaSource.isTypeSupported = function(type) {
                if (!arguments.length) throw new TypeError('isTypeSupported requires a type');
                return !!globalThis.__aurora_mse_is_type_supported__(String(type));
            };
            MediaSource.canConstructInDedicatedWorker = false;

            Object.defineProperty(MediaSource.prototype, 'readyState', {
                get: function() { return this._readyState; },
                enumerable: true,
                configurable: true
            });
            Object.defineProperty(MediaSource.prototype, 'duration', {
                get: function() {
                    return this._readyState === 'closed' ? NaN : this._duration;
                },
                set: function(v) {
                    var n = Number(v);
                    if (isNaN(n) || n < 0) {
                        throw new TypeError('Failed to set \'duration\' on \'MediaSource\': The duration provided is invalid.');
                    }
                    if (this._readyState !== 'open') {
                        throw new DOMException('Failed to set \'duration\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
                    }
                    var items = this.sourceBuffers._items;
                    for (var i = 0; i < items.length; i++) {
                        if (items[i]._updating) {
                            throw new DOMException('Failed to set \'duration\' on \'MediaSource\': Updating is true on one or more SourceBuffers.', 'InvalidStateError');
                        }
                    }
                    // W3C MSE §2.4.6 Duration Change Algorithm
                    if (this._mediaElement) {
                        var bounds = globalThis.__aurora_mse_highest_buffered__(this._mediaElement);
                        if (bounds && bounds.length >= 2) {
                            var highestStart = bounds[0];
                            var highestEnd = bounds[1];
                            if (n < highestStart - 1e-6) {
                                throw new DOMException('Failed to set \'duration\' on \'MediaSource\': Setting duration below highest presentation timestamp of any buffered coded frames is disallowed.', 'InvalidStateError');
                            }
                            if (n < highestEnd) {
                                n = highestEnd;
                            }
                        }
                    }
                    this._duration = n;
                    this._notifyElementUpdate(false);
                    if (this._mediaElement && isFinite(n) && this._mediaElement.currentTime > n) {
                        this._mediaElement.currentTime = n;
                    }
                },
                enumerable: true,
                configurable: true
            });

            MediaSource.prototype._reopen = function() {
                if (this._readyState !== 'ended') return;
                this._readyState = 'open';
                if (this._mediaElement) {
                    globalThis.__aurora_media_control__(this._mediaElement, 'ended', false);
                }
                queueEvent(this, 'sourceopen');
            };

            MediaSource.prototype.addSourceBuffer = function(type) {
                var mime = arguments.length ? String(type) : '';
                if (!mime) {
                    throw new TypeError('Failed to execute \'addSourceBuffer\' on \'MediaSource\': The type provided is empty.');
                }
                if (!MediaSource.isTypeSupported(mime)) {
                    throw new DOMException('Failed to execute \'addSourceBuffer\' on \'MediaSource\': The type provided (\'' + mime + '\') is unsupported.', 'NotSupportedError');
                }
                if (this._readyState !== 'open') {
                    throw new DOMException('Failed to execute \'addSourceBuffer\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
                }
                var sb = new SourceBuffer(this, mime);
                if (this._mediaElement) {
                    var ok = globalThis.__aurora_mse_sb_add__(this._mediaElement, sb._id, mime);
                    if (!ok) {
                        throw new DOMException('Failed to execute \'addSourceBuffer\' on \'MediaSource\': The type provided (\'' + mime + '\') is unsupported.', 'NotSupportedError');
                    }
                }
                this.sourceBuffers._add(sb);
                return sb;
            };

            SourceBuffer.prototype._removeAllTracks = function(el) {
                var removedEnabledAudio = false;
                var removedSelectedVideo = false;
                var aItems = this.audioTracks._items.slice();
                for (var i = 0; i < aItems.length; i++) {
                    var at = aItems[i];
                    if (at._enabled) removedEnabledAudio = true;
                    at._enabled = false;
                    at.sourceBuffer = null;
                    at._mediaTrackList = null;
                    this.audioTracks._removeTrack(at);
                    if (el && el.audioTracks) el.audioTracks._removeTrack(at);
                }
                var vItems = this.videoTracks._items.slice();
                for (var j = 0; j < vItems.length; j++) {
                    var vt = vItems[j];
                    if (vt._selected) removedSelectedVideo = true;
                    vt._selected = false;
                    vt.sourceBuffer = null;
                    vt._mediaTrackList = null;
                    this.videoTracks._removeTrack(vt);
                    if (el && el.videoTracks) el.videoTracks._removeTrack(vt);
                }
                if (removedEnabledAudio && el && el.audioTracks) {
                    queueEvent(el.audioTracks, 'change');
                }
                if (removedSelectedVideo && el && el.videoTracks) {
                    queueEvent(el.videoTracks, 'change');
                }
            };

            SourceBuffer.prototype._hasActiveTrack = function() {
                for (var i = 0; i < this.audioTracks._items.length; i++) {
                    if (this.audioTracks._items[i]._enabled) return true;
                }
                for (var j = 0; j < this.videoTracks._items.length; j++) {
                    if (this.videoTracks._items[j]._selected) return true;
                }
                return false;
            };

            MediaSource.prototype._syncActiveSourceBuffers = function() {
                var all = this.sourceBuffers._items;
                for (var i = 0; i < all.length; i++) {
                    var sb = all[i];
                    var shouldBeActive = sb._hasInit && sb._hasActiveTrack();
                    var isActive = this.activeSourceBuffers._items.indexOf(sb) >= 0;
                    if (shouldBeActive && !isActive) {
                        this.activeSourceBuffers._add(sb);
                    } else if (!shouldBeActive && isActive) {
                        this.activeSourceBuffers._remove(sb);
                    }
                }
            };

            MediaSource.prototype.removeSourceBuffer = function(sb) {
                if (!(sb instanceof SourceBuffer)) {
                    throw new TypeError('Failed to execute \'removeSourceBuffer\' on \'MediaSource\': parameter 1 is not of type \'SourceBuffer\'.');
                }
                if (this.sourceBuffers._items.indexOf(sb) < 0) {
                    throw new DOMException('Failed to execute \'removeSourceBuffer\' on \'MediaSource\': The SourceBuffer provided is not contained in this MediaSource.', 'NotFoundError');
                }
                if (sb._updating) {
                    if (sb._pendingOp) sb._pendingOp.aborted = true;
                    sb._pendingOp = null;
                    sb._updating = false;
                    queueEvent(sb, 'abort');
                    queueEvent(sb, 'updateend');
                }
                sb._removeAllTracks(this._mediaElement);
                if (this._mediaElement) {
                    globalThis.__aurora_mse_sb_remove__(this._mediaElement, sb._id);
                }
                sb._mediaSource = null;
                this.activeSourceBuffers._remove(sb);
                this.sourceBuffers._remove(sb);
            };

            MediaSource.prototype.endOfStream = function(error) {
                if (error !== undefined && error !== 'network' && error !== 'decode') {
                    throw new TypeError('Failed to execute \'endOfStream\' on \'MediaSource\': Invalid error value.');
                }
                if (this._readyState !== 'open') {
                    throw new DOMException('Failed to execute \'endOfStream\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
                }
                var items = this.sourceBuffers._items;
                for (var i = 0; i < items.length; i++) {
                    if (items[i]._updating) {
                        throw new DOMException('Failed to execute \'endOfStream\' on \'MediaSource\': Updating is true on one or more SourceBuffers.', 'InvalidStateError');
                    }
                }
                this._readyState = 'ended';
                if (this._mediaElement) {
                    globalThis.__aurora_media_control__(this._mediaElement, 'ended', true);
                }
                queueEvent(this, 'sourceended');
                if (!error) {
                    this._duration = highestBufferedEnd(items);
                    this._notifyElementUpdate(false);
                } else {
                    // W3C MSE §2.4.7 End of Stream Algorithm (network / decode error)
                    var el = this._mediaElement;
                    if (el && typeof el.__aurora_mse_error__ === 'function') {
                        el.__aurora_mse_error__(error);
                    }
                }
            };

            MediaSource.prototype.setLiveSeekableRange = function(start, end) {
                if (this._readyState !== 'open') {
                    throw new DOMException('Failed to execute \'setLiveSeekableRange\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
                }
                var s = Number(start);
                var e = Number(end);
                if (!isFinite(s) || !isFinite(e) || s < 0 || s > e) {
                    throw new TypeError('Invalid live seekable range');
                }
                this._liveSeekableRange = [s, e];
            };

            MediaSource.prototype.clearLiveSeekableRange = function() {
                if (this._readyState !== 'open') {
                    throw new DOMException('Failed to execute \'clearLiveSeekableRange\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
                }
                this._liveSeekableRange = null;
            };

            function highestBufferedEnd(buffers) {
                var end = 0;
                for (var i = 0; i < buffers.length; i++) {
                    var ranges = buffers[i]._getRanges();
                    if (ranges.length) end = Math.max(end, ranges[ranges.length - 1][1]);
                }
                return end;
            }

            MediaSource.prototype._computeBuffered = function() {
                var active = this.activeSourceBuffers._items;
                var end = highestBufferedEnd(active);
                if (!end) return new TimeRanges([]);
                var acc = [[0, end]];
                for (var i = 0; i < active.length && acc.length; i++) {
                    var ranges = active[i]._getRanges();
                    if (this._readyState === 'ended' && ranges.length) {
                        ranges = ranges.slice();
                        var last = ranges.length - 1;
                        ranges[last] = [ranges[last][0], end];
                    }
                    acc = intersectRanges(acc, ranges);
                }
                return new TimeRanges(acc);
            };

            MediaSource.prototype._notifyElementUpdate = function(initReceived) {
                var el = this._mediaElement;
                if (el && typeof globalThis.__aurora_media_control__ === 'function') {
                    if (this._duration >= 0) {
                        globalThis.__aurora_media_control__(el, 'duration', this._duration);
                    }
                    globalThis.__aurora_media_control__(el, 'ended', this._readyState === 'ended');
                }
                if (!el || typeof el.__aurora_mse_update__ !== 'function') return;
                var items = this.activeSourceBuffers._items;
                var anyInit = !!initReceived;
                var anyBuffered = false;
                for (var i = 0; i < items.length; i++) {
                    if (items[i]._hasInit) anyInit = true;
                    if (items[i]._getRanges().length > 0) anyBuffered = true;
                }
                el.__aurora_mse_update__({
                    duration: this._duration,
                    hasInit: anyInit,
                    hasBuffered: anyBuffered,
                    ended: this._readyState === 'ended'
                });
            };

            MediaSource.prototype._attachToElement = function(el) {
                if (this._readyState !== 'closed' || this._mediaElement) return false;
                this._mediaElement = el;
                this._readyState = 'open';
                var ev = new Event('sourceopen');
                this.dispatchEvent(ev);
                return true;
            };

            MediaSource.prototype._detach = function() {
                var prevEl = this._mediaElement;
                var items = this.sourceBuffers._items.slice();
                for (var i = 0; i < items.length; i++) {
                    if (items[i]._pendingOp) items[i]._pendingOp.aborted = true;
                    items[i]._pendingOp = null;
                    items[i]._updating = false;
                    items[i]._removeAllTracks(prevEl);
                    items[i]._mediaSource = null;
                }
                this.activeSourceBuffers._clear();
                this.sourceBuffers._clear();
                this._mediaElement = null;
                this._duration = NaN;
                this._liveSeekableRange = null;
                if (prevEl && typeof globalThis.__aurora_media_control__ === 'function') {
                    globalThis.__aurora_media_control__(prevEl, 'detach', 0);
                }
                if (this._readyState !== 'closed') {
                    this._readyState = 'closed';
                    queueEvent(this, 'sourceclose');
                }
            };

            globalThis.TimeRanges = TimeRanges;
            globalThis.TrackEvent = TrackEvent;
            globalThis.AudioTrack = AudioTrack;
            globalThis.VideoTrack = VideoTrack;
            globalThis.AudioTrackList = AudioTrackList;
            globalThis.VideoTrackList = VideoTrackList;
            globalThis.SourceBufferList = SourceBufferList;
            globalThis.SourceBuffer = SourceBuffer;
            globalThis.MediaSource = MediaSource;

            // ---------------------------------------------------------------
            // Object URL registry (Blob + MediaSource)
            // ---------------------------------------------------------------
            var objectUrls = new Map();
            var nextObjectUrlId = 1;

            function createObjectURL(obj) {
                var isMediaSource = obj instanceof MediaSource;
                var isBlob = typeof Blob === 'function' && obj instanceof Blob;
                if (!isMediaSource && !isBlob) {
                    throw new TypeError('Failed to execute \'createObjectURL\' on \'URL\': Overload resolution failed.');
                }
                var url = 'blob:aurora/' + (nextObjectUrlId++);
                objectUrls.set(url, obj);
                return url;
            }

            function revokeObjectURL(url) {
                objectUrls.delete(String(url));
            }

            if (typeof globalThis.URL === 'function') {
                globalThis.URL.createObjectURL = createObjectURL;
                globalThis.URL.revokeObjectURL = revokeObjectURL;
            }
            globalThis.__aurora_resolve_object_url__ = function(url) {
                var key = String(url || '');
                return objectUrls.has(key) ? objectUrls.get(key) : null;
            };
        })();
    "#;

    if let Some(code) = v8::String::new(scope, source)
        && let Some(script) = v8::Script::compile(scope, code, None)
        && script.run(scope).is_none()
    {
        let msg = scope
            .exception()
            .and_then(|e| e.to_string(scope))
            .map(|s| s.to_rust_string_lossy(scope))
            .unwrap_or_else(|| "unknown error".into());
        log::warn!(target: "aurora::js", "[JS] media_source bootstrap failed: {msg}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_support_accepts_youtube_containers_and_rejects_unsupported() {
        assert!(is_mime_supported(r#"video/mp4; codecs="avc1.4d401f""#));
        assert!(is_mime_supported(r#"video/mp4; codecs="avc1.4D400C""#));
        assert!(is_mime_supported(r#"video/mp4; codecs="av01.0.04M.08""#));
        assert!(is_mime_supported(r#"video/mp4; codecs="vp09.00.10.08""#));
        assert!(is_mime_supported(r#"video/mp4; codecs="avc1.4d401f, mp4a.40.2""#));
        assert!(is_mime_supported(r#"audio/mp4; codecs="mp4a.40.2""#));
        assert!(is_mime_supported(r#"audio/mp4; codecs="opus""#));
        assert!(is_mime_supported(r#"video/webm; codecs="vp9""#));
        assert!(is_mime_supported(r#"video/webm; codecs="vp8""#));
        assert!(is_mime_supported(r#"audio/webm; codecs="opus""#));
        assert!(is_mime_supported(r#"audio/webm; codecs="vorbis""#));

        // Missing codecs or invalid syntax
        assert!(!is_mime_supported(""));
        assert!(!is_mime_supported("video/mp4"));
        assert!(!is_mime_supported(r#"video/mp4; codecs="""#));
        assert!(!is_mime_supported(r#"video/mp4; codecs="avc1.4d401f"#));
        // Unsupported codecs / containers / container-codec mismatches
        assert!(!is_mime_supported(r#"video/mp4; codecs="hev1.1.6.L93.B0""#));
        assert!(!is_mime_supported(r#"video/mp4; codecs="hvc1.1.6.L93.B0""#));
        assert!(!is_mime_supported(r#"audio/mp4; codecs="ec-3""#));
        assert!(!is_mime_supported(r#"audio/mp4; codecs="ac-3""#));
        assert!(!is_mime_supported(r#"audio/mp4; codecs="avc1.4d401f""#));
        assert!(!is_mime_supported(r#"video/ogg; codecs="theora""#));
    }
}
