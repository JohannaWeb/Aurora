//! W3C MSE Track Buffer and thread-safe `TrackBufferDemuxer`.
//!
//! Reference: <https://w3c.github.io/media-source/#track-buffers>
//! Adapted closely from Ladybird's `TrackBuffer` + `TrackBufferDemuxer`.
//!
//! [`TrackBufferDemuxer`] owns the compressed [`CodedFrame`] storage for a
//! single elementary track behind `Arc<(Mutex<TrackBufferStorage>, Condvar)>`,
//! shared between the MSE main thread (`SourceBufferProcessor` writing coded
//! frames) and the on-demand decoder producer thread (pulling packets).

mod demuxer;
mod eviction;
mod storage;
#[cfg(test)]
mod tests;

use crate::media::coded_frame::{CodedFrame, TimeRanges, TrackInfo, TrackType};
use std::sync::{Arc, Condvar, Mutex};
use storage::TrackBufferStorage;

#[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DemuxError {
    EndOfStream,
    Aborted,
}

/// Thread-safe handle to a single track's coded-frame store and demuxer cursor.
#[derive(Clone)]
pub(crate) struct TrackBufferDemuxer {
    #[allow(dead_code)]
    track_id: u64,
    track_type: TrackType,
    inner: Arc<(Mutex<TrackBufferStorage>, Condvar)>,
}

