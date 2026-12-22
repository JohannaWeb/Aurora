use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;
use crate::media::source_buffer_processor::AppendMode;

use super::source_buffer_cb::element_node_id;

pub(super) fn sb_remove_range_cb(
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

pub(super) fn sb_abort_cb(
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

pub(super) fn sb_change_type_cb(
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

pub(super) fn sb_set_prop_cb(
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

pub(super) fn mse_highest_buffered_cb(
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

pub(super) fn media_control_cb(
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
        "attach" => player.attach_media_source(args.get(2).boolean_value(scope)),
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

pub(super) fn media_quality_cb(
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

pub(super) fn fullscreen_change_cb(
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
