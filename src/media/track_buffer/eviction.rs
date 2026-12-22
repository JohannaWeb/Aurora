use super::TrackBufferDemuxer;

impl TrackBufferDemuxer {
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

    /// Drop the frames before the last keyframe at or before `before_us`, all
    /// of which the reader has passed.
    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    pub(crate) fn evict_groups_before(&self, before_us: i64) {
        let mut storage = self.inner.0.lock().unwrap();
        if storage.frames.first().is_none_or(|f| f.pts_us > before_us) {
            return;
        }
        let read = storage.frames[..storage.read_position].iter();
        let Some(count) = read
            .clone()
            .rposition(|f| f.is_keyframe && f.pts_us <= before_us)
            .filter(|&count| count > 0)
        else {
            return;
        };
        let bytes: usize = read.take(count).map(|f| f.data.len()).sum();
        storage.frames.drain(..count);
        storage.total_bytes = storage.total_bytes.saturating_sub(bytes);
        storage.read_position -= count;
        storage.recompute_ranges();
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
}
