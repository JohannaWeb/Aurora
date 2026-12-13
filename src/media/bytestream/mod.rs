//! W3C MSE Byte Stream Format parsers (`ISO BMFF` and `WebM`).
//!
//! Each parser validates the container against its W3C Byte Stream Format
//! specification and demuxes incoming `[[input buffer]]` bytes directly into
//! [`CodedFrame`] elementary-stream packets with per-track [`CodecConfig`]
//! initialization data (`avcC`, `av1C`, `vpcC`, `AudioSpecificConfig`,
//! `OpusHead`, Vorbis headers).

pub(crate) mod isobmff;
pub(crate) mod webm;

use crate::media::coded_frame::{CodedFrame, TrackInfo};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SegmentType {
    /// Not enough bytes in `[[input buffer]]` yet to determine segment type.
    Incomplete,
    /// Leading bytes do not match either an initialization or media segment.
    Unknown,
    InitializationSegment,
    MediaSegment,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ParseError {
    /// Truncated input; wait for more bytes in `[[input buffer]]`.
    Incomplete,
    /// Bytes violate the MSE Byte Stream Format specification -> append error.
    Corrupted(String),
    /// Unsupported codec or track configuration -> append error.
    #[allow(dead_code)]
    Unsupported(String),
}

/// Metadata produced by parsing a complete initialization segment.
#[derive(Debug, Clone)]
pub(crate) struct InitSegmentInfo {
    /// Presentation duration in microseconds if signaled by the container (`None` => +Infinity per MSE §3.5.7).
    pub(crate) duration_us: Option<i64>,
    pub(crate) tracks: Vec<TrackInfo>,
}

/// One demuxed coded frame paired with its container track ID.
#[derive(Debug, Clone)]
pub(crate) struct DemuxedCodedFrame {
    pub(crate) track_id: u64,
    pub(crate) frame: CodedFrame,
}

/// Output of one `parse_media_segment` step on `[[input buffer]]`.
#[derive(Debug, Default)]
pub(crate) struct MediaSegmentParseResult {
    /// Bytes consumed from the start of `buf` (to drop from `[[input buffer]]`).
    pub(crate) consumed: usize,
    /// `true` once the entire media segment (e.g. `moof`+`mdat` or `Cluster`) is finished.
    pub(crate) completed_segment: bool,
    /// Zero or more complete coded frames extracted so far.
    pub(crate) coded_frames: Vec<DemuxedCodedFrame>,
}

/// Format-specific byte stream parser driven by `SourceBufferProcessor`'s
/// W3C MSE Segment Parser Loop (§3.5.1).
pub(crate) trait ByteStreamParser {
    /// Return the number of leading ignored bytes to remove from `[[input buffer]]`.
    fn skip_ignored_bytes(&mut self, buf: &[u8]) -> Result<usize, ParseError>;

    /// Non-destructively sniff whether `buf` starts an initialization or media segment.
    fn sniff_segment_type(&self, buf: &[u8]) -> Result<SegmentType, ParseError>;

    /// Parse a complete initialization segment starting at `buf[0]`, returning
    /// `(consumed_bytes, InitSegmentInfo)`. Returns `Err(ParseError::Incomplete)`
    /// without mutating state if more bytes are needed.
    fn parse_initialization_segment(
        &mut self,
        buf: &[u8],
    ) -> Result<(usize, InitSegmentInfo), ParseError>;

    /// Parse complete coded frames from the media segment starting at `buf[0]`.
    fn parse_media_segment(&mut self, buf: &[u8]) -> Result<MediaSegmentParseResult, ParseError>;

    /// Reset any in-progress media-segment parsing state (called by `reset_parser_state`).
    fn reset_media_segment_state(&mut self);
}

/// Instantiate the appropriate [`ByteStreamParser`] for a validated MSE MIME type.
pub(crate) fn parser_for_mime(mime: &str) -> Option<Box<dyn ByteStreamParser>> {
    let essence = mime.split(';').next()?.trim().to_ascii_lowercase();
    match essence.as_str() {
        "video/mp4" | "audio/mp4" => Some(Box::new(isobmff::IsoBmffByteStreamParser::default())),
        "video/webm" | "audio/webm" => Some(Box::new(webm::WebMByteStreamParser::default())),
        _ => None,
    }
}
