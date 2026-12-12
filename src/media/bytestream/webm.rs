//! W3C WebM Byte Stream Format parser (`video/webm`, `audio/webm`).
//!
//! Reference: <https://w3c.github.io/mse-byte-stream-format-webm/>
//! Adapted closely from Ladybird's `WebMByteStreamParser`.
//!
//! Strictly validates EBML Header -> Segment -> Segment Info before Tracks (no
//! duplicates), enforces Cluster Timecode before any SimpleBlock/BlockGroup,
//! decodes Matroska Xiph/Fixed/EBML lacing, and supports streaming partial
//! Clusters across multiple `appendBuffer()` calls.

use super::{
    ByteStreamParser, DemuxedCodedFrame, InitSegmentInfo, MediaSegmentParseResult, ParseError,
    SegmentType,
};
use crate::media::coded_frame::{CodecConfig, CodecId, CodedFrame, TrackInfo, TrackType};
use std::collections::BTreeMap;
use std::sync::Arc;

// EBML / Matroska / WebM element IDs
const EBML_ID: u32 = 0x1A45_DFA3;
const SEGMENT_ID: u32 = 0x1853_8067;
const INFO_ID: u32 = 0x1549_A966;
const TIMECODE_SCALE_ID: u32 = 0x2A_D7B1;
const DURATION_ID: u32 = 0x4489;
const TRACKS_ID: u32 = 0x1654_AE6B;
const TRACK_ENTRY_ID: u32 = 0xAE;
const TRACK_NUMBER_ID: u32 = 0xD7;
const TRACK_TYPE_ID: u32 = 0x83;
const DEFAULT_DURATION_ID: u32 = 0x23_E383;
const LANGUAGE_ID: u32 = 0x22_B59C;
const CODEC_ID_ID: u32 = 0x86;
const CODEC_PRIVATE_ID: u32 = 0x63A2;
const VIDEO_ID: u32 = 0xE0;
const PIXEL_WIDTH_ID: u32 = 0xB0;
const PIXEL_HEIGHT_ID: u32 = 0xBA;
const AUDIO_ID: u32 = 0xE1;
const SAMPLING_FREQ_ID: u32 = 0xB5;
const CHANNELS_ID: u32 = 0x9F;

const CLUSTER_ID: u32 = 0x1F43_B675;
const CLUSTER_TIMECODE_ID: u32 = 0xE7;
const SIMPLE_BLOCK_ID: u32 = 0xA3;
const BLOCK_GROUP_ID: u32 = 0xA0;
const BLOCK_ID: u32 = 0xA1;
const BLOCK_DURATION_ID: u32 = 0x9B;
const REFERENCE_BLOCK_ID: u32 = 0xFB;

const CUES_ID: u32 = 0x1C53_BB6B;
const CHAPTERS_ID: u32 = 0x1043_A770;
const TAGS_ID: u32 = 0x1254_C367;
const SEEKHEAD_ID: u32 = 0x114D_9B74;
const ATTACHMENTS_ID: u32 = 0x1941_A469;
const VOID_ID: u32 = 0xEC;
const CRC32_ID: u32 = 0xBF;

#[derive(Clone)]
struct WebmTrackState {
    track_number: u64,
    track_type: TrackType,
    default_duration_ns: u64,
    language: String,
    codec_config: Arc<CodecConfig>,
}

struct ActiveCluster {
    /// Cluster base timestamp in microseconds.
    base_time_us: i64,
    /// Remaining bytes inside this Cluster if its EBML size was finite (`None` = unknown size).
    remaining_bytes: Option<usize>,
}

#[derive(Default)]
pub(crate) struct WebMByteStreamParser {
    timestamp_scale_ns: u64,
    has_init: bool,
    cluster_seen: bool,
    tracks: BTreeMap<u64, WebmTrackState>,
    active_cluster: Option<ActiveCluster>,
}

