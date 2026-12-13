use crate::media::coded_frame::{CodedFrame, TimeRanges};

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
        // Only pause for a genuine unbuffered decode-time hole (>= 250ms or 4 frames).
        // Checking DTS (not PTS) guarantees B-frame / AV1 ARF pyramids never deadlock.
        let threshold = self.max_frame_duration_us.saturating_mul(4).max(250_000);
        let next_dts = self.frames[self.read_position].dts_us;
        next_dts.saturating_sub(last_dts_end) > threshold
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
