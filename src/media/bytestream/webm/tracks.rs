use super::ebml::{
    AUDIO_ID, CHANNELS_ID, CLUSTER_ID, CODEC_ID_ID, CODEC_PRIVATE_ID, DEFAULT_DURATION_ID,
    DURATION_ID, EBML_ID, INFO_ID, LANGUAGE_ID, PIXEL_HEIGHT_ID, PIXEL_WIDTH_ID, SAMPLING_FREQ_ID,
    SEGMENT_ID, TIMECODE_SCALE_ID, TRACK_ENTRY_ID, TRACK_NUMBER_ID, TRACK_TYPE_ID, TRACKS_ID,
    VIDEO_ID, iter_ebml_children, read_ebml_float, read_ebml_uint, require_ebml_id,
    require_ebml_size,
};
use super::{WebMByteStreamParser, WebmTrackState};
use crate::media::bytestream::{InitSegmentInfo, ParseError};
use crate::media::coded_frame::{CodecConfig, CodecId, TrackInfo, TrackType};
use std::collections::BTreeMap;
use std::sync::Arc;

impl WebMByteStreamParser {
    pub(super) fn parse_init_segment(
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
                let s = String::from_utf8_lossy(p)
                    .trim_end_matches('\0')
                    .to_string();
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
