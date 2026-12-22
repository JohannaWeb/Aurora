use std::time::{Duration, Instant};

use super::AuroraApp;
use crate::render::SnapshotRebuildReason;

impl AuroraApp {
    pub(in crate::window) fn run_frame_tasks(&mut self) -> bool {
        let nav_committed = self.poll_pending_navigation();
        let now = crate::clock::now();
        let scroll_y = self.tab().scroll_y;
        let input = self.input_mut();
        let mut needs_reflow = input.needs_reflow;
        let mut runtime_dirtied_blitz = false;
        let page_has_keyboard = self.window_focused && self.url_edit.is_none();
        // Where page script scrolled to, between frames or during this one.
        let mut scrolled_to = None;

        let mut media_advanced = false;
        let tab = &mut self.tabs[self.active];
        if let Some(runtime) = tab.input.runtime.as_mut() {
            scrolled_to = runtime.take_scroll_request();
            let (_, y) = scrolled_to.unwrap_or((0.0, scroll_y));
            runtime.set_scroll_position(0.0, y);
            runtime.set_system_focus(page_has_keyboard);
            let outcome = tab.scheduler.run_turn(
                now,
                runtime.as_mut(),
                false,
                |rt| rt.perform_style_and_layout(),
                |_| false,
            );
            media_advanced = outcome.media_advanced
                || (runtime.has_active_media() && runtime.advance_media(now));
            if outcome.needs_reflow {
                runtime_dirtied_blitz = true;
                needs_reflow = true;
            }
            scrolled_to = runtime.take_scroll_request().or(scrolled_to);
        }
        let input = self.input_mut();
        if runtime_dirtied_blitz && input.blitz_doc.is_none() {
            input.mark_blitz_snapshot_dirty(SnapshotRebuildReason::MissingMapping);
        }
        if let Some((_, y)) = scrolled_to {
            self.tab_mut().scroll_y = y;
        }

        let blitz_delivered = self
            .input()
            .blitz_doc
            .as_ref()
            .is_some_and(|doc| doc.borrow().has_delivered_resources());
        let needs_redraw = media_advanced || scrolled_to.is_some() || blitz_delivered;
        if needs_reflow || blitz_delivered {
            self.perform_sync_reflow();
        }
        let prev_fs = self.fullscreen;
        self.sync_fullscreen();
        needs_reflow || needs_redraw || nav_committed || self.fullscreen != prev_fs
    }

    /// Forces a synchronous reflow of both supported workflows.
    ///
    /// This is intentionally dual-path: the live renderer paints through Blitz DOM
    /// and Blitz Paint, while the legacy LayoutTree remains the source for tests,
    /// screenshots, JS layout accessors, and current hit testing.
    pub(in crate::window) fn perform_sync_reflow(&mut self) {
        let viewport = *self.input().viewport.borrow();
        self.reflow(viewport.width as u32, viewport.height as u32);
    }

    pub(in crate::window) fn next_runtime_deadline(&self) -> Option<Instant> {
        let input = self.input();
        let blitz_delivered = input
            .blitz_doc
            .as_ref()
            .is_some_and(|doc| doc.borrow().has_delivered_resources());
        if blitz_delivered {
            return Some(crate::clock::now());
        }
        let blitz_pending = input
            .blitz_doc
            .as_ref()
            .is_some_and(|doc| doc.borrow().has_pending_resources());
        let now = crate::clock::now();
        let tab = self.tab();
        let runtime_deadline = input.runtime.as_ref().and_then(|runtime| {
            tab.scheduler
                .next_deadline(now, runtime.as_ref(), Duration::from_millis(16))
        });
        let blitz_deadline = blitz_pending.then(|| now + Duration::from_millis(16));
        let nav_deadline = tab
            .pending_navigation
            .is_some()
            .then(|| now + Duration::from_millis(8));
        [runtime_deadline, blitz_deadline, nav_deadline]
            .into_iter()
            .flatten()
            .min()
    }
}
