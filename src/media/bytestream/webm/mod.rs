//! W3C WebM Byte Stream Format parser (`video/webm`, `audio/webm`).
//!
//! Reference: <https://w3c.github.io/mse-byte-stream-format-webm/>
//! Adapted closely from Ladybird's `WebMByteStreamParser`.
//!
//! Strictly validates EBML Header -> Segment -> Segment Info before Tracks (no
//! duplicates), enforces Cluster Timecode before any SimpleBlock/BlockGroup,
//! decodes Matroska Xiph/Fixed/EBML lacing, and supports streaming partial
//! Clusters across multiple `appendBuffer()` calls.

mod block;
mod cluster;
mod ebml;
#[cfg(test)]
mod tests;
mod tracks;

use super::{ByteStreamParser, InitSegmentInfo, MediaSegmentParseResult, ParseError, SegmentType};
use crate::media::coded_frame::{CodecConfig, TrackType};
use ebml::{
    ATTACHMENTS_ID, CHAPTERS_ID, CLUSTER_ID, CRC32_ID, CUES_ID, EBML_ID, EbmlRead, SEEKHEAD_ID,
    TAGS_ID, VOID_ID, read_ebml_id, read_ebml_size,
};
use std::collections::BTreeMap;
use std::sync::Arc;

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
                CUES_ID | CHAPTERS_ID | TAGS_ID | SEEKHEAD_ID | ATTACHMENTS_ID | VOID_ID | CRC32_ID,
                _,
            )) => Ok(SegmentType::Incomplete),
            EbmlRead::Ok(_) => Ok(SegmentType::Unknown),
        }
    }

    fn parse_initialization_segment(
        &mut self,
        buf: &[u8],
    ) -> Result<(usize, InitSegmentInfo), ParseError> {
        self.parse_init_segment(buf)
    }

    fn parse_media_segment(&mut self, buf: &[u8]) -> Result<MediaSegmentParseResult, ParseError> {
        self.parse_cluster_segment(buf)
    }

    fn reset_media_segment_state(&mut self) {
        self.active_cluster = None;
    }
}