impl ByteStreamParser for WebMByteStreamParser {
    fn skip_ignored_bytes(&mut self, buf: &[u8]) -> Result<usize, ParseError> {
        let mut offset = 0usize;
        if !self.has_init || !self.cluster_seen {
            // W3C WebM Byte Stream Format §3: accept and ignore any elements other
            // than an EBML Header or Cluster before/between/after Info & Tracks.
            while offset < buf.len() {
                let (id, after_id) = match read_ebml_id(buf, offset) {
                    EbmlRead::Ok(v) => v,
                    EbmlRead::Incomplete => break,
                    EbmlRead::Invalid(msg) => return Err(ParseError::Corrupted(msg)),
                };
                if id == EBML_ID || id == CLUSTER_ID {
                    break;
                }
                let (size_opt, payload_start) = match read_ebml_size(buf, after_id) {
                    EbmlRead::Ok(v) => v,
                    EbmlRead::Incomplete => break,
                    EbmlRead::Invalid(msg) => return Err(ParseError::Corrupted(msg)),
                };
                let Some(sz) = size_opt else {
                    break;
                };
                let end = payload_start
                    .checked_add(sz)
                    .ok_or_else(|| ParseError::Corrupted("EBML element size overflow".into()))?;
                if end > buf.len() {
                    break;
                }
                offset = end;
            }
        } else if self.active_cluster.is_none() {
            // W3C WebM Byte Stream Format §4: accept and ignore Cues, Chapters, Void after Cluster.
            while offset < buf.len() {
                let (id, after_id) = match read_ebml_id(buf, offset) {
                    EbmlRead::Ok(v) => v,
                    EbmlRead::Incomplete => break,
                    EbmlRead::Invalid(msg) => return Err(ParseError::Corrupted(msg)),
                };
                if !matches!(
                    id,
                    CUES_ID
                        | CHAPTERS_ID
                        | TAGS_ID
                        | SEEKHEAD_ID
                        | ATTACHMENTS_ID
                        | VOID_ID
                        | CRC32_ID
                ) {
                    break;
                }
                let (size_opt, payload_start) = match read_ebml_size(buf, after_id) {
                    EbmlRead::Ok(v) => v,
                    EbmlRead::Incomplete => break,
                    EbmlRead::Invalid(msg) => return Err(ParseError::Corrupted(msg)),
                };
                let Some(sz) = size_opt else {
                    break;
                };
                let end = payload_start
                    .checked_add(sz)
                    .ok_or_else(|| ParseError::Corrupted("EBML element size overflow".into()))?;
                if end > buf.len() {
                    break;
                }
                offset = end;
            }
        }
        Ok(offset)
    }

    fn sniff_segment_type(&self, buf: &[u8]) -> Result<SegmentType, ParseError> {
        match read_ebml_id(buf, 0) {
            EbmlRead::Incomplete => Ok(SegmentType::Incomplete),
            EbmlRead::Invalid(msg) => Err(ParseError::Corrupted(msg)),
            EbmlRead::Ok((EBML_ID, _)) => Ok(SegmentType::InitializationSegment),
            EbmlRead::Ok((CLUSTER_ID, _)) => Ok(SegmentType::MediaSegment),
            // If `skip_ignored_bytes` left an ignorable top-level element in the
            // buffer, it is incomplete across appendBuffer() chunks — wait for
            // more bytes rather than raising a spurious Append Error.
            EbmlRead::Ok((
                CUES_ID
                | CHAPTERS_ID
                | TAGS_ID
                | SEEKHEAD_ID
                | ATTACHMENTS_ID
                | VOID_ID
                | CRC32_ID,
                _,
            )) => Ok(SegmentType::Incomplete),
            EbmlRead::Ok(_) => Ok(SegmentType::Unknown),
        }
    }

