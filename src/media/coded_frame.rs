//! Core media data structures shared between MSE byte-stream parsers,
//! track buffers, coded-frame processors, and FFmpeg packet decoders.
//!
//! All timestamps use exact signed microseconds (`i64`) so GOP splicing,
//! discontinuity detection, and `TimeRanges` arithmetic never drift due to
//! floating-point rounding.

use std::sync::Arc;

pub(crate) const US_PER_SEC: i64 = 1_000_000;

/// Supported elementary stream codecs for MSE + FFmpeg direct packet decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CodecId {
    H264,
    Vp8,
    Vp9,
    Av1,
    Aac,
    Opus,
    Vorbis,
    /// Only in files, not in MSE byte streams.
    Mp3,
    Flac,
}

impl CodecId {
    pub(crate) fn track_type(self) -> TrackType {
        match self {
            Self::H264 | Self::Vp8 | Self::Vp9 | Self::Av1 => TrackType::Video,
            Self::Aac | Self::Opus | Self::Vorbis | Self::Mp3 | Self::Flac => TrackType::Audio,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum TrackType {
    Video,
    Audio,
    Text,
}

/// Immutable codec configuration derived from an initialization segment.
///
/// Carried on every [`CodedFrame`] via `Arc<CodecConfig>` so the decoder
/// producer can detect mid-stream quality/codec switches (e.g. 360p -> 1080p)
/// with a pointer/equality check and reinitialize `AVCodecContext` seamlessly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CodecConfig {
    pub(crate) codec_id: CodecId,
    /// Raw codec initialization data passed as `AVCodecContext.extradata`
    /// (`avcC`, `av1C`, `vpcC`, `AudioSpecificConfig`, `OpusHead`, Vorbis headers).
    pub(crate) extradata: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) sample_rate: u32,
    pub(crate) channels: u16,
    /// For ISO-BMFF H.264/HEVC: NAL unit length size (typically 4 bytes).
    pub(crate) timescale: u32,
}

/// Track description extracted from an initialization segment.
#[derive(Debug, Clone)]
pub(crate) struct TrackInfo {
    pub(crate) id: u64,
    pub(crate) track_type: TrackType,
    #[allow(dead_code)]
    pub(crate) codec_config: Arc<CodecConfig>,
    pub(crate) default_duration_us: i64,
    pub(crate) language: String,
}

/// One compressed elementary-stream sample stored in a MSE Track Buffer.
#[derive(Debug, Clone)]
pub(crate) struct CodedFrame {
    /// Presentation timestamp (PTS) in microseconds.
    pub(crate) pts_us: i64,
    /// Decode timestamp (DTS) in microseconds (may differ from PTS for B-frames).
    pub(crate) dts_us: i64,
    /// Frame duration in microseconds.
    pub(crate) duration_us: i64,
    /// True if this coded frame is a Random Access Point (keyframe / IDR / audio frame).
    pub(crate) is_keyframe: bool,
    /// Compressed codec packet payload.
    pub(crate) data: Vec<u8>,
    /// Codec configuration active when this frame was demuxed.
    #[allow(dead_code)]
    pub(crate) codec_config: Arc<CodecConfig>,
}

impl CodedFrame {
    pub(crate) fn end_pts_us(&self) -> i64 {
        self.pts_us.saturating_add(self.duration_us)
    }
}

/// Sorted, disjoint list of half-open presentation intervals `[start_us, end_us)`
/// in microseconds, backing `TrackBuffer` ranges and `SourceBuffer.buffered`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TimeRanges {
    ranges: Vec<(i64, i64)>,
}

