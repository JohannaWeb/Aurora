use std::rc::Rc;
use std::time::Instant;

use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;

/// True if any `<video>`/`<audio>` element is currently playing or decoding frames.
pub(in crate::js_v8) fn has_active_players(registry: &NodeRegistry) -> bool {
    registry
        .media_players
        .borrow()
        .values()
        .any(|p| p.is_active())
        || !registry.new_media.borrow().is_empty()
}

/// True if any background FFmpeg decoder producer is awaiting its first decoded frame.
pub(in crate::js_v8) fn has_pending_decodes(registry: &NodeRegistry) -> bool {
    registry
        .media_players
        .borrow()
        .values()
        .any(|p| p.has_pending_decode())
}

/// Advance all MSE media players, upload new video frames into Blitz, and sync
/// playback state (`currentTime`, `readyState`, dimensions, `timeupdate`, `seeked`, `ended`)
/// back to each JS `<video>`/`<audio>` element.
///
/// Returns `true` when at least one video frame was uploaded or JS state changed.
pub(in crate::js_v8) fn advance_players(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    now: Instant,
) -> bool {
    super::direct::install_new(scope, registry);
    if registry.media_players.borrow().is_empty() {
        return false;
    }

    let mut updates = Vec::new();
    let render_doc = registry.render_document();
    {
        let mut players = registry.media_players.borrow_mut();
        for (&node_id, player) in players.iter_mut() {
            let mut update = player.advance(now);
            let new_frame = update.frame.is_some();
            if update.frame.is_none()
                && let Some(ref doc_rc) = render_doc
                && let Some(dom_node) = registry.nodes.borrow().get(&node_id).cloned()
                && !doc_rc.borrow().element_has_raster_frame(&dom_node)
                && let Some(current) = player.current_frame()
            {
                update.frame = Some(current);
            }
            updates.push((node_id, update, new_frame));
        }
    }

    let mut changed = false;
    for (node_id, update, new_frame) in updates {
        let mut submitted = None;
        if let Some(frame) = update.frame
            && let Some(ref doc_rc) = render_doc
            && let Some(dom_node) = registry.nodes.borrow().get(&node_id).cloned()
        {
            let metadata = super::frame_callbacks::FrameMetadata::from(&frame);
            if doc_rc.borrow_mut().queue_video_frame(&dom_node, frame) {
                submitted = new_frame.then_some(metadata);
                changed = true;
            }
        }

        let state_changed = update.timeupdate_due
            || update.dimensions_changed
            || update.newly_ended
            || update.ready_state.is_some()
            || update.seek_completed
            || !update.load.is_empty();
        // Script reads `currentTime` more often than `timeupdate` fires.
        if (state_changed || update.time_moved)
            && let Some(wrapper) = registry.lookup_js_wrapper(scope, node_id)
            && let Some(hook_fn) = crate::js_v8::internals::hook(scope, "__aurora_media_sync__")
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
            if let Some(url) = &update.load.url {
                let key = v8_str(scope, "currentSrc");
                let value = v8_str(scope, url);
                info.set(scope, key.into(), value.into());
            }
            if let Some(duration) = update.load.duration {
                let key = v8_str(scope, "duration");
                let value = v8::Number::new(scope, duration);
                info.set(scope, key.into(), value.into());
            }
            let failed = v8_str(scope, "loadFailed");
            let value = v8::Boolean::new(scope, update.load.failed);
            info.set(scope, failed.into(), value.into());
            if let Some(ready_state) = update.ready_state {
                let rs_k = v8_str(scope, "readyState");
                let rs_v = v8::Integer::new(scope, ready_state as i32);
                info.set(scope, rs_k.into(), rs_v.into());
            }
            let sk_k = v8_str(scope, "seeked");
            let sk_v = v8::Boolean::new(scope, update.seek_completed);
            info.set(scope, sk_k.into(), sk_v.into());

            v8::tc_scope!(let tc, scope);
            let recv = v8::undefined(tc).into();
            let _ = hook_fn.call(tc, recv, &[wrapper.into(), info.into()]);
            changed |= state_changed;
        }
        if let Some(frame) = submitted {
            super::frame_callbacks::submitted(scope, registry, node_id, frame);
        }
    }

    changed
}
