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
        let last_op_id = self.blitz_doc.as_ref().and_then(|doc| {
            doc.borrow()
                .last_mirror_mutation_trace()
                .map(|trace| trace.op_id)
        });
        log::warn!(
            "Rebuilding Blitz snapshot from legacy DOM: reason={:?} source={:?} last_mirror_op_id={:?}",
            reason,
            source,
            last_op_id
        );
        match BlitzDocument::try_from_dom(
            &self.dom,
            self.base_url.as_deref(),
            &self.identity,
            content_w,
            content_h,
        ) {
            Some(mut next_doc) => {
                if let Some(existing) = self.blitz_doc.as_ref() {
                    next_doc.set_scroll_y(existing.borrow().viewport_scroll_y());
                    next_doc.take_over_sheets(&existing.borrow());
                }
                let handle = match self.blitz_doc.as_ref() {
                    Some(existing) => {
                        *existing.borrow_mut() = next_doc;
                        existing.clone()
                    }
                    None => {
                        let handle = Rc::new(RefCell::new(next_doc));
                        self.blitz_doc = Some(handle.clone());
                        handle
                    }
                };
                if let Some(runtime) = self.runtime.as_mut() {
                    runtime.set_render_document(Some(handle));
                }
                self.blitz_snapshot_dirty = false;
                self.pending_snapshot_rebuild_reason = None;
                self.pending_snapshot_rebuild_source = None;
                self.snapshot_rebuild_count += 1;
                self.consecutive_snapshot_rebuilds += 1;
                self.last_snapshot_rebuild_reason = Some(reason);
                self.last_snapshot_rebuild_source = source;
                self.last_snapshot_rebuild_op_id = last_op_id;
                self.debug_check_excessive_snapshot_rebuilds(reason, last_op_id);
            }
            None => {
                log::warn!(
                    "Blitz snapshot rebuild failed; keeping previous renderer snapshot: reason={:?} source={:?} last_mirror_op_id={:?}",
                    reason,
                    source,
                    last_op_id
                );
            }
        }
    }

    /// Marks the document as needing a reflow. This should be called by the JS bridge
    /// after any DOM or style mutation that affects the visual state.
    #[cfg(test)]
    pub fn mark_dirty(&mut self) {
        self.needs_reflow = true;
        self.mark_blitz_snapshot_dirty(SnapshotRebuildReason::ExplicitDirty);
    }

    #[cfg(debug_assertions)]
    fn debug_check_excessive_snapshot_rebuilds(
        &mut self,
        reason: SnapshotRebuildReason,
        last_op_id: Option<u64>,
    ) {
        let Some(threshold) = snapshot_rebuild_threshold_from_env() else {
            return;
        };
        let Some(message) = self.debug_record_snapshot_rebuild_event(threshold, reason, last_op_id)
        else {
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
        last_op_id: Option<u64>,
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
            "Excessive Blitz snapshot rebuilds: {} rebuilds in the last second, threshold={}, reason={:?}, last_mirror_op_id={:?}. Incremental sync is incomplete or repeatedly failing.",
            self.snapshot_rebuild_events.len(),
            threshold.max_per_second,
            reason,
            last_op_id
        ))
    }

    #[cfg(not(debug_assertions))]
    fn debug_check_excessive_snapshot_rebuilds(
        &mut self,
        _reason: SnapshotRebuildReason,
        _last_op_id: Option<u64>,
    ) {
    }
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
