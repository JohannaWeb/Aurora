//! W3C ISO BMFF Byte Stream Format parser (`video/mp4`, `audio/mp4`).
//!
//! Reference: <https://w3c.github.io/mse-byte-stream-format-isobmff/>
//!
//! Validates initialization segments (`ftyp` + `moov` with empty sample tables
//! and required `mvex`/`trex`) and media segments (`moof` with `mfhd`/`traf`/
//! `tfhd`/`trun` followed by `mdat`), extracting elementary-stream [`CodedFrame`]
//! packets with exact DTS, PTS (including signed B-frame composition offsets),
//! duration, keyframe flags, and codec initialization `extradata`.

use super::{
    ByteStreamParser, DemuxedCodedFrame, InitSegmentInfo, MediaSegmentParseResult, ParseError,
    SegmentType,
};
use crate::media::coded_frame::{CodecConfig, CodecId, CodedFrame, TrackInfo, TrackType, US_PER_SEC};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Top-level boxes that W3C ISO BMFF MSE §3/§4 allows and ignores between segments.
fn is_ignored_top_level_box(fourcc: &[u8; 4]) -> bool {
    matches!(
        fourcc,
        b"free" | b"skip" | b"pdin" | b"sidx" | b"ssix" | b"prft" | b"emsg" | b"meta" | b"uuid"
            | b"mfra"
    )
}

#[derive(Clone)]
struct TrackDefaults {
    track_id: u32,
    track_type: TrackType,
    timescale: u32,
    default_sample_duration: u32,
    default_sample_size: u32,
    default_sample_flags: u32,
    codec_config: Arc<CodecConfig>,
    /// Edit-list presentation timeline shift (`edts`/`elst`) in microseconds.
    edit_offset_us: i64,
    /// Running decode time in track timescale ticks when `tfdt` is absent.
    next_decode_time: u64,
}

#[derive(Default)]
pub(crate) struct IsoBmffByteStreamParser {
    tracks: BTreeMap<u32, TrackDefaults>,
}

impl ByteStreamParser for IsoBmffByteStreamParser {
    fn skip_ignored_bytes(&mut self, buf: &[u8]) -> Result<usize, ParseError> {
        let mut offset = 0usize;
        while offset + 8 <= buf.len() {
            let box_hdr = match read_box_header(buf, offset)? {
                BoxRead::Complete(b) => b,
                BoxRead::Incomplete => break,
            };
            if is_ignored_top_level_box(&box_hdr.fourcc) {
                offset = box_hdr.end;
            } else {
                break;
            }
        }
        Ok(offset)
    }

    fn sniff_segment_type(&self, buf: &[u8]) -> Result<SegmentType, ParseError> {
        if buf.len() < 8 {
            return Ok(SegmentType::Incomplete);
        }
        let fourcc: [u8; 4] = buf[4..8].try_into().unwrap();
        match &fourcc {
            b"ftyp" | b"moov" => Ok(SegmentType::InitializationSegment),
            b"styp" | b"moof" => Ok(SegmentType::MediaSegment),
            b"mdat" => Err(ParseError::Corrupted(
                "ISO BMFF media segment cannot begin with 'mdat' before 'moof'".into(),
            )),
            other if is_ignored_top_level_box(other) => Ok(SegmentType::Incomplete),
            _ => Ok(SegmentType::Unknown),
        }
    }

