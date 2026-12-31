//! Direct-packet on-demand FFmpeg decoders, bounded Producer threads, and
//! `DisplayingVideoSink` adapted from Ladybird's `LibMedia`.
//!
//! Unlike ad-hoc demuxing (concatenating `[init + segment]` into `avformat`),
//! [`video_decoder::DirectVideoDecoder`] and [`audio_decoder::DirectAudioDecoder`]
//! open `AVCodecContext` directly with `CodecConfig.extradata` (`avcC`, `av1C`,
//! `vpcC`, `AudioSpecificConfig`, `OpusHead`, Vorbis headers) and consume
//! elementary [`CodedFrame`](crate::media::coded_frame::CodedFrame) packets
//! pulled on demand from [`TrackBufferDemuxer`](crate::media::track_buffer::TrackBufferDemuxer).
//!
//! Backpressure keeps at most [`VIDEO_FRAME_QUEUE_CAPACITY`] decoded video
//! frames (~6 frames) and ~0.75 s of decoded audio in memory at any time.

#[cfg(feature = "media-ffmpeg")]
use crate::media::coded_frame::CodecId;
#[cfg(feature = "media-ffmpeg")]
use ffmpeg_next as ffmpeg;

#[cfg(feature = "media-ffmpeg")]
mod audio_decoder;
mod audio_producer;
mod capabilities;
#[cfg(feature = "media-ffmpeg")]
mod ffmpeg_raii;
#[cfg(test)]
mod tests;
#[cfg(feature = "media-ffmpeg")]
mod video_decoder;
mod video_producer;
mod video_sink;

pub(crate) use audio_producer::{AudioProducer, AudioSeek};
pub(crate) use capabilities::{
    DecoderCapabilities, audio_capabilities, has_decoder, video_capabilities,
};
pub(crate) use video_producer::VideoProducer;
pub(crate) use video_sink::DisplayingVideoSink;

/// Bounded decoded video frame queue size (backpressures decoder thread).
pub(super) const VIDEO_FRAME_QUEUE_CAPACITY: usize = 6;

/// The sample rate of all decoded audio.
#[cfg(feature = "media-ffmpeg")]
pub(crate) const AUDIO_OUT_RATE: u32 = 48_000;

/// Target audio pre-buffer ahead of playback before the audio producer pauses decoding.
#[cfg(feature = "media-ffmpeg")]
pub(super) const AUDIO_PREBUFFER_SECS: f64 = 0.75;

#[cfg(feature = "media-ffmpeg")]
pub(crate) fn ensure_ffmpeg_init() -> bool {
    use std::sync::OnceLock;
    static INIT: OnceLock<bool> = OnceLock::new();
    *INIT.get_or_init(|| {
        if let Err(err) = ffmpeg::init() {
            log::warn!(target: "aurora::media", "[MEDIA] ffmpeg::init failed: {err}");
            return false;
        }
        ffmpeg::log::set_level(ffmpeg::log::Level::Quiet);
        true
    })
}

#[cfg(feature = "media-ffmpeg")]
pub(super) fn to_ff_codec_id(id: CodecId) -> ffmpeg::ffi::AVCodecID {
    use ffmpeg::ffi::AVCodecID;
    match id {
        CodecId::H264 => AVCodecID::AV_CODEC_ID_H264,
        CodecId::Vp8 => AVCodecID::AV_CODEC_ID_VP8,
        CodecId::Vp9 => AVCodecID::AV_CODEC_ID_VP9,
        CodecId::Av1 => AVCodecID::AV_CODEC_ID_AV1,
        CodecId::Aac => AVCodecID::AV_CODEC_ID_AAC,
        CodecId::Opus => AVCodecID::AV_CODEC_ID_OPUS,
        CodecId::Vorbis => AVCodecID::AV_CODEC_ID_VORBIS,
        CodecId::Mp3 => AVCodecID::AV_CODEC_ID_MP3,
        CodecId::Flac => AVCodecID::AV_CODEC_ID_FLAC,
    }
}
