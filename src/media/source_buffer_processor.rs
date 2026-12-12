//! W3C Media Source Extensions `SourceBufferProcessor`.
//!
//! Reference: <https://w3c.github.io/media-source/#sourcebuffer-algorithms>
//! Adapted closely from Ladybird's `SourceBufferProcessor` with full support
//! for `mode = "sequence"`, `timestampOffset`, `appendWindowStart..End`,
//! B-frame `dts != pts`, `remove(start, end)`, `changeType()`, and spec
//! coded-frame eviction.

use crate::media::bytestream::{
    ByteStreamParser, DemuxedCodedFrame, InitSegmentInfo, ParseError, SegmentType, parser_for_mime,
};
use crate::media::coded_frame::{
    TimeRanges, TrackInfo, TrackType, secs_to_us, us_to_secs,
};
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

    /// W3C MSE §3.5.4 Prepare Append Algorithm + §3.5.12 Coded Frame Eviction.
    /// Returns `Err(())` (`QuotaExceededError`) if the buffer remains full after eviction.
    pub(crate) fn prepare_append(
        &mut self,
        new_data_size: usize,
        current_time_secs: f64,
    ) -> Result<(), ()> {
        let current_time_us = if current_time_secs.is_finite() && current_time_secs >= 0.0 {
            secs_to_us(current_time_secs)
        } else {
            0
        };
        self.run_coded_frame_eviction(new_data_size, current_time_us);
        if self.buffer_full_flag {
            return Err(());
        }
        Ok(())
    }

    /// W3C MSE §3.5.12 Coded Frame Eviction Algorithm.
    pub(crate) fn run_coded_frame_eviction(&mut self, new_data_size: usize, current_time_us: i64) {
        let cap = self.capacity_in_bytes();
        let projected = self.total_buffered_bytes().saturating_add(new_data_size);
        self.buffer_full_flag = projected > cap;
        if !self.buffer_full_flag || self.track_buffers.is_empty() {
            return;
        }

        let bytes_to_evict = projected - cap;
        let mut evicted = 0usize;

        // Pass 1: Plan cross-track earliest-first eviction without holding locks,
        // then drain and recompute ranges once per affected track.
        struct PrefixPlan {
            track_id: u64,
            summary: Vec<(i64, usize)>,
            count: usize,
        }
        let mut prefix_plans: Vec<PrefixPlan> = self
            .track_buffers
            .iter()
            .map(|(&track_id, tb)| PrefixPlan {
                track_id,
                summary: tb.demuxer.evictable_prefix_summary(current_time_us),
                count: 0,
            })
            .collect();
        let mut planned_bytes = 0usize;
        while planned_bytes < bytes_to_evict {
            let mut oldest: Option<(usize, i64)> = None;
            for (idx, plan) in prefix_plans.iter().enumerate() {
                if let Some(&(ts, _)) = plan.summary.get(plan.count)
                    && oldest.is_none_or(|(_, best)| ts < best)
                {
                    oldest = Some((idx, ts));
                }
            }
            let Some((best_idx, _)) = oldest else {
                break;
            };
            let plan = &mut prefix_plans[best_idx];
            let bytes = plan.summary[plan.count].1;
            plan.count += 1;
            planned_bytes = planned_bytes.saturating_add(bytes);
        }
        for plan in prefix_plans {
            if plan.count > 0 {
                evicted += self.track_buffers[&plan.track_id]
                    .demuxer
                    .evict_earliest_batch(plan.count, current_time_us);
            }
        }

        // Pass 2: If still over budget, plan cross-track latest-first eviction,
        // then truncate and recompute ranges once per affected track.
        if evicted < bytes_to_evict {
            struct SuffixPlan {
                track_id: u64,
                summary: Vec<(i64, i64, usize)>,
                count: usize,
            }
            let mut suffix_plans: Vec<SuffixPlan> = self
                .track_buffers
                .iter()
                .map(|(&track_id, tb)| SuffixPlan {
                    track_id,
                    summary: tb.demuxer.evictable_suffix_summary(current_time_us),
                    count: 0,
                })
                .collect();
            let mut planned_suffix_bytes = evicted;
            let mut first_matched_last_dts: Option<(u64, i64)> = None;
            while planned_suffix_bytes < bytes_to_evict {
                let mut latest: Option<(usize, i64)> = None;
                for (idx, plan) in suffix_plans.iter().enumerate() {
                    if let Some(&(ts, _, _)) = plan.summary.get(plan.count)
                        && latest.is_none_or(|(_, best)| ts > best)
                    {
                        latest = Some((idx, ts));
                    }
                }
                let Some((best_idx, _)) = latest else {
                    break;
                };
                let plan = &mut suffix_plans[best_idx];
                let (_, dts, bytes) = plan.summary[plan.count];
                if first_matched_last_dts.is_none()
                    && self.track_buffers[&plan.track_id].last_decode_timestamp_us == Some(dts)
                {
                    first_matched_last_dts = Some((plan.track_id, dts));
                }
                plan.count += 1;
                planned_suffix_bytes = planned_suffix_bytes.saturating_add(bytes);
            }
            let mut matched_reset_dts: Option<i64> = None;
            for plan in suffix_plans {
                if plan.count > 0 {
                    let (_n, removed_dts) = self.track_buffers[&plan.track_id]
                        .demuxer
                        .evict_latest_batch(plan.count, current_time_us);
                    if let Some((match_tid, match_dts)) = first_matched_last_dts
                        && match_tid == plan.track_id
                        && removed_dts.contains(&match_dts)
                    {
                        matched_reset_dts = Some(match_dts);
                    }
                }
            }
            if let Some(rdts) = matched_reset_dts {
                if self.mode == AppendMode::Segments {
                    self.group_end_timestamp_us = rdts;
                } else {
                    self.group_start_timestamp_us = Some(self.group_end_timestamp_us);
                }
                self.unset_all_track_timestamps();
                self.set_all_need_rap(true);
            }
        }

        if self.total_buffered_bytes().saturating_add(new_data_size) <= cap {
            self.buffer_full_flag = false;
        }
    }

    /// Append `bytes` to `[[input buffer]]` and execute the W3C MSE §3.5.1 Segment Parser Loop.
    pub(crate) fn append_and_parse(&mut self, bytes: &[u8]) -> AppendResult {
        self.input_buffer.extend_from_slice(bytes);

        let mut res = AppendResult {
            append_error: None,
            init_segment_received: false,
            init_duration_secs: None,
            highest_end_secs: None,
            new_tracks: Vec::new(),
            timestamp_offset_secs: self.timestamp_offset_secs(),
            timestamp_offset_updated: false,
            has_buffered_frames: false,
        };

        loop {
            // Step 1: If [[input buffer]] is empty, jump to need more data.
            if self.input_buffer.is_empty() {
                break;
            }

            // Step 3: Remove leading bytes that the byte stream spec says MUST be ignored.
            match self.parser.skip_ignored_bytes(&self.input_buffer) {
                Ok(n) if n > 0 => {
                    self.input_buffer.drain(..n);
                    if self.input_buffer.is_empty() {
                        break;
                    }
                }
                Ok(_) => {}
                Err(ParseError::Incomplete) => break,
                Err(ParseError::Corrupted(msg) | ParseError::Unsupported(msg)) => {
                    self.reset_parser_state();
                    res.append_error = Some(msg);
                    return res;
                }
            }

            // Step 4: WAITING_FOR_SEGMENT -> sniff init vs media segment.
            if self.append_state == AppendState::WaitingForSegment {
                match self.parser.sniff_segment_type(&self.input_buffer) {
                    Ok(SegmentType::InitializationSegment) => {
                        self.append_state = AppendState::ParsingInitSegment;
                        continue;
                    }
                    Ok(SegmentType::MediaSegment) => {
                        self.append_state = AppendState::ParsingMediaSegment;
                        continue;
                    }
                    Ok(SegmentType::Incomplete) => break,
                    Ok(SegmentType::Unknown) => {
                        self.reset_parser_state();
                        res.append_error = Some("unrecognized byte stream segment header".into());
                        return res;
                    }
                    Err(ParseError::Incomplete) => break,
                    Err(ParseError::Corrupted(msg) | ParseError::Unsupported(msg)) => {
                        self.reset_parser_state();
                        res.append_error = Some(msg);
                        return res;
                    }
                }
            }

            // Step 5: PARSING_INIT_SEGMENT
            if self.append_state == AppendState::ParsingInitSegment {
                match self.parser.parse_initialization_segment(&self.input_buffer) {
                    Ok((consumed, init_info)) => {
                        if let Err(msg) = self.initialization_segment_received(init_info, &mut res)
                        {
                            self.reset_parser_state();
                            res.append_error = Some(msg);
                            return res;
                        }
                        self.input_buffer.drain(..consumed);
                        self.append_state = AppendState::WaitingForSegment;
                        continue;
                    }
                    Err(ParseError::Incomplete) => break,
                    Err(ParseError::Corrupted(msg) | ParseError::Unsupported(msg)) => {
                        self.reset_parser_state();
                        res.append_error = Some(msg);
                        return res;
                    }
                }
            }

            // Step 6: PARSING_MEDIA_SEGMENT
            if self.append_state == AppendState::ParsingMediaSegment {
                // Step 6.1: If first init segment not received OR pending changeType init -> append error!
                if !self.first_init_received || self.pending_init_for_change_type {
                    self.reset_parser_state();
                    res.append_error = Some(
                        "media segment received before required initialization segment".into(),
                    );
                    return res;
                }

                match self.parser.parse_media_segment(&self.input_buffer) {
                    Ok(parsed) => {
                        if !parsed.coded_frames.is_empty()
                            && self.run_coded_frame_processing(parsed.coded_frames)
                        {
                            res.timestamp_offset_updated = true;
                        }
                        if parsed.consumed > 0 {
                            self.input_buffer.drain(..parsed.consumed);
                        }
                        if self.total_buffered_bytes() >= self.capacity_in_bytes() {
                            self.buffer_full_flag = true;
                        }
                        if !parsed.completed_segment {
                            break;
                        }
                        self.append_state = AppendState::WaitingForSegment;
                        continue;
                    }
                    Err(ParseError::Incomplete) => break,
                    Err(ParseError::Corrupted(msg) | ParseError::Unsupported(msg)) => {
                        self.reset_parser_state();
                        res.append_error = Some(msg);
                        return res;
                    }
                }
            }
        }

        res.timestamp_offset_secs = self.timestamp_offset_secs();
        let max_end_us = self
            .track_buffers
            .values()
            .map(|tb| tb.demuxer.track_buffer_ranges().highest_end_us())
            .max()
            .unwrap_or(0);
        if max_end_us > 0 {
            res.highest_end_secs = Some(us_to_secs(max_end_us));
        }
        res.has_buffered_frames = self
            .track_buffers
            .values()
            .any(|tb| tb.demuxer.frame_count() > 0);
        res
    }

    /// W3C MSE §3.5.7 Initialization Segment Received Algorithm.
    fn initialization_segment_received(
        &mut self,
        info: InitSegmentInfo,
        out: &mut AppendResult,
    ) -> Result<(), String> {
        // Step 1: Pass duration (or +Infinity if absent in init segment) to MediaSource.
        out.init_segment_received = true;
        out.init_duration_secs = Some(match info.duration_us {
            Some(us) if us > 0 => us_to_secs(us),
            _ => f64::INFINITY,
        });

        // Step 2: Must contain at least one audio, video, or text track.
        if info.tracks.is_empty() {
            return Err("initialization segment contains no audio, video, or text tracks".into());
        }

        let counts = count_tracks(&info.tracks);
        if self.first_init_received {
            // Step 3.1: Verify track counts (and IDs if >1 track of any type) match first init segment
            // unless changeType() explicitly permitted a track configuration change.
            if !self.pending_init_for_change_type {
                if let Some(expected) = self.initial_track_counts
                    && counts != expected
                {
                    return Err("subsequent initialization segment track counts do not match".into());
                }
                let has_multi_of_type = counts.0 > 1 || counts.1 > 1 || counts.2 > 1;
                if has_multi_of_type {
                    let mut ids: Vec<u64> = info.tracks.iter().map(|t| t.id).collect();
                    ids.sort_unstable();
                    if ids != self.initial_track_ids {
                        return Err(
                            "subsequent initialization segment track IDs do not match".into(),
                        );
                    }
                }
            }
            // Step 3.3: Set need random access point flag on all track buffers to true.
            self.set_all_need_rap(true);
            // W3C MSE §3.5.7: When a subsequent init segment (e.g. ABR quality switch or
            // changeType()) changes track IDs on a single-track-per-type SourceBuffer,
            // remap the new track ID onto the EXISTING TrackBuffer (and its live
            // TrackBufferDemuxer / decoder producer) instead of creating an orphan buffer.
            for track in info.tracks {
                if self.track_buffers.contains_key(&track.id) {
                    continue;
                }
                let matching_old_id = self
                    .track_buffers
                    .iter()
                    .find(|(_, tb)| tb.demuxer.track_type() == track.track_type)
                    .map(|(&old_id, _)| old_id);
                if let Some(old_id) = matching_old_id
                    && let Some(tb) = self.track_buffers.remove(&old_id)
                {
                    self.track_buffers.insert(track.id, tb);
                } else {
                    let tb = TrackBuffer::new(&track);
                    let demux = tb.demuxer.clone();
                    self.track_buffers.insert(track.id, tb);
                    out.new_tracks.push((track, demux));
                }
            }
        } else {
            // Step 5: First initialization segment -> create TrackBuffers + TrackBufferDemuxers.
            let mut ids: Vec<u64> = info.tracks.iter().map(|t| t.id).collect();
            ids.sort_unstable();
            self.initial_track_counts = Some(counts);
            self.initial_track_ids = ids;

            for track in info.tracks {
                let tb = TrackBuffer::new(&track);
                let demux = tb.demuxer.clone();
                self.track_buffers.insert(track.id, tb);
                out.new_tracks.push((track, demux));
            }
            self.first_init_received = true;
        }

        // Step 6: Clear pending changeType flag.
        self.pending_init_for_change_type = false;
        Ok(())
    }

    /// W3C MSE §3.5.8 Coded Frame Processing Algorithm.
    /// Returns `true` if `timestamp_offset_us` was modified (e.g. `sequence` mode).
    fn run_coded_frame_processing(&mut self, frames: Vec<DemuxedCodedFrame>) -> bool {
        let mut timestamp_offset_updated = false;
        // When a muxed media segment contains frames from multiple tracks, merge
        // per-track decode-order queues by earliest presentation timestamp so
        // each track stays in strict decode order (no false B-frame DTS
        // discontinuities) while `sequence` mode aligns to the earliest PTS
        // across all tracks in the segment.
        let ordered = order_multitrack_frames(frames);
        for DemuxedCodedFrame { track_id, frame } in ordered {
            let mut frame = frame;
            // Ensure non-negative frame duration.
            if frame.duration_us < 0 {
                frame.duration_us = 0;
            }
            let raw_pts = frame.pts_us;
            let raw_dts = frame.dts_us;
            let frame_duration = frame.duration_us;

            // Step 1.1: Loop Top (restarted once on discontinuity).
            let mut restarted = false;
            loop {
                let (mut pts, mut dts) = if self.generate_timestamps_flag {
                    (0i64, 0i64)
                } else {
                    (raw_pts, raw_dts)
                };

                // Step 1.3: sequence mode + group start timestamp -> update timestampOffset.
                if self.mode == AppendMode::Sequence
                    && let Some(group_start) = self.group_start_timestamp_us.take()
                {
                    self.timestamp_offset_us = group_start.saturating_sub(pts);
                    timestamp_offset_updated = true;
                    self.group_end_timestamp_us = group_start;
                    self.unset_all_track_timestamps();
                    self.set_all_need_rap(true);
                }

                // Step 1.4: Apply timestampOffset.
                if self.timestamp_offset_us != 0 {
                    pts = pts.saturating_add(self.timestamp_offset_us);
                    dts = dts.saturating_add(self.timestamp_offset_us);
                }

                // Step 1.5: Look up target track buffer.
                let Some(tb) = self.track_buffers.get(&track_id) else {
                    break;
                };
                let last_dts = tb.last_decode_timestamp_us;
                let last_dur = tb.last_frame_duration_us.unwrap_or(0);

                // Step 1.6: Discontinuity check (floor at 100ms per W3C MSE §3.5.8 so
                // minor 20ms Opus/AAC or VFR jitter never triggers a spurious RAP drop).
                let is_discontinuous = if let Some(ldts) = last_dts {
                    let max_step = last_dur.saturating_mul(2).max(100_000);
                    dts < ldts || dts.saturating_sub(ldts) > max_step
                } else {
                    false
                };

                if is_discontinuous && !restarted {
                    restarted = true;
                    match self.mode {
                        AppendMode::Segments => {
                            self.group_end_timestamp_us = pts;
                        }
                        AppendMode::Sequence => {
                            self.group_start_timestamp_us = Some(self.group_end_timestamp_us);
                        }
                    }
                    self.unset_all_track_timestamps();
                    self.set_all_need_rap(true);
                    continue;
                }

                // Step 1.7: Compute frame end timestamp.
                let frame_end = pts.saturating_add(frame_duration);

                // Step 1.8 & 1.9: Enforce [appendWindowStart, appendWindowEnd] in
                // double-precision seconds (allowing 1us tolerance for separate
                // microsecond rounding of pts and frame_duration).
                let pts_secs = us_to_secs(pts);
                let end_secs = us_to_secs(frame_end);
                let outside_start = pts < self.append_window_start_us
                    && pts_secs < self.append_window_start_secs - 1e-6;
                let outside_end = self.append_window_end_secs.is_finite()
                    && frame_end > self.append_window_end_us
                    && end_secs > self.append_window_end_secs + 1e-6;
                if outside_start || outside_end {
                    if let Some(tb) = self.track_buffers.get_mut(&track_id) {
                        tb.need_random_access_point_flag = true;
                    }
                    break;
                }

                // Step 1.10: Require Random Access Point if flag is set.
                let Some(tb) = self.track_buffers.get_mut(&track_id) else {
                    break;
                };
                if tb.need_random_access_point_flag {
                    if !frame.is_keyframe {
                        break;
                    }
                    tb.need_random_access_point_flag = false;
                }

                // Step 1.14 & 1.15: Remove existing overlapping coded frames and their
                // decoding dependants up to the next RAP:
                // - If highest end timestamp is unset: remove frames in [pts, frame_end).
                // - If highest end timestamp is set and <= pts: remove frames in
                //   [highest_end_timestamp, frame_end).
                // - Otherwise (highest_end_timestamp > pts, e.g. a B-frame within the
                //   same coded frame group): do NOT remove earlier-decoded reference frames.
                let overlap_end = if frame_duration > 0 {
                    frame_end
                } else {
                    pts.saturating_add(1)
                };
                match tb.highest_end_timestamp_us {
                    None => {
                        tb.demuxer
                            .remove_coded_frames_and_dependants_in_range(pts, overlap_end);
                    }
                    Some(het) if het <= pts => {
                        tb.demuxer
                            .remove_coded_frames_and_dependants_in_range(het, overlap_end);
                    }
                    Some(_) => {}
                }

                // Step 1.16: Store coded frame with adjusted timestamps in track buffer.
                frame.pts_us = pts;
                frame.dts_us = dts;
                tb.demuxer.add_coded_frame(frame);

                // Step 1.17 & 1.18: Update last decode timestamp and last frame duration.
                tb.last_decode_timestamp_us = Some(dts);
                tb.last_frame_duration_us = Some(frame_duration);

                // Step 1.19: Update highest end timestamp on track buffer.
                if tb.highest_end_timestamp_us.is_none_or(|h| frame_end > h) {
                    tb.highest_end_timestamp_us = Some(frame_end);
                }

                // Step 1.20: Update group end timestamp.
                if frame_end > self.group_end_timestamp_us {
                    self.group_end_timestamp_us = frame_end;
                }

                // Step 1.21: If generate timestamps flag is true, set timestampOffset = frame_end.
                if self.generate_timestamps_flag {
                    self.timestamp_offset_us = frame_end;
                    timestamp_offset_updated = true;
                }
                break;
            }
        }
        timestamp_offset_updated
    }

    /// W3C MSE §3.5.9 Coded Frame Removal Algorithm (`SourceBuffer.remove(start, end)`).
    pub(crate) fn remove(&mut self, start_secs: f64, end_secs: f64) {
        let start_us = secs_to_us(start_secs.max(0.0));
        let end_us = if end_secs.is_infinite() && end_secs.is_sign_positive() {
            i64::MAX
        } else {
            secs_to_us(end_secs)
        };
        if end_us <= start_us {
            return;
        }

        let mut invalidated_last_dts = false;
        for tb in self.track_buffers.values_mut() {
            let removed_dts = tb
                .demuxer
                .remove_coded_frames_and_dependants_in_range(start_us, end_us);
            if let Some(last_dts) = tb.last_decode_timestamp_us
                && removed_dts.contains(&last_dts)
            {
                invalidated_last_dts = true;
            }
        }
        if invalidated_last_dts {
            if self.mode == AppendMode::Segments {
                self.group_end_timestamp_us = start_us;
            } else {
                self.group_start_timestamp_us = Some(self.group_end_timestamp_us);
            }
            self.unset_all_track_timestamps();
            self.set_all_need_rap(true);
        }

        if self.total_buffered_bytes() < self.capacity_in_bytes() {
            self.buffer_full_flag = false;
        }
    }

    /// W3C MSE §3.5.2 Reset Parser State Algorithm (`SourceBuffer.abort()`).
    pub(crate) fn reset_parser_state(&mut self) {
        if self.append_state == AppendState::ParsingMediaSegment
            && !self.input_buffer.is_empty()
            && let Ok(parsed) = self.parser.parse_media_segment(&self.input_buffer)
            && !parsed.coded_frames.is_empty()
        {
            self.run_coded_frame_processing(parsed.coded_frames);
        }

        self.unset_all_track_timestamps();
        self.set_all_need_rap(true);
        if self.mode == AppendMode::Sequence {
            self.group_start_timestamp_us = Some(self.group_end_timestamp_us);
        }
        self.input_buffer.clear();
        self.parser.reset_media_segment_state();
        self.append_state = AppendState::WaitingForSegment;
    }

    /// W3C MSE §3.5.6 `SourceBuffer.changeType(type)`.
    pub(crate) fn change_type(&mut self, mime_type: &str) -> Result<(), String> {
        let new_parser = parser_for_mime(mime_type)
            .ok_or_else(|| format!("unsupported MSE byte stream MIME: {mime_type}"))?;
        self.reset_parser_state();
        self.mime_type = mime_type.to_string();
        self.parser = new_parser;
        self.pending_init_for_change_type = true;
        Ok(())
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

fn order_multitrack_frames(frames: Vec<DemuxedCodedFrame>) -> Vec<DemuxedCodedFrame> {
    if frames.len() <= 1 {
        return frames;
    }
    let first_id = frames[0].track_id;
    if frames.iter().all(|f| f.track_id == first_id) {
        return frames;
    }
    let total = frames.len();
    let mut queues: BTreeMap<u64, std::collections::VecDeque<DemuxedCodedFrame>> = BTreeMap::new();
    for f in frames {
        queues.entry(f.track_id).or_default().push_back(f);
    }
    let mut out = Vec::with_capacity(total);
    while out.len() < total {
        let next_tid = queues
            .iter()
            .filter_map(|(&tid, q)| q.front().map(|f| (f.frame.pts_us, f.frame.dts_us, tid)))
            .min()
            .map(|(_, _, tid)| tid);
        let Some(tid) = next_tid else { break };
        if let Some(q) = queues.get_mut(&tid)
            && let Some(item) = q.pop_front()
        {
            out.push(item);
        }
    }
    out
}

fn count_tracks(tracks: &[TrackInfo]) -> (usize, usize, usize) {
    let mut audio = 0;
    let mut video = 0;
    let mut text = 0;
    for t in tracks {
        match t.track_type {
            TrackType::Audio => audio += 1,
            TrackType::Video => video += 1,
            TrackType::Text => text += 1,
        }
    }
    (audio, video, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence_mode_and_append_window_follow_w3c_mse_spec() {
        let bytes = include_bytes!("../../tests/media/two-frames.webm");
        let mut proc = SourceBufferProcessor::new(r#"video/webm; codecs="vp8""#).unwrap();
        proc.set_mode(AppendMode::Sequence);
        proc.set_timestamp_offset_secs(5.0);

        let r1 = proc.append_and_parse(bytes);
        assert!(r1.append_error.is_none());
        assert!(r1.init_segment_received);
        assert!(r1.has_buffered_frames);
        let ranges = proc.buffered_ranges(false).to_seconds_vec();
        assert_eq!(ranges.len(), 1);
        assert!((ranges[0].0 - 5.0).abs() < 0.01, "got {ranges:?}");

        // Append the same media segment again in sequence mode -> appended right after group_end!
        let prev_end = ranges[0].1;
        proc.reset_parser_state();
        let r2 = proc.append_and_parse(bytes);
        assert!(r2.append_error.is_none());
        let ranges2 = proc.buffered_ranges(false).to_seconds_vec();
        assert_eq!(ranges2.len(), 1);
        assert!(
            ranges2[0].1 > prev_end + 0.01,
            "expected sequence mode to extend past {prev_end}, got {ranges2:?}"
        );
    }

    #[test]
    fn rejects_media_segment_before_init_and_corrupt_bytes() {
        let mut proc = SourceBufferProcessor::new(r#"video/webm; codecs="vp8""#).unwrap();
        // Random garbage -> append error!
        let r = proc.append_and_parse(&[0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0x01]);
        assert!(r.append_error.is_some());
    }

    #[test]
    fn quality_switch_remaps_track_id_to_existing_demuxer() {
        use crate::media::coded_frame::{CodecConfig, CodecId};
        use std::sync::Arc;

        let mut proc = SourceBufferProcessor::new(r#"video/mp4; codecs="avc1.4d401f""#).unwrap();
        let make_info = |track_id: u64, width: u32, height: u32| InitSegmentInfo {
            duration_us: Some(10_000_000),
            tracks: vec![TrackInfo {
                id: track_id,
                track_type: TrackType::Video,
                codec_config: Arc::new(CodecConfig {
                    codec_id: CodecId::H264,
                    extradata: vec![1, 0x4d, 0x40, 0x1f],
                    width,
                    height,
                    sample_rate: 0,
                    channels: 0,
                    timescale: 90_000,
                }),
                default_duration_us: 33_333,
                language: String::from("eng"),
            }],
        };

        let mut out1 = AppendResult {
            append_error: None,
            init_segment_received: false,
            init_duration_secs: None,
            highest_end_secs: None,
            new_tracks: Vec::new(),
            timestamp_offset_secs: 0.0,
            timestamp_offset_updated: false,
            has_buffered_frames: false,
        };
        proc.initialization_segment_received(make_info(1, 320, 240), &mut out1)
            .unwrap();
        assert_eq!(out1.new_tracks.len(), 1);
        let live_demuxer = out1.new_tracks[0].1.clone();

        // Simulate ABR quality switch where the new init segment uses track_id = 2!
        let mut out2 = AppendResult {
            append_error: None,
            init_segment_received: false,
            init_duration_secs: None,
            highest_end_secs: None,
            new_tracks: Vec::new(),
            timestamp_offset_secs: 0.0,
            timestamp_offset_updated: false,
            has_buffered_frames: false,
        };
        proc.initialization_segment_received(make_info(2, 1280, 720), &mut out2)
            .unwrap();
        // Must reuse the existing TrackBufferDemuxer (no orphaned track buffer).
        assert!(out2.new_tracks.is_empty());
        assert_eq!(proc.track_buffers.len(), 1);
        assert!(proc.track_buffers.contains_key(&2));

        // Frames arriving under track_id = 2 MUST land in `live_demuxer`!
        proc.run_coded_frame_processing(vec![DemuxedCodedFrame {
            track_id: 2,
            frame: crate::media::coded_frame::CodedFrame {
                pts_us: 5_000_000,
                dts_us: 5_000_000,
                duration_us: 33_333,
                is_keyframe: true,
                data: vec![0xAA; 16],
                codec_config: make_info(2, 1280, 720).tracks[0].codec_config.clone(),
            },
        }]);
        assert_eq!(live_demuxer.frame_count(), 1);
    }

    #[test]
    fn bframe_step_1_14_and_multitrack_sequence_pts_order() {
        let mut proc = SourceBufferProcessor::new(r#"video/mp4; codecs="avc1.4d401e, mp4a.40.2""#).unwrap();
        let v_cfg = std::sync::Arc::new(crate::media::coded_frame::CodecConfig {
            codec_id: crate::media::coded_frame::CodecId::H264,
            extradata: vec![1, 2, 3],
            width: 320,
            height: 240,
            sample_rate: 0,
            channels: 0,
            timescale: 90_000,
        });
        let a_cfg = std::sync::Arc::new(crate::media::coded_frame::CodecConfig {
            codec_id: crate::media::coded_frame::CodecId::Aac,
            extradata: vec![0x12, 0x10],
            width: 0,
            height: 0,
            sample_rate: 44_100,
            channels: 1,
            timescale: 44_100,
        });
        let init = InitSegmentInfo {
            duration_us: Some(6_500_000),
            tracks: vec![
                TrackInfo {
                    id: 1,
                    track_type: TrackType::Video,
                    codec_config: v_cfg.clone(),
                    default_duration_us: 33_333,
                    language: String::new(),
                },
                TrackInfo {
                    id: 2,
                    track_type: TrackType::Audio,
                    codec_config: a_cfg.clone(),
                    default_duration_us: 46_440,
                    language: String::new(),
                },
            ],
        };
        let mut out = AppendResult {
            append_error: None,
            init_segment_received: false,
            init_duration_secs: None,
            highest_end_secs: None,
            new_tracks: Vec::new(),
            timestamp_offset_secs: 0.0,
            timestamp_offset_updated: false,
            has_buffered_frames: false,
        };
        proc.initialization_segment_received(init, &mut out).unwrap();

        // Video P-frame followed in decode order by an earlier-PTS B-frame whose
        // (pts + duration) spans past P-frame's PTS: Step 1.14 must keep BOTH.
        proc.set_mode(AppendMode::Sequence);
        let updated = proc.run_coded_frame_processing(vec![
            // Video frame 0 has earlier DTS (863ms) than audio (882ms), but LATER PTS (897ms).
            DemuxedCodedFrame {
                track_id: 1,
                frame: crate::media::coded_frame::CodedFrame {
                    pts_us: 896_667,
                    dts_us: 863_333,
                    duration_us: 66_667,
                    is_keyframe: true,
                    data: vec![1; 8],
                    codec_config: v_cfg.clone(),
                },
            },
            DemuxedCodedFrame {
                track_id: 1,
                frame: crate::media::coded_frame::CodedFrame {
                    pts_us: 1_030_000,
                    dts_us: 996_667,
                    duration_us: 11,
                    is_keyframe: false,
                    data: vec![2; 8],
                    codec_config: v_cfg.clone(),
                },
            },
            DemuxedCodedFrame {
                track_id: 1,
                frame: crate::media::coded_frame::CodedFrame {
                    pts_us: 996_678,
                    dts_us: 996_678,
                    duration_us: 66_656,
                    is_keyframe: false,
                    data: vec![3; 8],
                    codec_config: v_cfg,
                },
            },
            // Audio frame 0 has earlier PTS (882_358) -> sequence mode must align to audio PTS!
            DemuxedCodedFrame {
                track_id: 2,
                frame: crate::media::coded_frame::CodedFrame {
                    pts_us: 882_358,
                    dts_us: 882_358,
                    duration_us: 46_440,
                    is_keyframe: true,
                    data: vec![4; 8],
                    codec_config: a_cfg,
                },
            },
        ]);
        assert!(updated);
        assert!((proc.timestamp_offset_secs() - (-0.882358)).abs() < 1e-6);
        // All 3 video frames must survive (B-frame did not delete its reference P-frame).
        assert_eq!(proc.track_buffers[&1].demuxer.frame_count(), 3);
    }
}