    fn parse_initialization_segment(
        &mut self,
        buf: &[u8],
    ) -> Result<(usize, InitSegmentInfo), ParseError> {
        let mut offset = 0usize;
        let mut seen_ftyp = false;

        let moov_box = loop {
            if offset >= buf.len() {
                return Err(ParseError::Incomplete);
            }
            let b = match read_box_header(buf, offset)? {
                BoxRead::Complete(b) => b,
                BoxRead::Incomplete => return Err(ParseError::Incomplete),
            };
            match &b.fourcc {
                b"ftyp" => {
                    if seen_ftyp {
                        return Err(ParseError::Corrupted(
                            "duplicate 'ftyp' box in initialization segment".into(),
                        ));
                    }
                    seen_ftyp = true;
                    offset = b.end;
                }
                b"moov" => {
                    offset = b.end;
                    break b;
                }
                other if is_ignored_top_level_box(other) => {
                    offset = b.end;
                }
                other => {
                    return Err(ParseError::Corrupted(format!(
                        "unexpected box '{}' in ISO BMFF initialization segment",
                        fourcc_display(other)
                    )));
                }
            }
        };

        let moov_payload = &buf[moov_box.payload_start..moov_box.end];
        let mut movie_timescale: u32 = 1000;
        let mut duration_us: Option<i64> = None;
        let mut seen_mvhd = false;
        let mut seen_mvex = false;
        let mut mehd_duration_ticks: Option<u64> = None;
        let mut trak_spans: Vec<BoxSpan> = Vec::new();
        let mut trex_map: BTreeMap<u32, TrexDefaults> = BTreeMap::new();

        for child in iter_complete_boxes(moov_payload)? {
            let p = &moov_payload[child.payload_start..child.end];
            match &child.fourcc {
                b"mvhd" => {
                    seen_mvhd = true;
                    let (ts, dur) = parse_mvhd(p)?;
                    if ts > 0 {
                        movie_timescale = ts;
                    }
                    duration_us = dur;
                }
                b"trak" => {
                    trak_spans.push(child);
                }
                b"mvex" => {
                    seen_mvex = true;
                    for mvex_child in iter_complete_boxes(p)? {
                        let mp = &p[mvex_child.payload_start..mvex_child.end];
                        match &mvex_child.fourcc {
                            b"trex" => {
                                let trex = parse_trex(mp)?;
                                trex_map.insert(trex.track_id, trex);
                            }
                            b"mehd" => {
                                mehd_duration_ticks = parse_mehd_ticks(mp);
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        if duration_us.is_none()
            && let Some(ticks) = mehd_duration_ticks
            && movie_timescale > 0
        {
            duration_us = Some(scale_to_us(ticks, movie_timescale));
        }

        if !seen_mvhd {
            return Err(ParseError::Corrupted(
                "ISO BMFF initialization segment missing 'mvhd' box".into(),
            ));
        }
        if !seen_mvex {
            return Err(ParseError::Corrupted(
                "ISO BMFF initialization segment missing required 'mvex' box".into(),
            ));
        }

        let mut parsed_traks: Vec<ParsedTrak> = Vec::new();
        for child in trak_spans {
            let p = &moov_payload[child.payload_start..child.end];
            if let Some(trak) = parse_trak(p, movie_timescale)? {
                parsed_traks.push(trak);
            }
        }
        if parsed_traks.is_empty() {
            return Err(ParseError::Corrupted(
                "ISO BMFF initialization segment contains no supported tracks".into(),
            ));
        }

        let mut new_tracks = BTreeMap::new();
        let mut track_infos = Vec::with_capacity(parsed_traks.len());
        for trak in parsed_traks {
            let trex = trex_map.get(&trak.track_id).copied().unwrap_or_default();
            let default_dur_us = if trak.timescale > 0 && trex.default_sample_duration > 0 {
                scale_to_us(trex.default_sample_duration as u64, trak.timescale)
            } else {
                0
            };
            let config = Arc::new(trak.codec_config);
            let prev_dts = self
                .tracks
                .get(&trak.track_id)
                .map_or(0, |old| old.next_decode_time);
            new_tracks.insert(
                trak.track_id,
                TrackDefaults {
                    track_id: trak.track_id,
                    track_type: trak.track_type,
                    timescale: trak.timescale,
                    default_sample_duration: trex.default_sample_duration,
                    default_sample_size: trex.default_sample_size,
                    default_sample_flags: trex.default_sample_flags,
                    codec_config: Arc::clone(&config),
                    edit_offset_us: trak.edit_offset_us,
                    next_decode_time: prev_dts,
                },
            );
            track_infos.push(TrackInfo {
                id: trak.track_id as u64,
                track_type: trak.track_type,
                codec_config: config,
                default_duration_us: default_dur_us,
                language: trak.language,
            });
        }

        self.tracks = new_tracks;
        Ok((
            offset,
            InitSegmentInfo {
                duration_us,
                tracks: track_infos,
            },
        ))
    }

    fn parse_media_segment(&mut self, buf: &[u8]) -> Result<MediaSegmentParseResult, ParseError> {
        let mut offset = 0usize;
        let mut moof_box: Option<BoxSpan> = None;

        // Walk optional leading `styp`/`sidx`/`prft`/`emsg`/`free`/`skip` until `moof`.
        while offset < buf.len() {
            let b = match read_box_header(buf, offset)? {
                BoxRead::Complete(b) => b,
                BoxRead::Incomplete => {
                    return Ok(MediaSegmentParseResult {
                        consumed: 0,
                        completed_segment: false,
                        coded_frames: Vec::new(),
                    });
                }
            };
            match &b.fourcc {
                b"styp" => {
                    offset = b.end;
                }
                other if is_ignored_top_level_box(other) => {
                    offset = b.end;
                }
                b"moof" => {
                    moof_box = Some(b);
                    offset = b.end;
                    break;
                }
                // Standalone `styp`/`sidx` chunk followed by a new init segment (e.g. ABR switch):
                // consume the leading optional boxes and return to WAITING_FOR_SEGMENT.
                b"ftyp" | b"moov" if offset > 0 => {
                    return Ok(MediaSegmentParseResult {
                        consumed: offset,
                        completed_segment: true,
                        coded_frames: Vec::new(),
                    });
                }
                b"mdat" => {
                    return Err(ParseError::Corrupted(
                        "ISO BMFF 'mdat' encountered before 'moof'".into(),
                    ));
                }
                other => {
                    return Err(ParseError::Corrupted(format!(
                        "unexpected box '{}' in ISO BMFF media segment",
                        fourcc_display(other)
                    )));
                }
            }
        }

        let Some(moof) = moof_box else {
            return Ok(MediaSegmentParseResult {
                consumed: 0,
                completed_segment: false,
                coded_frames: Vec::new(),
            });
        };

        // Find the `mdat` box following `moof` (skipping optional ignored boxes).
        let mut mdat_box: Option<BoxSpan> = None;
        while offset < buf.len() {
            let b = match read_box_header(buf, offset)? {
                BoxRead::Complete(b) => b,
                BoxRead::Incomplete => {
                    return Ok(MediaSegmentParseResult {
                        consumed: 0,
                        completed_segment: false,
                        coded_frames: Vec::new(),
                    });
                }
            };
            match &b.fourcc {
                b"mdat" => {
                    mdat_box = Some(b);
                    offset = b.end;
                    break;
                }
                other if is_ignored_top_level_box(other) => {
                    offset = b.end;
                }
                other => {
                    return Err(ParseError::Corrupted(format!(
                        "expected 'mdat' after 'moof', found '{}'",
                        fourcc_display(other)
                    )));
                }
            }
        }

        let Some(mdat) = mdat_box else {
            return Ok(MediaSegmentParseResult {
                consumed: 0,
                completed_segment: false,
                coded_frames: Vec::new(),
            });
        };

        // Parse `moof` -> `mfhd` + `traf` boxes and slice samples from `mdat`.
        let moof_payload = &buf[moof.payload_start..moof.end];
        let mut seen_mfhd = false;
        let mut coded_frames = Vec::new();
        let mut implicit_data_cursor = mdat.payload_start;

        for child in iter_complete_boxes(moof_payload)? {
            let p = &moof_payload[child.payload_start..child.end];
            match &child.fourcc {
                b"mfhd" => {
                    if p.len() < 8 {
                        return Err(ParseError::Corrupted("truncated 'mfhd' box".into()));
                    }
                    seen_mfhd = true;
                }
                b"traf" => {
                    parse_traf(
                        p,
                        moof.start,
                        buf,
                        &mdat,
                        &mut implicit_data_cursor,
                        &mut self.tracks,
                        &mut coded_frames,
                    )?;
                }
                _ => {}
            }
        }

        if !seen_mfhd {
            return Err(ParseError::Corrupted(
                "ISO BMFF 'moof' missing required 'mfhd' box".into(),
            ));
        }

        Ok(MediaSegmentParseResult {
            consumed: offset,
            completed_segment: true,
            coded_frames,
        })
    }

    fn reset_media_segment_state(&mut self) {}
}

// ---------------------------------------------------------------------------
// Box header & container helpers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct BoxSpan {
    fourcc: [u8; 4],
    start: usize,
    payload_start: usize,
    end: usize,
}

enum BoxRead {
    Complete(BoxSpan),
    Incomplete,
}

fn read_u16_be(s: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_be_bytes(s.get(off..off + 2)?.try_into().ok()?))
}

fn read_u32_be(s: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_be_bytes(s.get(off..off + 4)?.try_into().ok()?))
}

fn read_i32_be(s: &[u8], off: usize) -> Option<i32> {
    Some(i32::from_be_bytes(s.get(off..off + 4)?.try_into().ok()?))
}

fn read_u64_be(s: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_be_bytes(s.get(off..off + 8)?.try_into().ok()?))
}

fn fourcc_display(fourcc: &[u8; 4]) -> String {
    fourcc
        .iter()
        .map(|&b| if b.is_ascii_graphic() { b as char } else { '?' })
        .collect()
}

fn read_box_header(slice: &[u8], offset: usize) -> Result<BoxRead, ParseError> {
    if offset + 8 > slice.len() {
        return Ok(BoxRead::Incomplete);
    }
    let size32 = read_u32_be(slice, offset).unwrap();
    let fourcc: [u8; 4] = slice[offset + 4..offset + 8].try_into().unwrap();
    let (header_len, end) = if size32 == 1 {
        if offset + 16 > slice.len() {
            return Ok(BoxRead::Incomplete);
        }
        let size64 = read_u64_be(slice, offset + 8).unwrap();
        let size = usize::try_from(size64)
            .map_err(|_| ParseError::Corrupted("ISO BMFF 64-bit box size overflow".into()))?;
        if size < 16 {
            return Err(ParseError::Corrupted(
                "ISO BMFF 64-bit box size smaller than header".into(),
            ));
        }
        let end = offset
            .checked_add(size)
            .ok_or_else(|| ParseError::Corrupted("ISO BMFF box end overflow".into()))?;
        if end > slice.len() {
            return Ok(BoxRead::Incomplete);
        }
        (16usize, end)
    } else if size32 == 0 {
        // Box extends to EOF — only valid inside bounded parent boxes, not top-level streaming.
        (8usize, slice.len())
    } else {
        let size = size32 as usize;
        if size < 8 {
            return Err(ParseError::Corrupted(format!(
                "ISO BMFF box '{}' has invalid size {size}",
                fourcc_display(&fourcc)
            )));
        }
        let end = offset
            .checked_add(size)
            .ok_or_else(|| ParseError::Corrupted("ISO BMFF box end overflow".into()))?;
        if end > slice.len() {
            return Ok(BoxRead::Incomplete);
        }
        (8usize, end)
    };

    let payload_start = if &fourcc == b"uuid" {
        let p = offset
            .checked_add(header_len + 16)
            .ok_or_else(|| ParseError::Corrupted("uuid box overflow".into()))?;
        if p > end {
            return Err(ParseError::Corrupted("truncated uuid box".into()));
        }
        p
    } else {
        offset + header_len
    };

    Ok(BoxRead::Complete(BoxSpan {
        fourcc,
        start: offset,
        payload_start,
        end,
    }))
}

fn iter_complete_boxes(slice: &[u8]) -> Result<Vec<BoxSpan>, ParseError> {
    let mut out = Vec::new();
    let mut off = 0usize;
    while off < slice.len() {
        match read_box_header(slice, off)? {
            BoxRead::Complete(b) => {
                off = b.end;
                out.push(b);
            }
            BoxRead::Incomplete => {
                return Err(ParseError::Corrupted(
                    "truncated child box inside ISO BMFF container".into(),
                ));
            }
        }
    }
    Ok(out)
}

fn scale_to_us(ticks: u64, timescale: u32) -> i64 {
    if timescale == 0 {
        return 0;
    }
    let ts = timescale as u128;
    ((ticks as u128 * US_PER_SEC as u128 + ts / 2) / ts).min(i64::MAX as u128) as i64
}

fn scale_signed_to_us(ticks: i64, timescale: u32) -> i64 {
    if timescale == 0 {
        return 0;
    }
    let ts = timescale as i128;
    let num = ticks as i128 * US_PER_SEC as i128;
    let rounded = if num >= 0 {
        (num + ts / 2) / ts
    } else {
        (num - ts / 2) / ts
    };
    rounded.clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

// ---------------------------------------------------------------------------
// Initialization segment parsing (`mvhd`, `trak`, `stsd`, `mvex`/`trex`)
// ---------------------------------------------------------------------------

fn parse_mvhd(p: &[u8]) -> Result<(u32, Option<i64>), ParseError> {
    if p.len() < 4 {
        return Err(ParseError::Corrupted("truncated 'mvhd'".into()));
    }
    let version = p[0];
    let (ts, dur_opt) = if version == 0 {
        let ts = read_u32_be(p, 12)
            .ok_or_else(|| ParseError::Corrupted("truncated 'mvhd' v0".into()))?;
        let dur = read_u32_be(p, 16)
            .ok_or_else(|| ParseError::Corrupted("truncated 'mvhd' v0".into()))?;
        (ts, (dur > 0 && dur != u32::MAX).then_some(dur as u64))
    } else if version == 1 {
        let ts = read_u32_be(p, 20)
            .ok_or_else(|| ParseError::Corrupted("truncated 'mvhd' v1".into()))?;
        let dur = read_u64_be(p, 24)
            .ok_or_else(|| ParseError::Corrupted("truncated 'mvhd' v1".into()))?;
        (ts, (dur > 0 && dur != u64::MAX).then_some(dur))
    } else {
        return Err(ParseError::Corrupted(format!("unsupported mvhd version {version}")));
    };
    Ok((ts, dur_opt.filter(|_| ts > 0).map(|d| scale_to_us(d, ts))))
}

#[derive(Clone, Copy, Default)]
struct TrexDefaults {
    track_id: u32,
    default_sample_duration: u32,
    default_sample_size: u32,
    default_sample_flags: u32,
}

fn parse_trex(p: &[u8]) -> Result<TrexDefaults, ParseError> {
    if p.len() < 24 {
        return Err(ParseError::Corrupted("truncated 'trex' box".into()));
    }
    Ok(TrexDefaults {
        track_id: read_u32_be(p, 4).unwrap(),
        default_sample_duration: read_u32_be(p, 12).unwrap(),
        default_sample_size: read_u32_be(p, 16).unwrap(),
        default_sample_flags: read_u32_be(p, 20).unwrap(),
    })
}

fn parse_mehd_ticks(p: &[u8]) -> Option<u64> {
    if p.len() < 8 {
        return None;
    }
    let version = p[0];
    let ticks = if version == 1 {
        read_u64_be(p, 4)?
    } else {
        read_u32_be(p, 4)? as u64
    };
    (ticks > 0 && ticks != u64::MAX && !(version == 0 && ticks == u32::MAX as u64)).then_some(ticks)
}

fn decode_iso639_language(packed: u16) -> String {
    let c0 = (((packed >> 10) & 0x1F) as u8).saturating_add(0x60);
    let c1 = (((packed >> 5) & 0x1F) as u8).saturating_add(0x60);
    let c2 = ((packed & 0x1F) as u8).saturating_add(0x60);
    if c0.is_ascii_lowercase() && c1.is_ascii_lowercase() && c2.is_ascii_lowercase() {
        let s = String::from_utf8(vec![c0, c1, c2]).unwrap_or_default();
        if s == "und" { String::new() } else { s }
    } else {
        String::new()
    }
}

struct ParsedTrak {
    track_id: u32,
    track_type: TrackType,
    timescale: u32,
    edit_offset_us: i64,
    language: String,
    codec_config: CodecConfig,
}

fn parse_edts_offset_us(edts: &[u8], movie_timescale: u32, track_timescale: u32) -> i64 {
    let Ok(children) = iter_complete_boxes(edts) else {
        return 0;
    };
    for child in children {
        if &child.fourcc != b"elst" {
            continue;
        }
        let p = &edts[child.payload_start..child.end];
        if p.len() < 8 {
            return 0;
        }
        let version = p[0];
        let entry_count = read_u32_be(p, 4).unwrap_or(0) as usize;
        let mut cur = 8usize;
        let mut offset_us: i64 = 0;
        for _ in 0..entry_count {
            let (seg_dur, media_time) = if version == 1 {
                let Some(sd) = read_u64_be(p, cur) else { break };
                let Some(mt_raw) = read_u64_be(p, cur + 8) else { break };
                cur += 20;
                (sd, mt_raw as i64)
            } else {
                let Some(sd) = read_u32_be(p, cur) else { break };
                let Some(mt) = read_i32_be(p, cur + 4) else { break };
                cur += 12;
                (sd as u64, mt as i64)
            };
            if media_time == -1 {
                if movie_timescale > 0 {
                    offset_us = offset_us.saturating_add(scale_to_us(seg_dur, movie_timescale));
                }
            } else {
                if media_time > 0 && track_timescale > 0 {
                    offset_us = offset_us.saturating_sub(scale_to_us(media_time as u64, track_timescale));
                }
                break;
            }
        }
        return offset_us;
    }
    0
}

fn parse_trak(p: &[u8], movie_timescale: u32) -> Result<Option<ParsedTrak>, ParseError> {
    let mut track_id: Option<u32> = None;
    let mut mdia_span: Option<BoxSpan> = None;
    let mut edts_span: Option<BoxSpan> = None;

    for child in iter_complete_boxes(p)? {
        let cp = &p[child.payload_start..child.end];
        match &child.fourcc {
            b"tkhd" => {
                if cp.len() < 4 {
                    return Err(ParseError::Corrupted("truncated 'tkhd'".into()));
                }
                track_id = if cp[0] == 0 {
                    read_u32_be(cp, 12)
                } else {
                    read_u32_be(cp, 20)
                };
            }
            b"edts" => edts_span = Some(child),
            b"mdia" => mdia_span = Some(child),
            _ => {}
        }
    }

    let Some(track_id) = track_id.filter(|&id| id > 0) else {
        return Err(ParseError::Corrupted("ISO BMFF 'trak' missing valid 'tkhd'".into()));
    };
    let Some(mdia) = mdia_span else {
        return Err(ParseError::Corrupted("ISO BMFF 'trak' missing 'mdia'".into()));
    };
    let mp = &p[mdia.payload_start..mdia.end];

    let mut timescale: u32 = 0;
    let mut language = String::new();
    let mut track_type: Option<TrackType> = None;
    let mut minf_span: Option<BoxSpan> = None;

    for child in iter_complete_boxes(mp)? {
        let cp = &mp[child.payload_start..child.end];
        match &child.fourcc {
            b"mdhd" => {
                if cp.len() < 4 {
                    return Err(ParseError::Corrupted("truncated 'mdhd'".into()));
                }
                if cp[0] == 0 {
                    timescale = read_u32_be(cp, 12).unwrap_or(0);
                    if let Some(lang) = read_u16_be(cp, 20) {
                        language = decode_iso639_language(lang);
                    }
                } else {
                    timescale = read_u32_be(cp, 20).unwrap_or(0);
                    if let Some(lang) = read_u16_be(cp, 32) {
                        language = decode_iso639_language(lang);
                    }
                }
            }
            b"hdlr" => {
                if cp.len() >= 12 {
                    track_type = match &cp[8..12] {
                        b"vide" => Some(TrackType::Video),
                        b"soun" => Some(TrackType::Audio),
                        b"subt" | b"text" => Some(TrackType::Text),
                        _ => None,
                    };
                }
            }
            b"minf" => minf_span = Some(child),
            _ => {}
        }
    }

    let Some(track_type) = track_type else {
        return Ok(None);
    };
    if timescale == 0 {
        return Err(ParseError::Corrupted("ISO BMFF 'mdhd' has zero timescale".into()));
    }
    let Some(minf) = minf_span else {
        return Err(ParseError::Corrupted("ISO BMFF 'mdia' missing 'minf'".into()));
    };
    let minf_p = &mp[minf.payload_start..minf.end];

    let mut stbl_span: Option<BoxSpan> = None;
    for child in iter_complete_boxes(minf_p)? {
        if &child.fourcc == b"stbl" {
            stbl_span = Some(child);
            break;
        }
    }
    let Some(stbl) = stbl_span else {
        return Err(ParseError::Corrupted("ISO BMFF 'minf' missing 'stbl'".into()));
    };
    let stbl_p = &minf_p[stbl.payload_start..stbl.end];

    let mut codec_config: Option<CodecConfig> = None;
    for child in iter_complete_boxes(stbl_p)? {
        let cp = &stbl_p[child.payload_start..child.end];
        match &child.fourcc {
            // W3C ISO BMFF Byte Stream Format §3: sample tables in init segments MUST have 0 entries.
            b"stts" | b"stsc" | b"stco" | b"co64" => {
                if let Some(entry_count) = read_u32_be(cp, 4)
                    && entry_count != 0
                {
                    return Err(ParseError::Corrupted(format!(
                        "ISO BMFF init segment '{}' must have 0 entries (found {entry_count})",
                        fourcc_display(&child.fourcc)
                    )));
                }
            }
            b"stsz" => {
                if let Some(sample_count) = read_u32_be(cp, 8)
                    && sample_count != 0
                {
                    return Err(ParseError::Corrupted(format!(
                        "ISO BMFF init segment 'stsz' must have 0 samples (found {sample_count})"
                    )));
                }
            }
            b"stsd" => {
                codec_config = parse_stsd(cp, track_type, timescale)?;
            }
            _ => {}
        }
    }

    let Some(codec_config) = codec_config else {
        return Ok(None);
    };

    let edit_offset_us = edts_span
        .map(|s| parse_edts_offset_us(&p[s.payload_start..s.end], movie_timescale, timescale))
        .unwrap_or(0);

    Ok(Some(ParsedTrak {
        track_id,
        track_type,
        timescale,
        edit_offset_us,
        language,
        codec_config,
    }))
}

fn parse_stsd(
    p: &[u8],
    track_type: TrackType,
    timescale: u32,
) -> Result<Option<CodecConfig>, ParseError> {
    if p.len() < 8 {
        return Err(ParseError::Corrupted("truncated 'stsd'".into()));
    }
    let entries_slice = &p[8..];
    for entry in iter_complete_boxes(entries_slice)? {
        let ep = &entries_slice[entry.payload_start..entry.end];
        match track_type {
            TrackType::Video => {
                let codec_id = match &entry.fourcc {
                    b"avc1" | b"avc3" => CodecId::H264,
                    b"av01" => CodecId::Av1,
                    b"vp09" => CodecId::Vp9,
                    b"vp08" => CodecId::Vp8,
                    _ => continue,
                };
                if ep.len() < 78 {
                    return Err(ParseError::Corrupted("truncated visual sample entry".into()));
                }
                let width = read_u16_be(ep, 24).unwrap_or(0) as u32;
                let height = read_u16_be(ep, 26).unwrap_or(0) as u32;
                let mut extradata = Vec::new();
                for sub in iter_complete_boxes(&ep[78..])? {
                    let sp = &ep[78 + sub.payload_start..78 + sub.end];
                    match (&entry.fourcc, &sub.fourcc) {
                        (b"avc1" | b"avc3", b"avcC") | (b"av01", b"av1C") | (b"vp09" | b"vp08", b"vpcC") => {
                            extradata = sp.to_vec();
                            break;
                        }
                        _ => {}
                    }
                }
                return Ok(Some(CodecConfig {
                    codec_id,
                    extradata,
                    width,
                    height,
                    sample_rate: 0,
                    channels: 0,
                    timescale,
                }));
            }
            TrackType::Audio => {
                let codec_id = match &entry.fourcc {
                    b"mp4a" => CodecId::Aac,
                    b"Opus" => CodecId::Opus,
                    _ => continue,
                };
                if ep.len() < 28 {
                    return Err(ParseError::Corrupted("truncated audio sample entry".into()));
                }
                let version = read_u16_be(ep, 8).unwrap_or(0);
                let channels = read_u16_be(ep, 16).unwrap_or(2);
                let sample_rate = read_u32_be(ep, 24).unwrap_or(48_000 << 16) >> 16;
                let child_off = match version {
                    0 => 28,
                    1 => 44,
                    2 => 64,
                    _ => 28,
                };
                let mut extradata = Vec::new();
                if child_off <= ep.len() {
                    for sub in iter_complete_boxes(&ep[child_off..])? {
                        let sp = &ep[child_off + sub.payload_start..child_off + sub.end];
                        if &sub.fourcc == b"esds" && codec_id == CodecId::Aac {
                            if let Some(asc) = extract_esds_audio_specific_config(sp) {
                                extradata = asc;
                                break;
                            }
                        } else if &sub.fourcc == b"dOps"
                            && codec_id == CodecId::Opus
                            && let Some(head) = synthesize_opus_head_from_dops(sp)
                        {
                            extradata = head;
                            break;
                        }
                    }
                }
                return Ok(Some(CodecConfig {
                    codec_id,
                    extradata,
                    width: 0,
                    height: 0,
                    sample_rate: if sample_rate > 0 { sample_rate } else { timescale },
                    channels: channels.max(1),
                    timescale,
                }));
            }
            TrackType::Text => return Ok(None),
        }
    }
    Ok(None)
}

/// Extract ISO 14496-1 `DecoderSpecificInfo` (tag `0x05`, i.e. `AudioSpecificConfig`)
/// from an MP4 `esds` FullBox payload.
fn extract_esds_audio_specific_config(esds: &[u8]) -> Option<Vec<u8>> {
    if esds.len() < 6 {
        return None;
    }
    let mut pos = 4usize; // skip FullBox version/flags
    while pos < esds.len() {
        let tag = esds[pos];
        pos += 1;
        let (len, next) = read_esds_len(esds, pos)?;
        pos = next;
        match tag {
            0x03 => {
                // ES_Descriptor: ES_ID(2) + flags(1) + optional fields
                if pos + 3 > esds.len() {
                    return None;
                }
                let flags = esds[pos + 2];
                pos += 3;
                if flags & 0x80 != 0 {
                    pos += 2; // dependsOn_ES_ID
                }
                if flags & 0x40 != 0 {
                    let url_len = *esds.get(pos)? as usize;
                    pos += 1 + url_len;
                }
                if flags & 0x20 != 0 {
                    pos += 2; // OCR_ES_Id
                }
            }
            0x04 => {
                // DecoderConfigDescriptor: objectTypeIndication(1) + streamType(1) + bufferSizeDB(3) + maxBitrate(4) + avgBitrate(4) = 13 bytes
                if pos + 13 > esds.len() {
                    return None;
                }
                pos += 13;
            }
            0x05 => {
                // DecoderSpecificInfo = AudioSpecificConfig
                return esds.get(pos..pos + len).map(|s| s.to_vec());
            }
            _ => {
                pos = pos.checked_add(len)?;
            }
        }
    }
    None
}

fn read_esds_len(buf: &[u8], mut pos: usize) -> Option<(usize, usize)> {
    let mut len = 0usize;
    for _ in 0..4 {
        let b = *buf.get(pos)?;
        pos += 1;
        len = (len << 7) | (b & 0x7F) as usize;
        if b & 0x80 == 0 {
            return Some((len, pos));
        }
    }
    Some((len, pos))
}

/// Convert MP4 `dOps` box payload (big-endian) into RFC 7845 `OpusHead` (little-endian).
fn synthesize_opus_head_from_dops(dops: &[u8]) -> Option<Vec<u8>> {
    if dops.len() < 11 {
        return None;
    }
    let channels = dops[1];
    let pre_skip = u16::from_be_bytes([dops[2], dops[3]]);
    let input_rate = u32::from_be_bytes([dops[4], dops[5], dops[6], dops[7]]);
    let output_gain = i16::from_be_bytes([dops[8], dops[9]]);
    let mapping_family = dops[10];

    let mut head = Vec::with_capacity(19 + dops.len().saturating_sub(11));
    head.extend_from_slice(b"OpusHead");
    head.push(1); // version
    head.push(channels);
    head.extend_from_slice(&pre_skip.to_le_bytes());
    head.extend_from_slice(&input_rate.to_le_bytes());
    head.extend_from_slice(&output_gain.to_le_bytes());
    head.push(mapping_family);
    if mapping_family != 0 && dops.len() > 11 {
        head.extend_from_slice(&dops[11..]);
    }
    Some(head)
}

// ---------------------------------------------------------------------------
// Media segment parsing (`moof`/`traf`/`tfhd`/`tfdt`/`trun` + `mdat`)
// ---------------------------------------------------------------------------

fn parse_traf(
    traf: &[u8],
    moof_start: usize,
    buf: &[u8],
    mdat: &BoxSpan,
    implicit_data_cursor: &mut usize,
    tracks: &mut BTreeMap<u32, TrackDefaults>,
    out_frames: &mut Vec<DemuxedCodedFrame>,
) -> Result<(), ParseError> {
    let mut track_id: Option<u32> = None;
    let mut base_data_offset: Option<u64> = None;
    let mut default_base_is_moof = false;
    let mut tfhd_default_dur: Option<u32> = None;
    let mut tfhd_default_size: Option<u32> = None;
    let mut tfhd_default_flags: Option<u32> = None;
    let mut tfdt_time: Option<u64> = None;
    let mut truns: Vec<&[u8]> = Vec::new();

    for child in iter_complete_boxes(traf)? {
        let p = &traf[child.payload_start..child.end];
        match &child.fourcc {
            b"tfhd" => {
                if p.len() < 8 {
                    return Err(ParseError::Corrupted("truncated 'tfhd'".into()));
                }
                let flags = u32::from_be_bytes([0, p[1], p[2], p[3]]);
                track_id = read_u32_be(p, 4);
                default_base_is_moof = flags & 0x02_0000 != 0;
                let mut cur = 8usize;
                if flags & 0x00_0001 != 0 {
                    base_data_offset = read_u64_be(p, cur);
                    cur += 8;
                }
                if flags & 0x00_0002 != 0 {
                    cur += 4; // sample-description-index
                }
                if flags & 0x00_0008 != 0 {
                    tfhd_default_dur = read_u32_be(p, cur);
                    cur += 4;
                }
                if flags & 0x00_0010 != 0 {
                    tfhd_default_size = read_u32_be(p, cur);
                    cur += 4;
                }
                if flags & 0x00_0020 != 0 {
                    tfhd_default_flags = read_u32_be(p, cur);
                }
            }
            b"tfdt" => {
                if p.len() < 4 {
                    return Err(ParseError::Corrupted("truncated 'tfdt'".into()));
                }
                tfdt_time = if p[0] == 0 {
                    read_u32_be(p, 4).map(|v| v as u64)
                } else {
                    read_u64_be(p, 4)
                };
            }
            b"trun" => {
                truns.push(p);
            }
            _ => {}
        }
    }

    let Some(track_id) = track_id else {
        return Err(ParseError::Corrupted("ISO BMFF 'traf' missing 'tfhd'".into()));
    };
    let Some(track) = tracks.get_mut(&track_id) else {
        // Unknown track ID in traf — ignore cleanly if not part of selected tracks.
        return Ok(());
    };

    let mut decode_time = tfdt_time.unwrap_or(track.next_decode_time);
    let def_dur = tfhd_default_dur.unwrap_or(track.default_sample_duration);
    let def_size = tfhd_default_size.unwrap_or(track.default_sample_size);
    let def_flags = tfhd_default_flags.unwrap_or(track.default_sample_flags);

    for trun in truns {
        if trun.len() < 8 {
            return Err(ParseError::Corrupted("truncated 'trun'".into()));
        }
        let version = trun[0];
        let flags = u32::from_be_bytes([0, trun[1], trun[2], trun[3]]);
        let sample_count = read_u32_be(trun, 4).unwrap() as usize;
        let mut cur = 8usize;

        let data_offset = if flags & 0x00_0001 != 0 {
            let off = read_i32_be(trun, cur)
                .ok_or_else(|| ParseError::Corrupted("truncated 'trun' data_offset".into()))?;
            cur += 4;
            Some(off)
        } else {
            None
        };
        let first_sample_flags = if flags & 0x00_0004 != 0 {
            let f = read_u32_be(trun, cur)
                .ok_or_else(|| ParseError::Corrupted("truncated 'trun' first_sample_flags".into()))?;
            cur += 4;
            Some(f)
        } else {
            None
        };

        if sample_count == 0 {
            continue;
        }

        let mut sample_pos = if let Some(rel) = data_offset {
            let base = if default_base_is_moof {
                moof_start as i64
            } else if let Some(bdo) = base_data_offset {
                bdo as i64
            } else {
                moof_start as i64
            };
            let pos = base + rel as i64;
            if pos < mdat.payload_start as i64 || pos > mdat.end as i64 {
                return Err(ParseError::Corrupted(format!(
                    "ISO BMFF 'trun' data_offset ({pos}) falls outside 'mdat' ({}..{})",
                    mdat.payload_start, mdat.end
                )));
            }
            pos as usize
        } else {
            *implicit_data_cursor
        };

        let has_dur = flags & 0x00_0100 != 0;
        let has_size = flags & 0x00_0200 != 0;
        let has_flags = flags & 0x00_0400 != 0;
        let has_cto = flags & 0x00_0800 != 0;

        for i in 0..sample_count {
            let sample_dur = if has_dur {
                let d = read_u32_be(trun, cur)
                    .ok_or_else(|| ParseError::Corrupted("truncated 'trun' sample_duration".into()))?;
                cur += 4;
                d
            } else {
                def_dur
            };
            let sample_size = if has_size {
                let s = read_u32_be(trun, cur)
                    .ok_or_else(|| ParseError::Corrupted("truncated 'trun' sample_size".into()))?;
                cur += 4;
                s as usize
            } else {
                def_size as usize
            };
            let sample_flags = if has_flags {
                let f = read_u32_be(trun, cur)
                    .ok_or_else(|| ParseError::Corrupted("truncated 'trun' sample_flags".into()))?;
                cur += 4;
                f
            } else if i == 0 {
                first_sample_flags.unwrap_or(def_flags)
            } else {
                def_flags
            };
            let cto_ticks: i64 = if has_cto {
                let c = if version == 0 {
                    read_u32_be(trun, cur)
                        .ok_or_else(|| ParseError::Corrupted("truncated 'trun' cto v0".into()))?
                        as i64
                } else {
                    read_i32_be(trun, cur)
                        .ok_or_else(|| ParseError::Corrupted("truncated 'trun' cto v1".into()))?
                        as i64
                };
                cur += 4;
                c
            } else {
                0
            };

            let sample_end = sample_pos
                .checked_add(sample_size)
                .ok_or_else(|| ParseError::Corrupted("sample_size overflow".into()))?;
            if sample_end > mdat.end {
                return Err(ParseError::Corrupted(
                    "ISO BMFF sample extends past end of 'mdat'".into(),
                ));
            }
            let data = buf[sample_pos..sample_end].to_vec();
            sample_pos = sample_end;

            let next_decode_time = decode_time.saturating_add(sample_dur as u64);
            let raw_dts_us = scale_to_us(decode_time, track.timescale);
            let next_dts_us = scale_to_us(next_decode_time, track.timescale);
            let raw_pts_us = scale_signed_to_us(
                (decode_time as i64).saturating_add(cto_ticks),
                track.timescale,
            );
            let dts_us = raw_dts_us.saturating_add(track.edit_offset_us);
            let pts_us = raw_pts_us.saturating_add(track.edit_offset_us);
            let duration_us = next_dts_us.saturating_sub(raw_dts_us).max(0);
            // ISO 14496-12 §8.8.3.1: bit 16 (0x00010000) is `sample_is_non_sync_sample`.
            // Audio frames are always Random Access Points.
            let is_keyframe = match track.track_type {
                TrackType::Audio => true,
                _ => (sample_flags & 0x0001_0000) == 0,
            };

            out_frames.push(DemuxedCodedFrame {
                track_id: track.track_id as u64,
                frame: CodedFrame {
                    pts_us,
                    dts_us,
                    duration_us,
                    is_keyframe,
                    data,
                    codec_config: Arc::clone(&track.codec_config),
                },
            });
            decode_time = next_decode_time;
        }

        *implicit_data_cursor = sample_pos;
    }

    track.next_decode_time = decode_time;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box_wrap(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let len = (8 + payload.len()) as u32;
        let mut out = Vec::with_capacity(len as usize);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(payload);
        out
    }

    fn build_valid_init(stsz_count: u32) -> Vec<u8> {
        let mut mvhd = vec![0u8; 20];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&5000u32.to_be_bytes());

        let mut tkhd = vec![0u8; 24];
        tkhd[12..16].copy_from_slice(&1u32.to_be_bytes());

        let mut mdhd = vec![0u8; 20];
        mdhd[12..16].copy_from_slice(&90_000u32.to_be_bytes());

        let mut hdlr = vec![0u8; 20];
        hdlr[8..12].copy_from_slice(b"vide");

        let mut avc1 = vec![0u8; 78];
        avc1[24..26].copy_from_slice(&640u16.to_be_bytes());
        avc1[26..28].copy_from_slice(&360u16.to_be_bytes());
        avc1.extend_from_slice(&box_wrap(b"avcC", &[1, 0x4d, 0x40, 0x1f]));

        let mut stsd = vec![0u8; 8];
        stsd[4..8].copy_from_slice(&1u32.to_be_bytes());
        stsd.extend_from_slice(&box_wrap(b"avc1", &avc1));

        let mut stsz = vec![0u8; 12];
        stsz[8..12].copy_from_slice(&stsz_count.to_be_bytes());

        let mut stbl = box_wrap(b"stsd", &stsd);
        stbl.extend_from_slice(&box_wrap(b"stsz", &stsz));
        let minf = box_wrap(b"minf", &box_wrap(b"stbl", &stbl));

        let mut mdia = box_wrap(b"mdhd", &mdhd);
        mdia.extend_from_slice(&box_wrap(b"hdlr", &hdlr));
        mdia.extend_from_slice(&minf);

        let mut trak = box_wrap(b"tkhd", &tkhd);
        trak.extend_from_slice(&box_wrap(b"mdia", &mdia));

        let mut trex = vec![0u8; 24];
        trex[4..8].copy_from_slice(&1u32.to_be_bytes());
        trex[12..16].copy_from_slice(&3_000u32.to_be_bytes());
        let mvex = box_wrap(b"mvex", &box_wrap(b"trex", &trex));

        let mut moov = box_wrap(b"mvhd", &mvhd);
        moov.extend_from_slice(&box_wrap(b"trak", &trak));
        moov.extend_from_slice(&mvex);

        let mut seg = box_wrap(b"ftyp", b"iso5\0\0\0\0iso5");
        seg.extend_from_slice(&box_wrap(b"moov", &moov));
        seg
    }

    #[test]
    fn rejects_non_empty_stsz_in_init_segment() {
        let bad = build_valid_init(1);
        let mut parser = IsoBmffByteStreamParser::default();
        let err = parser.parse_initialization_segment(&bad).unwrap_err();
        assert!(matches!(err, ParseError::Corrupted(_)));
    }

    #[test]
    fn parses_init_and_media_segment_with_bframe_cto_and_keyframe_flags() {
        let init = build_valid_init(0);
        let mut parser = IsoBmffByteStreamParser::default();
        let (consumed, info) = parser.parse_initialization_segment(&init).unwrap();
        assert_eq!(consumed, init.len());
        assert_eq!(info.duration_us, Some(5_000_000));
        assert_eq!(info.tracks.len(), 1);
        assert_eq!(info.tracks[0].codec_config.codec_id, CodecId::H264);
        assert_eq!(info.tracks[0].codec_config.extradata, vec![1, 0x4d, 0x40, 0x1f]);

        // Build moof + mdat with 2 samples: keyframe (CTO +3000) and non-keyframe (CTO -3000).
        let mfhd = vec![0u8; 8];
        let mut tfhd = vec![0u8; 8];
        tfhd[1..4].copy_from_slice(&[0x02, 0x00, 0x00]); // default-base-is-moof
        tfhd[4..8].copy_from_slice(&1u32.to_be_bytes());

        let mut tfdt = vec![0u8; 8];
        tfdt[4..8].copy_from_slice(&90_000u32.to_be_bytes()); // 1.0s

        // trun v1: flags = data_offset(1) | sample_size(0x200) | sample_flags(0x400) | sample_cto(0x800)
        let mut trun = vec![0u8; 12 + 2 * 12];
        trun[0] = 1; // v1 signed CTO
        trun[1..4].copy_from_slice(&[0x00, 0x0E, 0x01]);
        trun[4..8].copy_from_slice(&2u32.to_be_bytes());
        // data_offset patched once moof size is known
        // Sample 0: size=4, flags=0 (sync), cto=+3000
        trun[12..16].copy_from_slice(&4u32.to_be_bytes());
        trun[16..20].copy_from_slice(&0u32.to_be_bytes());
        trun[20..24].copy_from_slice(&3000i32.to_be_bytes());
        // Sample 1: size=3, flags=0x00010000 (non-sync), cto=-3000
        trun[24..28].copy_from_slice(&3u32.to_be_bytes());
        trun[28..32].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        trun[32..36].copy_from_slice(&(-3000i32).to_be_bytes());

        let mut traf = box_wrap(b"tfhd", &tfhd);
        traf.extend_from_slice(&box_wrap(b"tfdt", &tfdt));
        let trun_box_off_in_traf = traf.len();
        traf.extend_from_slice(&box_wrap(b"trun", &trun));

        let mut moof_payload = box_wrap(b"mfhd", &mfhd);
        let traf_off_in_moof = moof_payload.len();
        moof_payload.extend_from_slice(&box_wrap(b"traf", &traf));
        let mut moof = box_wrap(b"moof", &moof_payload);
        let mdat_payload_offset = (moof.len() + 8) as i32;
        let data_offset_pos = 8 + traf_off_in_moof + 8 + trun_box_off_in_traf + 8 + 8;
        moof[data_offset_pos..data_offset_pos + 4]
            .copy_from_slice(&mdat_payload_offset.to_be_bytes());

        let mut seg = moof;
        seg.extend_from_slice(&box_wrap(b"mdat", &[1, 2, 3, 4, 5, 6, 7]));

        let res = parser.parse_media_segment(&seg).unwrap();
        assert!(res.completed_segment);
        assert_eq!(res.consumed, seg.len());
        assert_eq!(res.coded_frames.len(), 2);

        let f0 = &res.coded_frames[0].frame;
        assert!(f0.is_keyframe);
        assert_eq!(f0.dts_us, 1_000_000);
        assert_eq!(f0.pts_us, 1_033_333);
        assert_eq!(f0.data, vec![1, 2, 3, 4]);

        let f1 = &res.coded_frames[1].frame;
        assert!(!f1.is_keyframe);
        assert_eq!(f1.dts_us, 1_033_333);
        assert_eq!(f1.pts_us, 1_000_000);
        assert_eq!(f1.data, vec![5, 6, 7]);
    }
}
