use crate::media::coded_frame::{CodedFrame, TimeRanges};

/// How far after the start of the presentation the first buffered frame may
/// begin and still play from the start (W3C MSE, presentation start time).
const START_GAP_ALLOWANCE_US: i64 = 1_000_000;

pub(super) struct TrackBufferStorage {
    /// Coded frames ordered by `(dts_us, pts_us)` for decode-order feeding.
    pub(super) frames: Vec<CodedFrame>,
    /// Next frame index to hand to the decoder producer.
    pub(super) read_position: usize,
    /// Presentation time of the most recently returned sample (for eviction protection).
    pub(super) last_returned_pts_us: Option<i64>,
    /// Decode-time end (`dts_us + duration_us`) of the most recently returned sample
    /// (monotonic even with deep B-frame / AV1 ARF pyramids, used for gap detection).
    pub(super) last_returned_dts_end_us: Option<i64>,
    /// Exact uncoalesced buffered presentation intervals of `frames`.
    pub(super) ranges: TimeRanges,
    /// Maximum frame duration observed so far (for decoder gap detection).
    pub(super) max_frame_duration_us: i64,
    /// Default frame duration from container metadata (fallback for coalescing).
    pub(super) default_duration_us: i64,
    /// Running sum and count of positive frame durations (for nominal 2x coalescing).
    pub(super) total_duration_us: i128,
    pub(super) duration_count: u64,
    /// Total compressed payload bytes held in `frames`.
    pub(super) total_bytes: usize,
    pub(super) reached_eos: bool,
    pub(super) aborted: bool,
    /// Seek target the reader has not moved to yet, because no buffered frame
    /// covered it so far.
    pub(super) pending_seek_us: Option<i64>,
    /// The reader has taken every frame it may read and waits for more.
    pub(super) reader_idle: bool,
}

impl TrackBufferStorage {
    pub(super) fn new(default_duration_us: i64) -> Self {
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
            pending_seek_us: None,
            reader_idle: false,
        }
    }

    pub(super) fn max_gap_us(&self) -> i64 {
        let nominal = if self.duration_count > 0 {
            (self.total_duration_us / self.duration_count as i128).clamp(0, i64::MAX as i128) as i64
        } else {
            self.default_duration_us
        };
        nominal.saturating_mul(2)
    }

    pub(super) fn recompute_ranges(&mut self) {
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
    pub(super) fn next_frame_is_in_gap(&self) -> bool {
        if self.reached_eos || self.read_position >= self.frames.len() {
            return false;
        }
        let Some(last_dts_end) = self.last_returned_dts_end_us else {
            return false;
        };
        // Checking DTS (not PTS) guarantees B-frame / AV1 ARF pyramids never deadlock.
        let next_dts = self.frames[self.read_position].dts_us;
        next_dts.saturating_sub(last_dts_end) > self.playable_gap_us()
    }

    /// Widest hole playback runs across; a wider one needs data or a seek.
    fn playable_gap_us(&self) -> i64 {
        self.max_frame_duration_us.saturating_mul(4).max(250_000)
    }

    /// The buffered range that playback at `pos_us` is in, or runs into across
    /// a playable hole.
    fn range_index_at(&self, pos_us: i64) -> Option<usize> {
        let ranges = self.ranges.as_slice();
        let next = ranges.partition_point(|&(start, _)| start <= pos_us);
        if next > 0 && pos_us < ranges[next - 1].1 {
            return Some(next - 1);
        }
        let &(start, _) = ranges.get(next)?;
        let starts_presentation = next == 0 && pos_us >= 0 && start <= START_GAP_ALLOWANCE_US;
        (starts_presentation || start.saturating_sub(pos_us) <= self.playable_gap_us())
            .then_some(next)
    }

    /// End of the media that plays without a break from `pos_us`: `i64::MAX`
    /// once the track runs to the end of the stream, `None` when `pos_us` is
    /// not buffered. A position at the very end of a range yields that end.
    pub(super) fn playable_end_us(&self, pos_us: i64) -> Option<i64> {
        let ranges = self.ranges.as_slice();
        let Some(last) = ranges.len().checked_sub(1) else {
            return self.reached_eos.then_some(i64::MAX);
        };
        let Some(mut index) = self.range_index_at(pos_us) else {
            if self.reached_eos && pos_us >= ranges[last].1 {
                return Some(i64::MAX);
            }
            let before = ranges.partition_point(|&(start, _)| start <= pos_us);
            let end = ranges[before.checked_sub(1)?].1;
            return (pos_us.saturating_sub(end) <= 1_000).then_some(end);
        };
        let gap = self.playable_gap_us();
        while index < last && ranges[index + 1].0.saturating_sub(ranges[index].1) <= gap {
            index += 1;
        }
        Some(if index == last && self.reached_eos {
            i64::MAX
        } else {
            ranges[index].1
        })
    }

    /// Keyframe to decode from to present `target_us`, if it is buffered. Once
    /// the stream has ended, a target past the media resolves to its last GOP.
    fn seek_index(&self, target_us: i64) -> Option<usize> {
        let ranges = self.ranges.as_slice();
        let gap = self.playable_gap_us();
        let (run_start, from_us) = match self.range_index_at(target_us) {
            Some(index) => {
                let mut first = index;
                while first > 0 && ranges[first].0.saturating_sub(ranges[first - 1].1) <= gap {
                    first -= 1;
                }
                (ranges[first].0, target_us.max(ranges[index].0))
            }
            None if self.reached_eos => (i64::MIN, target_us),
            None => return None,
        };
        let limit = from_us.saturating_add(5_000);
        self.frames
            .iter()
            .rposition(|f| f.is_keyframe && f.pts_us <= limit && f.pts_us >= run_start)
            .or_else(|| {
                self.frames
                    .iter()
                    .position(|f| f.is_keyframe && f.pts_us >= run_start)
            })
    }

    /// Move the read cursor to a pending seek target that has become buffered.
    pub(super) fn resolve_pending_seek(&mut self) {
        if let Some(target_us) = self.pending_seek_us
            && let Some(index) = self.seek_index(target_us)
        {
            self.pending_seek_us = None;
            self.read_position = index;
            self.last_returned_pts_us = None;
            self.last_returned_dts_end_us = None;
        }
    }

    /// Whether the next read returns a frame without waiting.
    pub(super) fn has_readable_frame(&self) -> bool {
        match self.pending_seek_us {
            Some(target_us) => self.seek_index(target_us).is_some(),
            None => self.read_position < self.frames.len() && !self.next_frame_is_in_gap(),
        }
    }

    pub(super) fn is_frame_evictable(&self, frame: &CodedFrame, current_time_us: i64) -> bool {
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