    fn parse_initialization_segment(
        &mut self,
        buf: &[u8],
    ) -> Result<(usize, InitSegmentInfo), ParseError> {
        let mut pos = 0usize;

        // 1. Must start with EBML Header element.
        let (ebml_id, after_ebml_id) = require_ebml_id(buf, pos)?;
        if ebml_id != EBML_ID {
            return Err(ParseError::Corrupted(
                "WebM initialization segment must start with EBML header".into(),
            ));
        }
        let (ebml_size_opt, ebml_payload_start) = require_ebml_size(buf, after_ebml_id)?;
        let ebml_size = ebml_size_opt.ok_or_else(|| {
            ParseError::Corrupted("WebM EBML header cannot have unknown size".into())
        })?;
        let ebml_end = ebml_payload_start
            .checked_add(ebml_size)
            .ok_or_else(|| ParseError::Corrupted("EBML header size overflow".into()))?;
        if ebml_end > buf.len() {
            return Err(ParseError::Incomplete);
        }
        pos = ebml_end;

        // 2. Followed by Segment header.
        let (seg_id, after_seg_id) = require_ebml_id(buf, pos)?;
        if seg_id != SEGMENT_ID {
            return Err(ParseError::Corrupted(
                "WebM initialization segment expected Segment after EBML header".into(),
            ));
        }
        let (seg_size_opt, seg_payload_start) = require_ebml_size(buf, after_seg_id)?;
        pos = seg_payload_start;

        // 3. Segment Info MUST appear before Tracks, with no duplicates.
        let mut found_info = false;
        let mut found_tracks = false;
        let mut timestamp_scale_ns: u64 = 1_000_000;
        let mut duration_us: Option<i64> = None;
        let mut parsed_tracks: BTreeMap<u64, WebmTrackState> = BTreeMap::new();

        while !found_info || !found_tracks {
            if pos >= buf.len() {
                return Err(ParseError::Incomplete);
            }
            let elem_start = pos;
            let (child_id, after_id) = require_ebml_id(buf, pos)?;
            if child_id == EBML_ID || child_id == CLUSTER_ID {
                pos = elem_start;
                break;
            }
            let (child_size_opt, payload_start) = require_ebml_size(buf, after_id)?;
            let child_size = child_size_opt.ok_or_else(|| {
                ParseError::Corrupted("unknown-size element inside WebM init segment".into())
            })?;
            let child_end = payload_start
                .checked_add(child_size)
                .ok_or_else(|| ParseError::Corrupted("EBML child size overflow".into()))?;
            if child_end > buf.len() {
                return Err(ParseError::Incomplete);
            }
            let payload = &buf[payload_start..child_end];

            match child_id {
                INFO_ID => {
                    if found_info {
                        return Err(ParseError::Corrupted(
                            "duplicate Segment Info element in WebM init segment".into(),
                        ));
                    }
                    let (scale, dur) = parse_segment_info(payload)?;
                    timestamp_scale_ns = scale;
                    duration_us = dur;
                    found_info = true;
                }
                TRACKS_ID => {
                    if !found_info {
                        return Err(ParseError::Corrupted(
                            "WebM Tracks element appeared before Segment Info".into(),
                        ));
                    }
                    if found_tracks {
                        return Err(ParseError::Corrupted(
                            "duplicate Tracks element in WebM init segment".into(),
                        ));
                    }
                    parse_tracks(payload, &mut parsed_tracks)?;
                    found_tracks = true;
                }
                _ => {
                    // W3C WebM §3: ignore other elements before/between/after Info and Tracks.
                }
            }
            pos = child_end;
        }

        if let Some(seg_size) = seg_size_opt
            && pos > seg_payload_start.saturating_add(seg_size)
        {
            return Err(ParseError::Corrupted(
                "WebM Segment size smaller than its required Info and Tracks elements".into(),
            ));
        }
        if !found_info {
            return Err(ParseError::Corrupted(
                "WebM initialization segment missing Segment Info element".into(),
            ));
        }
        if !found_tracks {
            return Err(ParseError::Corrupted(
                "WebM initialization segment missing Tracks element".into(),
            ));
        }
        if parsed_tracks.is_empty() {
            return Err(ParseError::Corrupted(
                "WebM initialization segment has no supported tracks".into(),
            ));
        }

        let track_infos: Vec<TrackInfo> = parsed_tracks
            .values()
            .map(|t| TrackInfo {
                id: t.track_number,
                track_type: t.track_type,
                codec_config: Arc::clone(&t.codec_config),
                default_duration_us: (t.default_duration_ns / 1000) as i64,
                language: t.language.clone(),
            })
            .collect();

        self.timestamp_scale_ns = timestamp_scale_ns;
        self.tracks = parsed_tracks;
        self.has_init = true;
        self.cluster_seen = false;
        self.active_cluster = None;

        Ok((
            pos,
            InitSegmentInfo {
                duration_us,
                tracks: track_infos,
            },
        ))
    }

