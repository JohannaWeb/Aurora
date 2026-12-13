use super::TrackDefaults;
use super::box_reader::{
    BoxSpan, iter_complete_boxes, read_i32_be, read_u32_be, read_u64_be, scale_signed_to_us,
    scale_to_us,
};
use crate::media::bytestream::{DemuxedCodedFrame, ParseError};
use crate::media::coded_frame::{CodedFrame, TrackType};
use std::collections::BTreeMap;
use std::sync::Arc;

pub(super) fn parse_traf(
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
        return Err(ParseError::Corrupted(
            "ISO BMFF 'traf' missing 'tfhd'".into(),
        ));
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
            let f = read_u32_be(trun, cur).ok_or_else(|| {
                ParseError::Corrupted("truncated 'trun' first_sample_flags".into())
            })?;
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
                let d = read_u32_be(trun, cur).ok_or_else(|| {
                    ParseError::Corrupted("truncated 'trun' sample_duration".into())
                })?;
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
