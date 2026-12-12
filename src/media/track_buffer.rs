//! W3C MSE Track Buffer and thread-safe `TrackBufferDemuxer`.
//!
//! Reference: <https://w3c.github.io/media-source/#track-buffers>
//! Adapted closely from Ladybird's `TrackBuffer` + `TrackBufferDemuxer`.
//!
//! [`TrackBufferDemuxer`] owns the compressed [`CodedFrame`] storage for a
//! single elementary track behind `Arc<(Mutex<TrackBufferStorage>, Condvar)>`,
//! shared between the MSE main thread (`SourceBufferProcessor` writing coded
//! frames) and the on-demand decoder producer thread (pulling packets).

use crate::media::coded_frame::{CodedFrame, TimeRanges, TrackInfo, TrackType};
use std::sync::{Arc, Condvar, Mutex};

#[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DemuxError {
    EndOfStream,
    Aborted,
}

struct TrackBufferStorage {
    /// Coded frames ordered by `(dts_us, pts_us)` for decode-order feeding.
    frames: Vec<CodedFrame>,
    /// Next frame index to hand to the decoder producer.
    read_position: usize,
    /// Presentation time of the most recently returned sample (for eviction protection).
    last_returned_pts_us: Option<i64>,
    /// Decode-time end (`dts_us + duration_us`) of the most recently returned sample
    /// (monotonic even with deep B-frame / AV1 ARF pyramids, used for gap detection).
    last_returned_dts_end_us: Option<i64>,
    /// Exact uncoalesced buffered presentation intervals of `frames`.
    ranges: TimeRanges,
    /// Maximum frame duration observed so far (for decoder gap detection).
    max_frame_duration_us: i64,
    /// Default frame duration from container metadata (fallback for coalescing).
    default_duration_us: i64,
    /// Running sum and count of positive frame durations (for nominal 2x coalescing).
    total_duration_us: i128,
    duration_count: u64,
    /// Total compressed payload bytes held in `frames`.
    total_bytes: usize,
    reached_eos: bool,
    aborted: bool,
}

impl TrackBufferStorage {
    fn new(default_duration_us: i64) -> Self {
        Self {
            frames: Vec::new(),
            read_position: 0,
            last_returned_pts_us: None,
            last_returned_dts_end_us: None,
            ranges: TimeRanges::new(),
            max_frame_duration_us: default_duration_us.max(0),
            default_duration_us: default_duration_us.max(0),
            total_duration_us: 0,
            duration_count: 0,
            total_bytes: 0,
            reached_eos: false,
            aborted: false,
        }
    }

    fn max_gap_us(&self) -> i64 {
        let nominal = if self.duration_count > 0 {
            (self.total_duration_us / self.duration_count as i128).clamp(0, i64::MAX as i128) as i64
        } else {
            self.default_duration_us
        };
        nominal.saturating_mul(2)
    }

    fn recompute_ranges(&mut self) {
        let mut r = TimeRanges::new();
        let mut dur_sum: i128 = 0;
        let mut dur_cnt: u64 = 0;
        for f in &self.frames {
            let dur = f.duration_us.max(1);
            r.add_range(f.pts_us, f.pts_us.saturating_add(dur));
            if f.duration_us > 0 {
                dur_sum += f.duration_us as i128;
                dur_cnt += 1;
            }
        }
        self.ranges = r;
        self.total_duration_us = dur_sum;
        self.duration_count = dur_cnt;
    }

    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    fn next_frame_is_in_gap(&self) -> bool {
        if self.reached_eos || self.read_position >= self.frames.len() {
            return false;
        }
        let Some(last_dts_end) = self.last_returned_dts_end_us else {
            return false;
        };
        // Only pause for a genuine unbuffered decode-time hole (>= 250ms or 4 frames).
        // Checking DTS (not PTS) guarantees B-frame / AV1 ARF pyramids never deadlock.
        let threshold = self.max_frame_duration_us.saturating_mul(4).max(250_000);
        let next_dts = self.frames[self.read_position].dts_us;
        next_dts.saturating_sub(last_dts_end) > threshold
    }

