//! W3C ISO BMFF Byte Stream Format parser (`video/mp4`, `audio/mp4`).
//!
//! Reference: <https://w3c.github.io/mse-byte-stream-format-isobmff/>
//!
//! Validates initialization segments (`ftyp` + `moov` with empty sample tables
//! and required `mvex`/`trex`) and media segments (`moof` with `mfhd`/`traf`/
//! `tfhd`/`trun` followed by `mdat`), extracting elementary-stream [`CodedFrame`]
//! packets with exact DTS, PTS (including signed B-frame composition offsets),
//! duration, keyframe flags, and codec initialization `extradata`.

mod box_reader;
mod codec;
mod fragment;
mod init;
#[cfg(test)]
mod tests;
mod trak;

use super::{ByteStreamParser, InitSegmentInfo, MediaSegmentParseResult, ParseError, SegmentType};
#[allow(unused_imports)]
use crate::media::coded_frame::CodedFrame;
use crate::media::coded_frame::{CodecConfig, TrackType};
use box_reader::{
    BoxRead, BoxSpan, fourcc_display, is_ignored_top_level_box, iter_complete_boxes,
    read_box_header,
};
use fragment::parse_traf;
use std::collections::BTreeMap;
use std::sync::Arc;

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
        self.parse_init_segment(buf)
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