    fn parse_media_segment(&mut self, buf: &[u8]) -> Result<MediaSegmentParseResult, ParseError> {
        let mut pos = 0usize;
        let mut out = MediaSegmentParseResult::default();

        // Start a new Cluster if we aren't currently inside one.
        if self.active_cluster.is_none() {
            let (id, after_id) = match read_ebml_id(buf, pos) {
                EbmlRead::Ok(v) => v,
                EbmlRead::Incomplete => return Ok(out),
                EbmlRead::Invalid(msg) => return Err(ParseError::Corrupted(msg)),
            };
            if id != CLUSTER_ID {
                return Err(ParseError::Corrupted(
                    "WebM media segment must begin with a Cluster element".into(),
                ));
            }
            let (cluster_size_opt, cluster_body_start) = match read_ebml_size(buf, after_id) {
                EbmlRead::Ok(v) => v,
                EbmlRead::Incomplete => return Ok(out),
                EbmlRead::Invalid(msg) => return Err(ParseError::Corrupted(msg)),
            };

            // W3C WebM §4: Timecode (0xE7) MUST appear before any Block or SimpleBlock.
            let (first_child_id, after_tc_id) = match read_ebml_id(buf, cluster_body_start) {
                EbmlRead::Ok(v) => v,
                EbmlRead::Incomplete => return Ok(out),
                EbmlRead::Invalid(msg) => return Err(ParseError::Corrupted(msg)),
            };
            if first_child_id != CLUSTER_TIMECODE_ID {
                return Err(ParseError::Corrupted(
                    "WebM Cluster must begin with a Timecode element".into(),
                ));
            }
            let (tc_size_opt, tc_payload_start) = match read_ebml_size(buf, after_tc_id) {
                EbmlRead::Ok(v) => v,
                EbmlRead::Incomplete => return Ok(out),
                EbmlRead::Invalid(msg) => return Err(ParseError::Corrupted(msg)),
            };
            let tc_size = tc_size_opt.ok_or_else(|| {
                ParseError::Corrupted("WebM Cluster Timecode cannot have unknown size".into())
            })?;
            let tc_end = tc_payload_start
                .checked_add(tc_size)
                .ok_or_else(|| ParseError::Corrupted("Timecode size overflow".into()))?;
            if tc_end > buf.len() {
                return Ok(out);
            }
            let tc_ticks = read_ebml_uint(&buf[tc_payload_start..tc_end])
                .ok_or_else(|| ParseError::Corrupted("invalid Cluster Timecode integer".into()))?;
            let base_time_us = ticks_to_us(tc_ticks as i64, self.timestamp_scale_ns);

            let header_consumed = tc_end - cluster_body_start;
            let remaining_bytes = match cluster_size_opt {
                Some(total) => {
                    if header_consumed > total {
                        return Err(ParseError::Corrupted(
                            "WebM Cluster Timecode exceeds Cluster size".into(),
                        ));
                    }
                    Some(total - header_consumed)
                }
                None => None,
            };

            pos = tc_end;
            self.cluster_seen = true;
            self.active_cluster = Some(ActiveCluster {
                base_time_us,
                remaining_bytes,
            });
        }

        // Parse complete SimpleBlock / BlockGroup elements inside the active Cluster.
        let mut completed = false;
        while let Some(cluster) = self.active_cluster.as_mut() {
            if cluster.remaining_bytes == Some(0) {
                completed = true;
                self.active_cluster = None;
                break;
            }
            if pos >= buf.len() {
                break;
            }
            let elem_start = pos;
            let (child_id, after_id) = match read_ebml_id(buf, pos) {
                EbmlRead::Ok(v) => v,
                EbmlRead::Incomplete => break,
                EbmlRead::Invalid(msg) => return Err(ParseError::Corrupted(msg)),
            };

            // For unknown-size Clusters, a top-level element signals end of this Cluster.
            if cluster.remaining_bytes.is_none()
                && matches!(
                    child_id,
                    EBML_ID | SEGMENT_ID | CLUSTER_ID | CUES_ID | CHAPTERS_ID | INFO_ID | TRACKS_ID
                )
            {
                completed = true;
                self.active_cluster = None;
                pos = elem_start;
                break;
            }

            let (size_opt, payload_start) = match read_ebml_size(buf, after_id) {
                EbmlRead::Ok(v) => v,
                EbmlRead::Incomplete => break,
                EbmlRead::Invalid(msg) => return Err(ParseError::Corrupted(msg)),
            };
            let Some(sz) = size_opt else {
                return Err(ParseError::Corrupted(
                    "unknown-size element inside WebM Cluster".into(),
                ));
            };
            let elem_end = payload_start
                .checked_add(sz)
                .ok_or_else(|| ParseError::Corrupted("Cluster child size overflow".into()))?;
            if elem_end > buf.len() {
                break;
            }

            let elem_total = elem_end - elem_start;
            if let Some(rem) = cluster.remaining_bytes.as_mut() {
                if elem_total > *rem {
                    return Err(ParseError::Corrupted(
                        "WebM Cluster child exceeds Cluster boundary".into(),
                    ));
                }
                *rem -= elem_total;
            }

            let base_time_us = cluster.base_time_us;
            let payload = &buf[payload_start..elem_end];
            match child_id {
                SIMPLE_BLOCK_ID => {
                    parse_block(
                        payload,
                        true,
                        None,
                        false,
                        base_time_us,
                        self.timestamp_scale_ns,
                        &self.tracks,
                        &mut out.coded_frames,
                    )?;
                }
                BLOCK_GROUP_ID => {
                    parse_block_group(
                        payload,
                        base_time_us,
                        self.timestamp_scale_ns,
                        &self.tracks,
                        &mut out.coded_frames,
                    )?;
                }
                _ => {
                    // Ignore Position, PrevSize, SilentTracks, Void, etc.
                }
            }

            pos = elem_end;
            if self
                .active_cluster
                .as_ref()
                .is_some_and(|c| c.remaining_bytes == Some(0))
            {
                completed = true;
                self.active_cluster = None;
                break;
            }
        }

        // Fill in duration for any frame whose container omitted BlockDuration and
        // DefaultDuration, using the delta to the next frame on the same track.
        fill_inferred_durations(&mut out.coded_frames);

        out.consumed = pos;
        out.completed_segment = completed;
        Ok(out)
    }

    fn reset_media_segment_state(&mut self) {
        self.active_cluster = None;
    }
}

// ---------------------------------------------------------------------------
// EBML primitives & WebM element parsers
// ---------------------------------------------------------------------------

enum EbmlRead<T> {
    Ok(T),
    Incomplete,
    Invalid(String),
}