    fn is_frame_evictable(&self, frame: &CodedFrame, current_time_us: i64) -> bool {
        let mut protect_start = current_time_us;
        let mut protect_end = current_time_us;
        if let Some(last) = self.last_returned_pts_us {
            protect_start = protect_start.min(last);
            protect_end = protect_end.max(last);
        }
        // Keep a 1-second safety margin around current playback / decode position.
        let margin = 1_000_000;
        frame.end_pts_us() < protect_start.saturating_sub(margin)
            || frame.pts_us > protect_end.saturating_add(margin)
    }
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
                && storage
                    .last_returned_dts_end_us
                    .is_some_and(|last_end| {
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
        let len = storage.frames.len();
        if len == 0 {
            return Vec::new();
        }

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

    /// Snapshot of evictable frames at the front of the buffer as `(pts_us, byte_len)`.
    pub(crate) fn evictable_prefix_summary(&self, current_time_us: i64) -> Vec<(i64, usize)> {
        let storage = self.inner.0.lock().unwrap();
        storage
            .frames
            .iter()
            .take_while(|f| storage.is_frame_evictable(f, current_time_us))
            .map(|f| (f.pts_us, f.data.len()))
            .collect()
    }

    /// Evict up to `max_count` evictable frames from the front of the track buffer
    /// with a single `Vec::drain` and a single `recompute_ranges` pass.
    pub(crate) fn evict_earliest_batch(&self, max_count: usize, current_time_us: i64) -> usize {
        if max_count == 0 {
            return 0;
        }
        let mut storage = self.inner.0.lock().unwrap();
        let actual = storage
            .frames
            .iter()
            .take(max_count)
            .take_while(|f| storage.is_frame_evictable(f, current_time_us))
            .count();
        if actual == 0 {
            return 0;
        }
        let bytes: usize = storage.frames[..actual].iter().map(|f| f.data.len()).sum();
        storage.frames.drain(0..actual);
        storage.total_bytes = storage.total_bytes.saturating_sub(bytes);
        storage.read_position = storage.read_position.saturating_sub(actual);
        storage.recompute_ranges();
        bytes
    }

    /// Snapshot of evictable frames at the back of the buffer (latest first) as
    /// `(pts_us, dts_us, byte_len)`.
    pub(crate) fn evictable_suffix_summary(&self, current_time_us: i64) -> Vec<(i64, i64, usize)> {
        let storage = self.inner.0.lock().unwrap();
        storage
            .frames
            .iter()
            .rev()
            .take_while(|f| storage.is_frame_evictable(f, current_time_us))
            .map(|f| (f.pts_us, f.dts_us, f.data.len()))
            .collect()
    }

    /// Evict up to `max_count` evictable frames from the back of the track buffer
    /// with a single `Vec::truncate` and a single `recompute_ranges` pass.
    /// Returns `(bytes_evicted, removed_dts_latest_first)`.
    pub(crate) fn evict_latest_batch(
        &self,
        max_count: usize,
        current_time_us: i64,
    ) -> (usize, Vec<i64>) {
        if max_count == 0 {
            return (0, Vec::new());
        }
        let mut storage = self.inner.0.lock().unwrap();
        let actual = storage
            .frames
            .iter()
            .rev()
            .take(max_count)
            .take_while(|f| storage.is_frame_evictable(f, current_time_us))
            .count();
        if actual == 0 {
            return (0, Vec::new());
        }
        let new_len = storage.frames.len() - actual;
        let mut bytes = 0usize;
        let mut removed_dts = Vec::with_capacity(actual);
        for frame in storage.frames[new_len..].iter().rev() {
            bytes += frame.data.len();
            removed_dts.push(frame.dts_us);
        }
        storage.frames.truncate(new_len);
        storage.total_bytes = storage.total_bytes.saturating_sub(bytes);
        if storage.read_position > new_len {
            storage.read_position = new_len;
        }
        storage.recompute_ranges();
        (bytes, removed_dts)
    }

    #[cfg(test)]
    pub(crate) fn earliest_evictable_frame_ts(&self, current_time_us: i64) -> Option<i64> {
        let storage = self.inner.0.lock().unwrap();
        let first = storage.frames.first()?;
        storage
            .is_frame_evictable(first, current_time_us)
            .then_some(first.pts_us)
    }

    /// Reference single-frame front eviction retained for test equivalence checks.
    #[cfg(test)]
    pub(crate) fn take_earliest_frame(&self) -> usize {
        let mut storage = self.inner.0.lock().unwrap();
        if storage.frames.is_empty() {
            return 0;
        }
        let frame = storage.frames.remove(0);
        let bytes = frame.data.len();
        storage.total_bytes = storage.total_bytes.saturating_sub(bytes);
        if storage.read_position > 0 {
            storage.read_position -= 1;
        }
        storage.recompute_ranges();
        bytes
    }

    #[cfg(test)]
    pub(crate) fn latest_evictable_frame_ts(&self, current_time_us: i64) -> Option<i64> {
        let storage = self.inner.0.lock().unwrap();
        let last = storage.frames.last()?;
        storage
            .is_frame_evictable(last, current_time_us)
            .then_some(last.pts_us)
    }

    /// Reference single-frame back eviction retained for test equivalence checks.
    #[cfg(test)]
    pub(crate) fn take_latest_frame(&self) -> (usize, Option<i64>) {
        let mut storage = self.inner.0.lock().unwrap();
        let Some(frame) = storage.frames.pop() else {
            return (0, None);
        };
        let bytes = frame.data.len();
        let dts = frame.dts_us;
        storage.total_bytes = storage.total_bytes.saturating_sub(bytes);
        if storage.read_position > storage.frames.len() {
            storage.read_position = storage.frames.len();
        }
        storage.recompute_ranges();
        (bytes, Some(dts))
    }

    pub(crate) fn set_reached_end_of_stream(&self) {
        let mut storage = self.inner.0.lock().unwrap();
        storage.reached_eos = true;
        self.inner.1.notify_all();
    }

    pub(crate) fn clear_reached_end_of_stream(&self) {
        let mut storage = self.inner.0.lock().unwrap();
        storage.reached_eos = false;
    }

    pub(crate) fn abort_blocking_reads(&self) {
        let mut storage = self.inner.0.lock().unwrap();
        storage.aborted = true;
        self.inner.1.notify_all();
    }

    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    pub(crate) fn reset_abort(&self) {
        let mut storage = self.inner.0.lock().unwrap();
        storage.aborted = false;
    }

    /// Blocking read called on the decoder producer thread to pull the next
    /// coded frame in decode order. Blocks until data arrives, EOS, or abort.
    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    pub(crate) fn get_next_sample(&self) -> Result<CodedFrame, DemuxError> {
        let mut storage = self.inner.0.lock().unwrap();
        loop {
            if storage.aborted {
                return Err(DemuxError::Aborted);
            }
            if storage.read_position < storage.frames.len() && !storage.next_frame_is_in_gap() {
                let idx = storage.read_position;
                let frame = storage.frames[idx].clone();
                storage.last_returned_pts_us = Some(frame.pts_us);
                storage.last_returned_dts_end_us =
                    Some(frame.dts_us.saturating_add(frame.duration_us.max(0)));
                storage.read_position = idx + 1;
                return Ok(frame);
            }
            if storage.read_position >= storage.frames.len() && storage.reached_eos {
                return Err(DemuxError::EndOfStream);
            }
            storage = self.inner.1.wait(storage).unwrap();
        }
    }

    /// If the demuxer is paused at an unbuffered gap and playback has reached
    /// the start of the next buffered frame, bridge across the gap to the next
    /// keyframe so playback never freezes permanently on a DASH/SABR hole.
    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    pub(crate) fn bridge_gap_if_reached(&self, current_time_us: i64) {
        let mut storage = self.inner.0.lock().unwrap();
        if storage.read_position < storage.frames.len()
            && storage.next_frame_is_in_gap()
            && current_time_us.saturating_add(50_000) >= storage.frames[storage.read_position].pts_us
        {
            let start = storage.read_position;
            if let Some(rel) = storage.frames[start..].iter().position(|f| f.is_keyframe) {
                storage.read_position = start + rel;
            }
            storage.last_returned_dts_end_us = None;
            self.inner.1.notify_all();
        }
    }

    /// Seek `read_position` to the most recent keyframe `<= target_us`
    /// (or the earliest keyframe if all frames are slightly after `target_us`).
    /// Returns `true` if a suitable keyframe was found.
    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    pub(crate) fn seek_to_most_recent_keyframe(&self, target_us: i64) -> bool {
        let mut storage = self.inner.0.lock().unwrap();
        if storage.frames.is_empty() {
            storage.read_position = 0;
            storage.last_returned_pts_us = None;
            storage.last_returned_dts_end_us = None;
            return false;
        }
        let mut best_idx: Option<usize> = None;
        for (i, f) in storage.frames.iter().enumerate() {
            if f.pts_us <= target_us + 5_000 && f.is_keyframe {
                best_idx = Some(i);
            }
            if f.pts_us > target_us + 5_000 && best_idx.is_some() {
                break;
            }
        }
        let chosen = best_idx.or_else(|| storage.frames.iter().position(|f| f.is_keyframe));
        if let Some(idx) = chosen {
            storage.read_position = idx;
            storage.last_returned_pts_us = None;
            storage.last_returned_dts_end_us = None;
            self.inner.1.notify_all();
            true
        } else {
            false
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::coded_frame::{CodecConfig, CodecId};

    fn dummy_config() -> Arc<CodecConfig> {
        Arc::new(CodecConfig {
            codec_id: CodecId::Vp9,
            extradata: Vec::new(),
            width: 640,
            height: 360,
            sample_rate: 0,
            channels: 0,
            timescale: 1_000_000,
        })
    }

    fn frame(pts_ms: i64, dur_ms: i64, key: bool, tag: u8) -> CodedFrame {
        CodedFrame {
            pts_us: pts_ms * 1000,
            dts_us: pts_ms * 1000,
            duration_us: dur_ms * 1000,
            is_keyframe: key,
            data: vec![tag; 16],
            codec_config: dummy_config(),
        }
    }

    #[test]
    fn coded_frame_removal_drops_dependant_non_keyframes_up_to_next_rap() {
        let info = TrackInfo {
            id: 1,
            track_type: TrackType::Video,
            codec_config: dummy_config(),
            default_duration_us: 100_000,
            language: String::new(),
        };
        let demux = TrackBufferDemuxer::new(&info);
        // GOP 1: key@0ms, P@100ms, P@200ms. GOP 2: key@300ms, P@400ms.
        demux.add_coded_frame(frame(0, 100, true, 1));
        demux.add_coded_frame(frame(100, 100, false, 2));
        demux.add_coded_frame(frame(200, 100, false, 3));
        demux.add_coded_frame(frame(300, 100, true, 4));
        demux.add_coded_frame(frame(400, 100, false, 5));

        // Removing [100ms, 150ms) MUST remove P@100ms AND dependant P@200ms,
        // stopping right at key@300ms!
        let removed = demux.remove_coded_frames_and_dependants_in_range(100_000, 150_000);
        assert_eq!(removed, vec![100_000, 200_000]);
        assert_eq!(demux.frame_count(), 3);
        assert_eq!(
            demux.track_buffer_ranges().as_slice(),
            &[(0, 100_000), (300_000, 500_000)]
        );
    }

    #[test]
    fn bframe_pyramid_does_not_deadlock_demuxer() {
        let info = TrackInfo {
            id: 1,
            track_type: TrackType::Video,
            codec_config: dummy_config(),
            default_duration_us: 33_333,
            language: String::new(),
        };
        let demux = TrackBufferDemuxer::new(&info);
        // 4-frame B-frame / AV1 ARF pyramid: monotonic DTS, PTS jumps +133ms (> 2 * 33ms).
        let samples = [
            (0, 0, true, 1),
            (33_333, 133_332, false, 2),
            (66_666, 66_666, false, 3),
            (99_999, 33_333, false, 4),
            (133_332, 99_999, false, 5),
        ];
        for (dts_us, pts_us, is_keyframe, tag) in samples {
            demux.add_coded_frame(CodedFrame {
                pts_us,
                dts_us,
                duration_us: 33_333,
                is_keyframe,
                data: vec![tag; 8],
                codec_config: dummy_config(),
            });
        }

        let mut tags = Vec::new();
        for _ in 0..samples.len() {
            let f = demux.get_next_sample().expect("B-frame pyramid must not stall");
            tags.push(f.data[0]);
        }
        assert_eq!(tags, vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn gap_recovery_bridges_unbuffered_hole() {
        let info = TrackInfo {
            id: 1,
            track_type: TrackType::Video,
            codec_config: dummy_config(),
            default_duration_us: 33_333,
            language: String::new(),
        };
        let demux = TrackBufferDemuxer::new(&info);
        demux.add_coded_frame(frame(0, 33, true, 1));
        // 1-second unbuffered hole, then a new GOP starting at 1000ms.
        demux.add_coded_frame(frame(1000, 33, true, 2));

        let f0 = demux.get_next_sample().unwrap();
        assert_eq!(f0.data[0], 1);
        // Demuxer pauses at the 1s hole until playback reaches 1.0s, then bridges cleanly.
        demux.bridge_gap_if_reached(1_000_000);
        let f1 = demux.get_next_sample().unwrap();
        assert_eq!(f1.data[0], 2);
    }

    #[test]
    fn batch_eviction_matches_single_frame_eviction_on_ranges_cursor_and_bytes() {
        let info = TrackInfo {
            id: 1,
            track_type: TrackType::Video,
            codec_config: dummy_config(),
            default_duration_us: 100_000,
            language: String::new(),
        };
        let batch = TrackBufferDemuxer::new(&info);
        let single = TrackBufferDemuxer::new(&info);
        for i in 0..100i64 {
            let f = frame(i * 100, 100, i % 10 == 0, (i % 251) as u8);
            batch.add_coded_frame(f.clone());
            single.add_coded_frame(f);
        }
        // Advance decoder read cursor to frame 40 (pts = 4_000ms).
        for _ in 0..40 {
            let _ = batch.get_next_sample().unwrap();
            let _ = single.get_next_sample().unwrap();
        }
        let current_time_us = 4_000_000;

        // Front eviction: 15 earliest evictable frames.
        let batch_front = batch.evict_earliest_batch(15, current_time_us);
        let mut single_front = 0;
        for _ in 0..15 {
            assert!(single.earliest_evictable_frame_ts(current_time_us).is_some());
            single_front += single.take_earliest_frame();
        }
        assert_eq!(batch_front, single_front);
        assert_eq!(batch.total_bytes(), single.total_bytes());
        assert_eq!(batch.frame_count(), single.frame_count());
        assert_eq!(
            batch.track_buffer_ranges().as_slice(),
            single.track_buffer_ranges().as_slice()
        );

        // Back eviction: 20 latest evictable frames.
        let (batch_back, batch_dts) = batch.evict_latest_batch(20, current_time_us);
        let mut single_back = 0;
        let mut single_dts = Vec::new();
        for _ in 0..20 {
            assert!(single.latest_evictable_frame_ts(current_time_us).is_some());
            let (b, dts) = single.take_latest_frame();
            single_back += b;
            single_dts.push(dts.unwrap());
        }
        assert_eq!(batch_back, single_back);
        assert_eq!(batch_dts, single_dts);
        assert_eq!(batch.total_bytes(), single.total_bytes());
        assert_eq!(batch.frame_count(), single.frame_count());
        assert_eq!(
            batch.track_buffer_ranges().as_slice(),
            single.track_buffer_ranges().as_slice()
        );

        // Next sample from read cursor must be identical in both demuxers.
        let next_batch = batch.get_next_sample().unwrap();
        let next_single = single.get_next_sample().unwrap();
        assert_eq!(next_batch.pts_us, next_single.pts_us);
        assert_eq!(next_batch.data, next_single.data);
    }
}
