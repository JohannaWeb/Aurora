//! W3C Media Source Extensions `SourceBufferProcessor`.
//!
//! Reference: <https://w3c.github.io/media-source/#sourcebuffer-algorithms>
//! Adapted closely from Ladybird's `SourceBufferProcessor` with full support
//! for `mode = "sequence"`, `timestampOffset`, `appendWindowStart..End`,
//! B-frame `dts != pts`, `remove(start, end)`, `changeType()`, and spec
//! coded-frame eviction.

mod coded_frames;
mod eviction;
mod parser_loop;
#[cfg(test)]
mod tests;

use crate::media::bytestream::{ByteStreamParser, parser_for_mime};
use crate::media::coded_frame::{TimeRanges, TrackInfo, TrackType, secs_to_us, us_to_secs};
use crate::media::track_buffer::{TrackBuffer, TrackBufferDemuxer};
use std::collections::BTreeMap;

/// Per-track byte capacities (matches Ladybird & Chromium MSE quotas).
const AUDIO_TRACK_CAPACITY_BYTES: usize = 12 * 1024 * 1024;
const VIDEO_TRACK_CAPACITY_BYTES: usize = 150 * 1024 * 1024;
const TEXT_TRACK_CAPACITY_BYTES: usize = 1024 * 1024;

/// <https://w3c.github.io/media-source/#dfn-append-state>
#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppendState {
    WaitingForSegment,
    ParsingInitSegment,
    ParsingMediaSegment,
}

/// <https://w3c.github.io/media-source/#dom-appendmode>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppendMode {
    Segments,
    Sequence,
}

/// Outcome of running the Segment Parser Loop (§3.5.1) for one `appendBuffer`.
pub(crate) struct AppendResult {
    /// Non-`None` if the byte stream violated the MSE spec -> run Append Error (§3.5.3).
    pub(crate) append_error: Option<String>,
    /// True if at least one initialization segment was processed during this append.
    pub(crate) init_segment_received: bool,
    /// Duration signaled by an initialization segment (`Some(f64::INFINITY)` if unspecified in init).
    pub(crate) init_duration_secs: Option<f64>,
    /// Highest frame end timestamp (seconds) if any coded frames were added.
    pub(crate) highest_end_secs: Option<f64>,
    /// Newly created track demuxers from the first initialization segment (to attach to decoders).
    pub(crate) new_tracks: Vec<(TrackInfo, TrackBufferDemuxer)>,
    /// Updated `timestampOffset` (seconds) in case `sequence` mode adjusted it.
    pub(crate) timestamp_offset_secs: f64,
    /// True if coded frame processing actually modified `timestampOffset`.
    pub(crate) timestamp_offset_updated: bool,
    /// True if any coded frames exist in this SourceBuffer after processing.
    pub(crate) has_buffered_frames: bool,
}

pub(crate) struct SourceBufferProcessor {
    mime_type: String,
    parser: Box<dyn ByteStreamParser>,
    input_buffer: Vec<u8>,
    track_buffers: BTreeMap<u64, TrackBuffer>,
    /// Track counts from the first initialization segment (verified on subsequent init segments).
    initial_track_counts: Option<(usize, usize, usize)>,
    initial_track_ids: Vec<u64>,

    append_state: AppendState,
    mode: AppendMode,
    group_start_timestamp_us: Option<i64>,
    group_end_timestamp_us: i64,
    timestamp_offset_us: i64,
    append_window_start_us: i64,
    append_window_end_us: i64,
    append_window_start_secs: f64,
    append_window_end_secs: f64,
    generate_timestamps_flag: bool,
    first_init_received: bool,
    pending_init_for_change_type: bool,
    buffer_full_flag: bool,
}

impl SourceBufferProcessor {
    pub(crate) fn new(mime_type: &str) -> Result<Self, String> {
        let parser = parser_for_mime(mime_type)
            .ok_or_else(|| format!("unsupported MSE byte stream MIME: {mime_type}"))?;
        Ok(Self {
            mime_type: mime_type.to_string(),
            parser,
            input_buffer: Vec::new(),
            track_buffers: BTreeMap::new(),
            initial_track_counts: None,
            initial_track_ids: Vec::new(),
            append_state: AppendState::WaitingForSegment,
            mode: AppendMode::Segments,
            group_start_timestamp_us: None,
            group_end_timestamp_us: 0,
            timestamp_offset_us: 0,
            append_window_start_us: 0,
            append_window_end_us: i64::MAX,
            append_window_start_secs: 0.0,
            append_window_end_secs: f64::INFINITY,
            generate_timestamps_flag: false,
            first_init_received: false,
            pending_init_for_change_type: false,
            buffer_full_flag: false,
        })
    }

    #[allow(dead_code)]
    pub(crate) fn mode(&self) -> AppendMode {
        self.mode
    }

