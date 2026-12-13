use super::box_reader::{
    BoxSpan, fourcc_display, iter_complete_boxes, read_i32_be, read_u16_be, read_u32_be,
    read_u64_be, scale_to_us,
};
use super::codec::parse_stsd;
use crate::media::bytestream::ParseError;
use crate::media::coded_frame::{CodecConfig, TrackType};

pub(super) struct ParsedTrak {
    pub(super) track_id: u32,
    pub(super) track_type: TrackType,
    pub(super) timescale: u32,
    pub(super) edit_offset_us: i64,
    pub(super) language: String,
    pub(super) codec_config: CodecConfig,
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
                let Some(mt_raw) = read_u64_be(p, cur + 8) else {
                    break;
                };
                cur += 20;
                (sd, mt_raw as i64)
            } else {
                let Some(sd) = read_u32_be(p, cur) else { break };
                let Some(mt) = read_i32_be(p, cur + 4) else {
                    break;
                };
                cur += 12;
                (sd as u64, mt as i64)
            };
            if media_time == -1 {
                if movie_timescale > 0 {
                    offset_us = offset_us.saturating_add(scale_to_us(seg_dur, movie_timescale));
                }
            } else {
                if media_time > 0 && track_timescale > 0 {
                    offset_us =
                        offset_us.saturating_sub(scale_to_us(media_time as u64, track_timescale));
                }
                break;
            }
        }
        return offset_us;
    }
    0
}

pub(super) fn parse_trak(p: &[u8], movie_timescale: u32) -> Result<Option<ParsedTrak>, ParseError> {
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
        return Err(ParseError::Corrupted(
            "ISO BMFF 'trak' missing valid 'tkhd'".into(),
        ));
    };
    let Some(mdia) = mdia_span else {
        return Err(ParseError::Corrupted(
            "ISO BMFF 'trak' missing 'mdia'".into(),
        ));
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
        return Err(ParseError::Corrupted(
            "ISO BMFF 'mdhd' has zero timescale".into(),
        ));
    }
    let Some(minf) = minf_span else {
        return Err(ParseError::Corrupted(
            "ISO BMFF 'mdia' missing 'minf'".into(),
        ));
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
        return Err(ParseError::Corrupted(
            "ISO BMFF 'minf' missing 'stbl'".into(),
        ));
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