fn read_ebml_id(bytes: &[u8], offset: usize) -> EbmlRead<(u32, usize)> {
    let Some(&first) = bytes.get(offset) else {
        return EbmlRead::Incomplete;
    };
    if first == 0 {
        return EbmlRead::Invalid("EBML element ID cannot have leading 0x00".into());
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 4 {
        return EbmlRead::Invalid("EBML element ID exceeds 4 bytes".into());
    }
    if offset + len > bytes.len() {
        return EbmlRead::Incomplete;
    }
    let mut id = 0u32;
    for i in 0..len {
        id = (id << 8) | bytes[offset + i] as u32;
    }
    EbmlRead::Ok((id, offset + len))
}

fn read_ebml_size(bytes: &[u8], offset: usize) -> EbmlRead<(Option<usize>, usize)> {
    let Some(&first) = bytes.get(offset) else {
        return EbmlRead::Incomplete;
    };
    if first == 0 {
        return EbmlRead::Invalid("EBML VINT size cannot be 0x00".into());
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return EbmlRead::Invalid("EBML VINT exceeds 8 bytes".into());
    }
    if offset + len > bytes.len() {
        return EbmlRead::Incomplete;
    }
    let mask = if len == 8 { 0 } else { (1u8 << (8 - len)) - 1 };
    let mut val = (first & mask) as u64;
    let mut all_ones = (first & mask) == mask;
    for i in 1..len {
        let b = bytes[offset + i];
        if b != 0xFF {
            all_ones = false;
        }
        val = (val << 8) | b as u64;
    }
    if all_ones {
        return EbmlRead::Ok((None, offset + len));
    }
    match usize::try_from(val) {
        Ok(sz) => EbmlRead::Ok((Some(sz), offset + len)),
        Err(_) => EbmlRead::Invalid("EBML VINT size overflow".into()),
    }
}

fn require_ebml_id(bytes: &[u8], offset: usize) -> Result<(u32, usize), ParseError> {
    match read_ebml_id(bytes, offset) {
        EbmlRead::Ok(v) => Ok(v),
        EbmlRead::Incomplete => Err(ParseError::Incomplete),
        EbmlRead::Invalid(m) => Err(ParseError::Corrupted(m)),
    }
}

fn require_ebml_size(bytes: &[u8], offset: usize) -> Result<(Option<usize>, usize), ParseError> {
    match read_ebml_size(bytes, offset) {
        EbmlRead::Ok(v) => Ok(v),
        EbmlRead::Incomplete => Err(ParseError::Incomplete),
        EbmlRead::Invalid(m) => Err(ParseError::Corrupted(m)),
    }
}

fn read_ebml_uint(slice: &[u8]) -> Option<u64> {
    if slice.is_empty() || slice.len() > 8 {
        return None;
    }
    let mut v = 0u64;
    for &b in slice {
        v = (v << 8) | b as u64;
    }
    Some(v)
}

fn read_ebml_float(slice: &[u8]) -> Option<f64> {
    match slice.len() {
        4 => Some(f32::from_be_bytes(slice.try_into().ok()?) as f64),
        8 => Some(f64::from_be_bytes(slice.try_into().ok()?)),
        _ => None,
    }
}

fn ticks_to_us(ticks: i64, scale_ns: u64) -> i64 {
    let scale = if scale_ns > 0 { scale_ns } else { 1_000_000 };
    ((ticks as i128 * scale as i128) / 1_000).clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

fn iter_ebml_children<'a>(
    slice: &'a [u8],
    mut f: impl FnMut(u32, &'a [u8]) -> Result<(), ParseError>,
) -> Result<(), ParseError> {
    let mut off = 0usize;
    while off < slice.len() {
        let (id, after_id) = match read_ebml_id(slice, off) {
            EbmlRead::Ok(v) => v,
            EbmlRead::Incomplete => {
                return Err(ParseError::Corrupted("truncated child element in EBML".into()));
            }
            EbmlRead::Invalid(m) => return Err(ParseError::Corrupted(m)),
        };
        let (size_opt, payload_start) = match read_ebml_size(slice, after_id) {
            EbmlRead::Ok(v) => v,
            EbmlRead::Incomplete => {
                return Err(ParseError::Corrupted("truncated child size in EBML".into()));
            }
            EbmlRead::Invalid(m) => return Err(ParseError::Corrupted(m)),
        };
        let sz = size_opt
            .ok_or_else(|| ParseError::Corrupted("unknown size inside bounded EBML child".into()))?;
        let end = payload_start
            .checked_add(sz)
            .ok_or_else(|| ParseError::Corrupted("EBML child overflow".into()))?;
        if end > slice.len() {
            return Err(ParseError::Corrupted("EBML child extends past parent".into()));
        }
        f(id, &slice[payload_start..end])?;
        off = end;
    }
    Ok(())
}

fn parse_segment_info(slice: &[u8]) -> Result<(u64, Option<i64>), ParseError> {
    let mut scale_ns: u64 = 1_000_000;
    let mut dur_ticks: Option<f64> = None;
    iter_ebml_children(slice, |id, p| {
        match id {
            TIMECODE_SCALE_ID => {
                if let Some(v) = read_ebml_uint(p).filter(|&x| x > 0) {
                    scale_ns = v;
                }
            }
            DURATION_ID => {
                if let Some(d) = read_ebml_float(p).filter(|&d| d.is_finite() && d > 0.0) {
                    dur_ticks = Some(d);
                }
            }
            _ => {}
        }
        Ok(())
    })?;
    let duration_us = dur_ticks.map(|d| (d * scale_ns as f64 / 1_000.0).round() as i64);
    Ok((scale_ns, duration_us))
}

fn parse_tracks(slice: &[u8], out: &mut BTreeMap<u64, WebmTrackState>) -> Result<(), ParseError> {
    iter_ebml_children(slice, |id, p| {
        if id == TRACK_ENTRY_ID
            && let Some(track) = parse_track_entry(p)?
            && out.insert(track.track_number, track).is_some()
        {
            return Err(ParseError::Corrupted(
                "duplicate TrackNumber in WebM Tracks".into(),
            ));
        }
        Ok(())
    })
}

fn parse_track_entry(slice: &[u8]) -> Result<Option<WebmTrackState>, ParseError> {
    let mut track_number: Option<u64> = None;
    let mut track_type: Option<TrackType> = None;
    let mut default_duration_ns: u64 = 0;
    // Matroska spec: TrackEntry Language defaults to "eng" when omitted.
    let mut language = String::from("eng");
    let mut codec_id_str = String::new();
    let mut codec_private = Vec::new();
    let mut width: u32 = 0;
    let mut height: u32 = 0;
    let mut sample_rate: u32 = 48_000;
    let mut channels: u16 = 2;

    iter_ebml_children(slice, |id, p| {
        match id {
            TRACK_NUMBER_ID => track_number = read_ebml_uint(p),
            TRACK_TYPE_ID => {
                track_type = match read_ebml_uint(p) {
                    Some(1) => Some(TrackType::Video),
                    Some(2) => Some(TrackType::Audio),
                    Some(17) => Some(TrackType::Text),
                    _ => None,
                };
            }
            DEFAULT_DURATION_ID => {
                default_duration_ns = read_ebml_uint(p).unwrap_or(0);
            }
            LANGUAGE_ID => {
                let s = String::from_utf8_lossy(p).trim_end_matches('\0').to_string();
                language = if s == "und" { String::new() } else { s };
            }
            CODEC_ID_ID => {
                codec_id_str = String::from_utf8_lossy(p).into_owned();
            }
            CODEC_PRIVATE_ID => {
                codec_private = p.to_vec();
            }
            VIDEO_ID => {
                iter_ebml_children(p, |vid, vp| {
                    match vid {
                        PIXEL_WIDTH_ID => width = read_ebml_uint(vp).unwrap_or(0) as u32,
                        PIXEL_HEIGHT_ID => height = read_ebml_uint(vp).unwrap_or(0) as u32,
                        _ => {}
                    }
                    Ok(())
                })?;
            }
            AUDIO_ID => {
                iter_ebml_children(p, |aid, ap| {
                    match aid {
                        SAMPLING_FREQ_ID => {
                            if let Some(f) = read_ebml_float(ap).filter(|&v| v > 0.0) {
                                sample_rate = f.round() as u32;
                            }
                        }
                        CHANNELS_ID => {
                            channels = read_ebml_uint(ap).unwrap_or(2).clamp(1, 16) as u16;
                        }
                        _ => {}
                    }
                    Ok(())
                })?;
            }
            _ => {}
        }
        Ok(())
    })?;

    let Some(track_number) = track_number.filter(|&n| n > 0) else {
        return Err(ParseError::Corrupted(
            "WebM TrackEntry missing TrackNumber".into(),
        ));
    };
    let Some(track_type) = track_type else {
        return Ok(None);
    };
    let codec_id = match codec_id_str.as_str() {
        "V_VP8" => CodecId::Vp8,
        "V_VP9" => CodecId::Vp9,
        "V_AV1" => CodecId::Av1,
        "A_OPUS" => CodecId::Opus,
        "A_VORBIS" => CodecId::Vorbis,
        _ => return Ok(None),
    };

    Ok(Some(WebmTrackState {
        track_number,
        track_type,
        default_duration_ns,
        language,
        codec_config: Arc::new(CodecConfig {
            codec_id,
            extradata: codec_private,
            width,
            height,
            sample_rate,
            channels,
            timescale: 1_000_000,
        }),
    }))
}

fn parse_block_group(
    slice: &[u8],
    base_time_us: i64,
    timestamp_scale_ns: u64,
    tracks: &BTreeMap<u64, WebmTrackState>,
    out: &mut Vec<DemuxedCodedFrame>,
) -> Result<(), ParseError> {
    let mut block_payload: Option<&[u8]> = None;
    let mut block_duration_ticks: Option<u64> = None;
    let mut has_reference_block = false;

    iter_ebml_children(slice, |id, p| {
        match id {
            BLOCK_ID => block_payload = Some(p),
            BLOCK_DURATION_ID => block_duration_ticks = read_ebml_uint(p),
            REFERENCE_BLOCK_ID => has_reference_block = true,
            _ => {}
        }
        Ok(())
    })?;

    if let Some(bp) = block_payload {
        let dur_us = block_duration_ticks.map(|t| ticks_to_us(t as i64, timestamp_scale_ns));
        parse_block(
            bp,
            false,
            dur_us,
            has_reference_block,
            base_time_us,
            timestamp_scale_ns,
            tracks,
            out,
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn parse_block(
    payload: &[u8],
    is_simple_block: bool,
    explicit_duration_us: Option<i64>,
    has_reference_block: bool,
    base_time_us: i64,
    timestamp_scale_ns: u64,
    tracks: &BTreeMap<u64, WebmTrackState>,
    out: &mut Vec<DemuxedCodedFrame>,
) -> Result<(), ParseError> {
    let (track_num_opt, after_track) = match read_ebml_size(payload, 0) {
        EbmlRead::Ok(v) => v,
        _ => return Err(ParseError::Corrupted("invalid WebM block track VINT".into())),
    };
    let track_num = track_num_opt.ok_or_else(|| {
        ParseError::Corrupted("WebM block track number cannot be unknown".into())
    })? as u64;
    if after_track + 3 > payload.len() {
        return Err(ParseError::Corrupted("truncated WebM block header".into()));
    }
    let rel_ticks = i16::from_be_bytes([payload[after_track], payload[after_track + 1]]) as i64;
    let flags = payload[after_track + 2];
    let body = &payload[after_track + 3..];

    let Some(track) = tracks.get(&track_num) else {
        return Err(ParseError::Corrupted(format!(
            "WebM block references unknown track number {track_num}"
        )));
    };

    let pts_us = base_time_us.saturating_add(ticks_to_us(rel_ticks, timestamp_scale_ns));
    let is_keyframe = match track.track_type {
        TrackType::Audio => true,
        _ if is_simple_block => (flags & 0x80) != 0,
        _ => !has_reference_block,
    };
    let lacing = (flags >> 1) & 0x03;
    let slices = unpack_matroska_lacing(body, lacing)?;
    let frame_count = slices.len().max(1) as i64;
    let per_frame_dur_us = explicit_duration_us
        .map(|d| (d / frame_count).max(0))
        .unwrap_or_else(|| (track.default_duration_ns / 1000) as i64);

    for (idx, frame_bytes) in slices.into_iter().enumerate() {
        let frame_pts = pts_us.saturating_add(per_frame_dur_us.saturating_mul(idx as i64));
        out.push(DemuxedCodedFrame {
            track_id: track_num,
            frame: CodedFrame {
                pts_us: frame_pts,
                dts_us: frame_pts,
                duration_us: per_frame_dur_us,
                is_keyframe: is_keyframe && idx == 0,
                data: frame_bytes.to_vec(),
                codec_config: Arc::clone(&track.codec_config),
            },
        });
    }
    Ok(())
}

fn unpack_matroska_lacing(body: &[u8], lacing: u8) -> Result<Vec<&[u8]>, ParseError> {
    if lacing == 0 {
        return Ok(vec![body]);
    }
    let Some(&count_minus_one) = body.first() else {
        return Err(ParseError::Corrupted("truncated Matroska lace header".into()));
    };
    let frame_count = count_minus_one as usize + 1;
    let mut pos = 1usize;

    match lacing {
        // Xiph lacing
        1 => {
            let mut sizes = Vec::with_capacity(frame_count);
            for _ in 0..frame_count - 1 {
                let mut sz = 0usize;
                loop {
                    let b = *body
                        .get(pos)
                        .ok_or_else(|| ParseError::Corrupted("truncated Xiph lace".into()))?;
                    pos += 1;
                    sz += b as usize;
                    if b != 255 {
                        break;
                    }
                }
                sizes.push(sz);
            }
            slice_laced_frames(body, pos, &sizes)
        }
        // Fixed-size lacing
        2 => {
            let rem = body.len().saturating_sub(pos);
            if !rem.is_multiple_of(frame_count) {
                return Err(ParseError::Corrupted(
                    "Matroska fixed-size lace not divisible by frame count".into(),
                ));
            }
            let sz = rem / frame_count;
            let mut out = Vec::with_capacity(frame_count);
            for _ in 0..frame_count {
                out.push(&body[pos..pos + sz]);
                pos += sz;
            }
            Ok(out)
        }
        // EBML lacing
        3 => {
            let mut sizes = Vec::with_capacity(frame_count);
            let (first_opt, next) = match read_ebml_size(body, pos) {
                EbmlRead::Ok(v) => v,
                _ => return Err(ParseError::Corrupted("truncated EBML lace size".into())),
            };
            let mut prev = first_opt
                .ok_or_else(|| ParseError::Corrupted("invalid EBML lace size".into()))?
                as i64;
            pos = next;
            sizes.push(prev as usize);
            for _ in 1..frame_count - 1 {
                let (delta_opt, next_pos) = match read_ebml_size(body, pos) {
                    EbmlRead::Ok(v) => v,
                    _ => return Err(ParseError::Corrupted("truncated EBML lace delta".into())),
                };
                let vlen = next_pos - pos;
                let raw = delta_opt
                    .ok_or_else(|| ParseError::Corrupted("invalid EBML lace delta".into()))?
                    as i64;
                let bias = (1i64 << (7 * vlen - 1)) - 1;
                prev += raw - bias;
                if prev < 0 {
                    return Err(ParseError::Corrupted("negative EBML lace frame size".into()));
                }
                pos = next_pos;
                sizes.push(prev as usize);
            }
            slice_laced_frames(body, pos, &sizes)
        }
        _ => Err(ParseError::Corrupted("invalid Matroska lacing mode".into())),
    }
}

fn slice_laced_frames<'a>(
    body: &'a [u8],
    mut pos: usize,
    sizes: &[usize],
) -> Result<Vec<&'a [u8]>, ParseError> {
    let mut out = Vec::with_capacity(sizes.len() + 1);
    for &sz in sizes {
        let end = pos
            .checked_add(sz)
            .ok_or_else(|| ParseError::Corrupted("laced frame overflow".into()))?;
        if end > body.len() {
            return Err(ParseError::Corrupted("laced frame exceeds block size".into()));
        }
        out.push(&body[pos..end]);
        pos = end;
    }
    out.push(&body[pos..]);
    Ok(out)
}

fn fill_inferred_durations(frames: &mut [DemuxedCodedFrame]) {
    for i in 0..frames.len() {
        if frames[i].frame.duration_us > 0 {
            continue;
        }
        let tid = frames[i].track_id;
        let pts = frames[i].frame.pts_us;
        let mut inferred = None;
        for next in &frames[i + 1..] {
            if next.track_id == tid && next.frame.pts_us > pts {
                inferred = Some(next.frame.pts_us - pts);
                break;
            }
        }
        if inferred.is_none() {
            // Fall back to previous frame's duration on the same track, or 20ms default (Opus/video).
            for prev in frames[..i].iter().rev() {
                if prev.track_id == tid && prev.frame.duration_us > 0 {
                    inferred = Some(prev.frame.duration_us);
                    break;
                }
            }
        }
        frames[i].frame.duration_us = inferred.unwrap_or(20_000);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_two_frames_webm_fixture() {
        let bytes = include_bytes!("../../../tests/media/two-frames.webm");
        let mut parser = WebMByteStreamParser::default();
        assert_eq!(
            parser.sniff_segment_type(bytes).unwrap(),
            SegmentType::InitializationSegment
        );
        let (init_len, info) = parser.parse_initialization_segment(bytes).unwrap();
        assert_eq!(info.tracks.len(), 1);
        assert_eq!(info.tracks[0].track_type, TrackType::Video);

        let rest = &bytes[init_len..];
        let skipped = parser.skip_ignored_bytes(rest).unwrap();
        let rest = &rest[skipped..];
        assert_eq!(
            parser.sniff_segment_type(rest).unwrap(),
            SegmentType::MediaSegment
        );
        let res = parser.parse_media_segment(rest).unwrap();
        assert!(res.completed_segment);
        assert_eq!(res.coded_frames.len(), 2);
        assert!(res.coded_frames[0].frame.is_keyframe);
        assert!(res.coded_frames[1].frame.pts_us > res.coded_frames[0].frame.pts_us);
    }

    #[test]
    fn rejects_cluster_missing_leading_timecode() {
        let bytes = include_bytes!("../../../tests/media/two-frames.webm");
        let mut parser = WebMByteStreamParser::default();
        let _ = parser.parse_initialization_segment(bytes).unwrap();

        // Cluster with SimpleBlock immediately (missing Timecode 0xE7) -> spec violation!
        let bad_cluster = [0x1F, 0x43, 0xB6, 0x75, 0x85, 0xA3, 0x83, 0x81, 0x00, 0x00];
        let err = parser.parse_media_segment(&bad_cluster).unwrap_err();
        assert!(matches!(err, ParseError::Corrupted(_)));
    }

    #[test]
    fn partial_cues_between_clusters_waits_for_more_bytes() {
        let mut parser = WebMByteStreamParser::default();
        // Truncated Cues element (ID 0x1C53BB6B, declared size 32 bytes, only 4 bytes present)
        let partial_cues = [0x1C, 0x53, 0xBB, 0x6B, 0xA0, 0x00, 0x01, 0x02, 0x03];
        assert_eq!(parser.skip_ignored_bytes(&partial_cues).unwrap(), 0);
        assert_eq!(
            parser.sniff_segment_type(&partial_cues).unwrap(),
            SegmentType::Incomplete
        );
    }
}