    pub(crate) fn set_mode(&mut self, mode: AppendMode) {
        self.mode = mode;
        // W3C MSE §3.2 mode setter: if mode === "sequence", set group start timestamp
        // to group end timestamp.
        if mode == AppendMode::Sequence {
            self.group_start_timestamp_us = Some(self.group_end_timestamp_us);
        }
    }

    pub(crate) fn is_parsing_media_segment(&self) -> bool {
        self.append_state == AppendState::ParsingMediaSegment
    }

    pub(crate) fn timestamp_offset_secs(&self) -> f64 {
        us_to_secs(self.timestamp_offset_us)
    }

    pub(crate) fn set_timestamp_offset_secs(&mut self, secs: f64) {
        self.timestamp_offset_us = secs_to_us(secs);
        if self.mode == AppendMode::Sequence {
            self.group_start_timestamp_us = Some(self.timestamp_offset_us);
        }
    }

    pub(crate) fn set_append_window_start_secs(&mut self, secs: f64) {
        self.append_window_start_secs = secs.max(0.0);
        self.append_window_start_us = secs_to_us(self.append_window_start_secs);
    }

    pub(crate) fn set_append_window_end_secs(&mut self, secs: f64) {
        self.append_window_end_secs = secs;
        self.append_window_end_us = if secs.is_infinite() && secs.is_sign_positive() {
            i64::MAX
        } else {
            secs_to_us(secs)
        };
    }

    #[allow(dead_code)]
    pub(crate) fn is_buffer_full(&self) -> bool {
        self.buffer_full_flag
    }

    #[allow(dead_code)]
    pub(crate) fn first_init_received(&self) -> bool {
        self.first_init_received
    }

    pub(crate) fn total_buffered_bytes(&self) -> usize {
        self.track_buffers
            .values()
            .map(|tb| tb.demuxer.total_bytes())
            .sum()
    }

    pub(crate) fn capacity_in_bytes(&self) -> usize {
        if self.track_buffers.is_empty() {
            return if self.mime_type.to_ascii_lowercase().starts_with("audio/") {
                AUDIO_TRACK_CAPACITY_BYTES
            } else {
                VIDEO_TRACK_CAPACITY_BYTES
            };
        }
        self.track_buffers
            .values()
            .map(|tb| match tb.demuxer.track_type() {
                TrackType::Audio => AUDIO_TRACK_CAPACITY_BYTES,
                TrackType::Video => VIDEO_TRACK_CAPACITY_BYTES,
                TrackType::Text => TEXT_TRACK_CAPACITY_BYTES,
            })
            .sum()
    }

    pub(crate) fn track_demuxers(&self) -> Vec<TrackBufferDemuxer> {
        self.track_buffers
            .values()
            .map(|tb| tb.demuxer.clone())
            .collect()
    }

    pub(crate) fn set_reached_end_of_stream(&self) {
        for tb in self.track_buffers.values() {
            tb.demuxer.set_reached_end_of_stream();
        }
    }

    pub(crate) fn clear_reached_end_of_stream(&self) {
        for tb in self.track_buffers.values() {
            tb.demuxer.clear_reached_end_of_stream();
        }
    }

    /// Highest starting presentation timestamp across all track buffers (W3C MSE §2.4.6).
    pub(crate) fn highest_buffered_frame_start_us(&self) -> Option<i64> {
        self.track_buffers
            .values()
            .filter_map(|tb| tb.demuxer.highest_frame_start_us())
            .max()
    }

    /// Highest ending presentation timestamp across all track buffers.
    pub(crate) fn highest_buffered_frame_end_us(&self) -> Option<i64> {
        self.track_buffers
            .values()
            .filter_map(|tb| tb.demuxer.highest_frame_end_us())
            .max()
    }

    /// W3C MSE §3.2 `SourceBuffer.buffered` getter: intersection of all
    /// `TrackBuffer` ranges (extending the last range to `highest_end` when
    /// `MediaSource.readyState === "ended"`).
    pub(crate) fn buffered_ranges(&self, media_source_ended: bool) -> TimeRanges {
        if self.track_buffers.is_empty() {
            return TimeRanges::new();
        }
        let highest_end = self
            .track_buffers
            .values()
            .map(|tb| tb.demuxer.track_buffer_ranges().highest_end_us())
            .max()
            .unwrap_or(0);
        if highest_end <= 0 {
            return TimeRanges::new();
        }
        let mut intersection = TimeRanges::new();
        intersection.add_range(0, highest_end);
        for tb in self.track_buffers.values() {
            let mut tr = tb.demuxer.track_buffer_ranges();
            if media_source_ended && !tr.is_empty() {
                tr.extend_last_end_to(highest_end);
            }
            intersection = intersection.intersection(&tr);
            if intersection.is_empty() {
                break;
            }
        }
        intersection
    }

    fn unset_all_track_timestamps(&mut self) {
        for tb in self.track_buffers.values_mut() {
            tb.unset_timestamps();
        }
    }

    fn set_all_need_rap(&mut self, flag: bool) {
        for tb in self.track_buffers.values_mut() {
            tb.need_random_access_point_flag = flag;
        }
    }
}
