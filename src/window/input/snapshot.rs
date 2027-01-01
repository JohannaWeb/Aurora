use super::WindowInput;
use crate::blitz_document::BlitzDocument;
use crate::render::SnapshotRebuildReason;
use std::cell::RefCell;
use std::rc::Rc;
#[cfg(debug_assertions)]
use std::time::{Duration, Instant};

#[cfg(debug_assertions)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SnapshotRebuildThresholdMode {
    Warn,
    Panic,
}

#[cfg(debug_assertions)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SnapshotRebuildThreshold {
    pub(super) max_per_second: usize,
    pub(super) mode: SnapshotRebuildThresholdMode,
}

impl WindowInput {
    #[track_caller]
    pub(crate) fn mark_blitz_snapshot_dirty(&mut self, reason: SnapshotRebuildReason) {
        self.blitz_snapshot_dirty = true;
        self.pending_snapshot_rebuild_reason = Some(reason);
        let caller = std::panic::Location::caller();
        self.pending_snapshot_rebuild_source = Some(format!(
            "{}:{}:{}",
            caller.file(),
            caller.line(),
            caller.column()
        ));
    }

    pub(super) fn sync_blitz_snapshot(&mut self, content_w: u32, content_h: u32) {
        if !self.blitz_snapshot_dirty {
            return;
        }

        let reason = self
            .pending_snapshot_rebuild_reason
            .unwrap_or(SnapshotRebuildReason::ExplicitDirty);
        let source = self.pending_snapshot_rebuild_source.clone();
        log::warn!("Rebuilding styles and boxes: reason={reason:?} source={source:?}");
        if !self.rebuild_document(content_w, content_h) {
            log::warn!("The rebuilt page can't be drawn: reason={reason:?} source={source:?}");
            return;
        }
        if let Some(runtime) = self.runtime.as_mut() {
            runtime.set_render_document(self.blitz_doc.clone());
        }
        self.blitz_snapshot_dirty = false;
        self.pending_snapshot_rebuild_reason = None;
        self.pending_snapshot_rebuild_source = None;
        self.snapshot_rebuild_count += 1;
        self.consecutive_snapshot_rebuilds += 1;
        self.last_snapshot_rebuild_reason = Some(reason);
        self.last_snapshot_rebuild_source = source;
        self.debug_check_excessive_snapshot_rebuilds(reason);
    }

    /// Makes the styles and boxes of the page anew, or for the first time.
    fn rebuild_document(&mut self, width: u32, height: u32) -> bool {
        if let Some(document) = &self.blitz_doc {
            return document.borrow_mut().rebuild(width, height);
        }
        let base_url = self.base_url.as_deref();
        let document =
            BlitzDocument::try_from_dom(&self.dom, base_url, &self.identity, width, height);
        self.blitz_doc = document.map(|document| Rc::new(RefCell::new(document)));
        self.blitz_doc.is_some()
    }

    /// Marks the document as needing a reflow. This should be called by the JS bridge
    /// after any DOM or style mutation that affects the visual state.
    #[cfg(test)]
    pub fn mark_dirty(&mut self) {
        self.needs_reflow = true;
        self.mark_blitz_snapshot_dirty(SnapshotRebuildReason::ExplicitDirty);
    }

    #[cfg(debug_assertions)]
    fn debug_check_excessive_snapshot_rebuilds(&mut self, reason: SnapshotRebuildReason) {
        let Some(threshold) = snapshot_rebuild_threshold_from_env() else {
            return;
        };
        let Some(message) = self.debug_record_snapshot_rebuild_event(threshold, reason) else {
            return;
        };
        match threshold.mode {
            SnapshotRebuildThresholdMode::Warn => log::warn!("{message}"),
            SnapshotRebuildThresholdMode::Panic => panic!("{message}"),
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn debug_record_snapshot_rebuild_event(
        &mut self,
        threshold: SnapshotRebuildThreshold,
        reason: SnapshotRebuildReason,
    ) -> Option<String> {
        let now = Instant::now();
        self.snapshot_rebuild_events.push_back(now);
        while self
            .snapshot_rebuild_events
            .front()
            .is_some_and(|event| now.duration_since(*event) > Duration::from_secs(1))
        {
            self.snapshot_rebuild_events.pop_front();
        }
        if self.snapshot_rebuild_events.len() <= threshold.max_per_second {
            return None;
        }

        Some(format!(
            "Excessive rebuilds of styles and boxes: {} in the last second, threshold={}, reason={reason:?}. The renderer keeps breaking off.",
            self.snapshot_rebuild_events.len(),
            threshold.max_per_second,
        ))
    }

    #[cfg(not(debug_assertions))]
    fn debug_check_excessive_snapshot_rebuilds(&mut self, _reason: SnapshotRebuildReason) {}
}

#[cfg(debug_assertions)]
fn snapshot_rebuild_threshold_from_env() -> Option<SnapshotRebuildThreshold> {
    parse_snapshot_rebuild_threshold(
        std::env::var("AURORA_DEBUG_MAX_BLITZ_REBUILDS_PER_SECOND").ok(),
    )
}

#[cfg(debug_assertions)]
pub(super) fn parse_snapshot_rebuild_threshold(
    raw: Option<String>,
) -> Option<SnapshotRebuildThreshold> {
    let Some(raw) = raw else {
        return Some(SnapshotRebuildThreshold {
            max_per_second: 10,
            mode: SnapshotRebuildThresholdMode::Warn,
        });
    };
    let raw = raw.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("off") || raw == "0" {
        return None;
    }
    let (mode, number) = match raw.strip_prefix("panic:") {
        Some(number) => (SnapshotRebuildThresholdMode::Panic, number),
        None => (SnapshotRebuildThresholdMode::Warn, raw),
    };
    let max_per_second = number.parse::<usize>().unwrap_or(10).max(1);
    Some(SnapshotRebuildThreshold {
        max_per_second,
        mode,
    })
}
