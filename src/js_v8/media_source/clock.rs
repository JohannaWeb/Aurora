use std::rc::Rc;
use std::time::Instant;

use crate::js_v8::media_element;
use crate::js_v8::registry::NodeRegistry;

/// True if any `<video>`/`<audio>` element is currently playing or decoding frames.
pub(in crate::js_v8) fn has_active_players(registry: &NodeRegistry) -> bool {
    registry
        .media_players
        .borrow()
        .values()
        .any(|p| p.is_active())
        || registry.media.has_pending()
}

/// When [`advance_players`] has something to do, unless something changes
/// before that.
pub(in crate::js_v8) fn next_advance(registry: &NodeRegistry, now: Instant) -> Option<Instant> {
    if registry.media.has_pending() {
        return Some(now);
    }
    let players = registry.media_players.borrow();
    players.values().filter_map(|it| it.next_advance(now)).min()
}

/// True if any background FFmpeg decoder producer is awaiting its first decoded frame.
pub(in crate::js_v8) fn has_pending_decodes(registry: &NodeRegistry) -> bool {
    registry
        .media_players
        .borrow()
        .values()
        .any(|p| p.has_pending_decode())
}

/// Advance all media players, upload new video frames into Blitz, and tell each
/// `<video>`/`<audio>` element how its player is doing.
///
/// Returns `true` when at least one video frame was uploaded or JS state changed.
pub(in crate::js_v8) fn advance_players(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    now: Instant,
) -> bool {
    media_element::run_pending(scope, registry);
    // No script is running, so this is a stable state.
    media_element::run_stable_steps(scope, registry);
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
    let mut submitted = Vec::new();
    for (node_id, mut update, new_frame) in updates {
        if let Some(frame) = update.frame.take()
            && let Some(ref doc_rc) = render_doc
            && let Some(dom_node) = registry.nodes.borrow().get(&node_id).cloned()
        {
            let metadata = super::frame_callbacks::FrameMetadata::from(&frame);
            if doc_rc.borrow_mut().queue_video_frame(&dom_node, frame) {
                submitted.extend(new_frame.then_some((node_id, metadata)));
                changed = true;
            }
        }

        let state_changed = update.timeupdate_due
            || update.dimensions_changed
            || update.newly_ended
            || update.ready_state.is_some()
            || update.seek_completed
            || !update.load.is_empty();
        media_element::follow_player(scope, registry, node_id, &update);
        changed |= state_changed;
    }
    // These callbacks are script, which can make the reports above outdated.
    for (node_id, frame) in submitted {
        super::frame_callbacks::submitted(scope, registry, node_id, frame);
    }

    changed
}