impl TrackBufferDemuxer {
    pub(crate) fn new(info: &TrackInfo) -> Self {
        Self {
            track_id: info.id,
            track_type: info.track_type,
            inner: Arc::new((
                Mutex::new(TrackBufferStorage::new(info.default_duration_us)),
                Condvar::new(),
            )),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn track_id(&self) -> u64 {
        self.track_id
    }

    pub(crate) fn track_type(&self) -> TrackType {
        self.track_type
    }

    /// W3C MSE §3.5: track buffer ranges, coalesced across gaps `<= 2 * max_frame_duration`.
    pub(crate) fn track_buffer_ranges(&self) -> TimeRanges {
        let storage = self.inner.0.lock().unwrap();
        let gap = storage.max_gap_us();
        if gap <= 0 {
            storage.ranges.clone()
        } else {
            storage.ranges.coalesced(gap)
        }
    }

    pub(crate) fn total_bytes(&self) -> usize {
        self.inner.0.lock().unwrap().total_bytes
    }

    pub(crate) fn frame_count(&self) -> usize {
        self.inner.0.lock().unwrap().frames.len()
    }

    /// Highest starting presentation timestamp of any buffered coded frame (W3C MSE §2.4.6).
    pub(crate) fn highest_frame_start_us(&self) -> Option<i64> {
        let storage = self.inner.0.lock().unwrap();
        storage.frames.iter().map(|f| f.pts_us).max()
    }

    /// Highest ending presentation timestamp of any buffered coded frame.
    pub(crate) fn highest_frame_end_us(&self) -> Option<i64> {
        let storage = self.inner.0.lock().unwrap();
        storage.frames.iter().map(|f| f.end_pts_us()).max()
    }

    /// Insert a coded frame into decode-sorted order and wake any waiting decoder.
    pub(crate) fn add_coded_frame(&self, frame: CodedFrame) {
        let mut storage = self.inner.0.lock().unwrap();
        if frame.duration_us > storage.max_frame_duration_us {
            storage.max_frame_duration_us = frame.duration_us;
        }
        if frame.duration_us > 0 {
            storage.total_duration_us += frame.duration_us as i128;
            storage.duration_count += 1;
        }
        let dur = frame.duration_us.max(1);
        storage
            .ranges
            .add_range(frame.pts_us, frame.pts_us.saturating_add(dur));
        storage.total_bytes += frame.data.len();

        let key = (frame.dts_us, frame.pts_us);
        let insert_idx = storage
            .frames
            .partition_point(|existing| (existing.dts_us, existing.pts_us) <= key);
        let frame_dts = frame.dts_us;
        storage.frames.insert(insert_idx, frame);

        if insert_idx < storage.read_position
            || (insert_idx == storage.read_position
                && storage.read_position > 0
                && storage.last_returned_dts_end_us.is_some_and(|last_end| {
                    frame_dts < last_end.saturating_sub(storage.max_frame_duration_us.max(1))
                }))
        {
            storage.read_position += 1;
        }
        self.inner.1.notify_all();
    }

    /// W3C MSE §3.5.8 steps 1.14–1.15 & §3.5.9 (Coded Frame Removal):
    /// Remove all coded frames with `pts in [start_us, end_us)` AND all
    /// subsequent non-keyframes up to the next Random Access Point (keyframe).
    ///
    /// Returns the removed frames' decode timestamps so `SourceBufferProcessor`
    /// can check whether `last_decode_timestamp` was invalidated.
    pub(crate) fn remove_coded_frames_and_dependants_in_range(
        &self,
        start_us: i64,
        end_us: i64,
    ) -> Vec<i64> {
        if end_us <= start_us {
            return Vec::new();
        }
        let mut storage = self.inner.0.lock().unwrap();
        // Runs for every appended frame, and normally there is nothing there.
        if !storage.ranges.intersects(start_us, end_us) {
            return Vec::new();
        }
        let len = storage.frames.len();

        // Mark frames whose presentation timestamp falls in [start_us, end_us),
        // then extend forward in decode order from any marked frame up to the next keyframe.
        let mut remove_mask = vec![false; len];
        let mut any_removed = false;
        let mut in_dependant_tail = false;

        for i in 0..len {
            let f = &storage.frames[i];
            let in_window = f.pts_us >= start_us && f.pts_us < end_us;
            if in_window {
                remove_mask[i] = true;
                any_removed = true;
                in_dependant_tail = true;
            } else if in_dependant_tail {
                if f.is_keyframe {
                    in_dependant_tail = false;
                } else {
                    remove_mask[i] = true;
                }
            }
        }

        if !any_removed {
            return Vec::new();
        }

        let mut removed_dts = Vec::new();
        let mut kept = Vec::with_capacity(len);
        let mut new_read_pos = storage.read_position;
        let mut read_pos_invalidated = false;

        let old_frames = std::mem::take(&mut storage.frames);
        for (idx, frame) in old_frames.into_iter().enumerate() {
            if remove_mask[idx] {
                storage.total_bytes = storage.total_bytes.saturating_sub(frame.data.len());
                removed_dts.push(frame.dts_us);
                if idx < storage.read_position {
                    new_read_pos = new_read_pos.saturating_sub(1);
                } else if idx == storage.read_position {
                    read_pos_invalidated = true;
                }
            } else {
                kept.push(frame);
            }
        }

        storage.frames = kept;
        storage.read_position = new_read_pos.min(storage.frames.len());
        if read_pos_invalidated {
            // Rewind to the nearest keyframe at or before read_position so decoder stays valid.
            while storage.read_position > 0
                && storage
                    .frames
                    .get(storage.read_position)
                    .is_some_and(|f| !f.is_keyframe)
            {
                storage.read_position -= 1;
            }
            storage.last_returned_pts_us = None;
        }
        storage.recompute_ranges();
        self.inner.1.notify_all();
        removed_dts
    }
}

/// Per-track W3C MSE state owned by `SourceBufferProcessor`.
pub(crate) struct TrackBuffer {
    pub(crate) demuxer: TrackBufferDemuxer,
    /// <https://w3c.github.io/media-source/#last-decode-timestamp>
    pub(crate) last_decode_timestamp_us: Option<i64>,
    /// <https://w3c.github.io/media-source/#last-frame-duration>
    pub(crate) last_frame_duration_us: Option<i64>,
    /// <https://w3c.github.io/media-source/#highest-end-timestamp>
    pub(crate) highest_end_timestamp_us: Option<i64>,
    /// <https://w3c.github.io/media-source/#need-RAP-flag>
    pub(crate) need_random_access_point_flag: bool,
}

impl TrackBuffer {
    pub(crate) fn new(info: &TrackInfo) -> Self {
        Self {
            demuxer: TrackBufferDemuxer::new(info),
            last_decode_timestamp_us: None,
            last_frame_duration_us: None,
            highest_end_timestamp_us: None,
            need_random_access_point_flag: true,
        }
    }

    pub(crate) fn unset_timestamps(&mut self) {
        self.last_decode_timestamp_us = None;
        self.last_frame_duration_us = None;
        self.highest_end_timestamp_us = None;
    }
}