impl TimeRanges {
    pub(crate) fn new() -> Self {
        Self { ranges: Vec::new() }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    #[allow(dead_code)]
    pub(crate) fn as_slice(&self) -> &[(i64, i64)] {
        &self.ranges
    }

    pub(crate) fn to_seconds_vec(&self) -> Vec<(f64, f64)> {
        self.ranges
            .iter()
            .map(|&(s, e)| (s as f64 / US_PER_SEC as f64, e as f64 / US_PER_SEC as f64))
            .collect()
    }

    pub(crate) fn highest_end_us(&self) -> i64 {
        self.ranges.last().map_or(0, |&(_, e)| e)
    }

    pub(crate) fn add_range(&mut self, start_us: i64, end_us: i64) {
        if end_us <= start_us {
            return;
        }
        // Media mostly arrives in order, so it extends or follows the end.
        match self.ranges.last_mut() {
            Some(last) if start_us >= last.0 && start_us <= last.1 => {
                last.1 = last.1.max(end_us);
            }
            Some(last) if start_us < last.0 => {
                self.ranges.push((start_us, end_us));
                self.normalize(0);
            }
            _ => self.ranges.push((start_us, end_us)),
        }
    }

    /// Whether any range overlaps `[start_us, end_us)`.
    pub(crate) fn intersects(&self, start_us: i64, end_us: i64) -> bool {
        let next = self.ranges.partition_point(|&(_, end)| end <= start_us);
        self.ranges
            .get(next)
            .is_some_and(|&(start, _)| start < end_us)
    }

    #[allow(dead_code)]
    pub(crate) fn remove_range(&mut self, start_us: i64, end_us: i64) {
        if end_us <= start_us || self.ranges.is_empty() {
            return;
        }
        let mut out = Vec::with_capacity(self.ranges.len() + 1);
        for &(s, e) in &self.ranges {
            if e <= start_us || s >= end_us {
                out.push((s, e));
            } else {
                if s < start_us {
                    out.push((s, start_us));
                }
                if e > end_us {
                    out.push((end_us, e));
                }
            }
        }
        self.ranges = out;
    }

    /// Return a copy with adjacent ranges separated by `<= max_gap_us` coalesced.
    ///
    /// Per W3C MSE §3.5 ("track buffer ranges"): implementations may coalesce
    /// adjacent ranges separated by a gap smaller than `2 * max_frame_duration`.
    pub(crate) fn coalesced(&self, max_gap_us: i64) -> Self {
        let mut copy = self.clone();
        copy.normalize(max_gap_us.max(0));
        copy
    }

    /// Return the set intersection of `self` and `other`.
    pub(crate) fn intersection(&self, other: &Self) -> Self {
        let mut out = Vec::new();
        let (mut i, mut j) = (0usize, 0usize);
        while i < self.ranges.len() && j < other.ranges.len() {
            let s = self.ranges[i].0.max(other.ranges[j].0);
            let e = self.ranges[i].1.min(other.ranges[j].1);
            if e > s {
                out.push((s, e));
            }
            if self.ranges[i].1 < other.ranges[j].1 {
                i += 1;
            } else {
                j += 1;
            }
        }
        Self { ranges: out }
    }

    /// Extend the end of the last range to `new_end_us` (used by W3C MSE §2.2
    /// when `MediaSource.readyState === "ended"`).
    pub(crate) fn extend_last_end_to(&mut self, new_end_us: i64) {
        if let Some(last) = self.ranges.last_mut()
            && new_end_us > last.1
        {
            last.1 = new_end_us;
        }
    }

    fn normalize(&mut self, max_gap_us: i64) {
        if self.ranges.len() <= 1 {
            return;
        }
        self.ranges
            .sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut merged: Vec<(i64, i64)> = Vec::with_capacity(self.ranges.len());
        for (s, e) in self.ranges.drain(..) {
            if e <= s {
                continue;
            }
            if let Some(prev) = merged.last_mut()
                && (s <= prev.1 || s.saturating_sub(prev.1) < max_gap_us)
            {
                if e > prev.1 {
                    prev.1 = e;
                }
                continue;
            }
            merged.push((s, e));
        }
        self.ranges = merged;
    }
}

pub(crate) fn secs_to_us(secs: f64) -> i64 {
    if !secs.is_finite() {
        return if secs.is_sign_positive() {
            i64::MAX
        } else {
            i64::MIN
        };
    }
    (secs * US_PER_SEC as f64).round() as i64
}

pub(crate) fn us_to_secs(us: i64) -> f64 {
    us as f64 / US_PER_SEC as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_ranges_coalesce_subtract_and_intersect() {
        let mut a = TimeRanges::new();
        a.add_range(0, 1_000_000);
        a.add_range(1_020_000, 2_000_000);
        assert_eq!(a.as_slice(), &[(0, 1_000_000), (1_020_000, 2_000_000)]);
        assert_eq!(a.coalesced(40_000).as_slice(), &[(0, 2_000_000)]);

        let mut c = a.coalesced(40_000);
        c.remove_range(500_000, 1_500_000);
        assert_eq!(c.as_slice(), &[(0, 500_000), (1_500_000, 2_000_000)]);

        for (start, end, expected) in [
            (500_000, 1_500_000, false),
            (499_999, 500_000, true),
            (1_500_000, 1_500_001, true),
            (2_000_000, 3_000_000, false),
        ] {
            assert_eq!(c.intersects(start, end), expected, "[{start}, {end})");
        }

        let mut b = TimeRanges::new();
        b.add_range(250_000, 1_750_000);
        assert_eq!(
            c.intersection(&b).as_slice(),
            &[(250_000, 500_000), (1_500_000, 1_750_000)]
        );
    }

    #[test]
    fn time_ranges_do_not_depend_on_insertion_order() {
        let intervals = [(0, 10), (10, 20), (30, 40), (35, 38), (32, 50), (60, 70)];
        let expected = [(0, 20), (30, 50), (60, 70)];
        for rotation in 0..intervals.len() {
            for reverse in [false, true] {
                let mut order = intervals;
                order.rotate_left(rotation);
                if reverse {
                    order.reverse();
                }
                let mut ranges = TimeRanges::new();
                for (start, end) in order {
                    ranges.add_range(start, end);
                }
                assert_eq!(ranges.as_slice(), &expected, "added as {order:?}");
            }
        }
    }
}
