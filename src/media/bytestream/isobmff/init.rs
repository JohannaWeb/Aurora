use super::box_reader::{
    BoxRead, BoxSpan, fourcc_display, is_ignored_top_level_box, iter_complete_boxes,
    read_box_header, read_u32_be, read_u64_be, scale_to_us,
};
use super::trak::{ParsedTrak, parse_trak};
use super::{IsoBmffByteStreamParser, TrackDefaults};
use crate::media::bytestream::{InitSegmentInfo, ParseError};
use crate::media::coded_frame::TrackInfo;
use std::collections::BTreeMap;
use std::sync::Arc;

impl IsoBmffByteStreamParser {
    pub(super) fn parse_init_segment(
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
}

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
        return Err(ParseError::Corrupted(format!(
            "unsupported mvhd version {version}"
        )));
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
