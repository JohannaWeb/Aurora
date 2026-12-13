#![deny(clippy::undocumented_unsafe_blocks)]

use super::ffmpeg_raii::{OwnedCodecContext, OwnedFrame, OwnedPacket};
use super::{ensure_ffmpeg_init, to_ff_codec_id};
use crate::media::coded_frame::{CodecConfig, CodedFrame, us_to_secs};
use crate::media::mse::DecodedAudioChunk;
use ffmpeg_next as ffmpeg;
use std::ffi::c_int;
use std::sync::Arc;

const AUDIO_OUT_RATE: u32 = 48_000;

/// Direct FFmpeg audio decoder confined to its owning decode worker thread.
///
/// Intentionally `!Send` / `!Sync` — created inside `audio_producer_loop` and
/// dropped on that same thread via RAII wrappers.
pub(super) struct DirectAudioDecoder {
    pub(super) config: Arc<CodecConfig>,
    codec_ctx: OwnedCodecContext,
    packet: OwnedPacket,
    frame: OwnedFrame,
    resampler: Option<(
        ffmpeg::format::Sample,
        ffmpeg::ChannelLayout,
        u32,
        ffmpeg::software::resampling::Context,
    )>,
    fallback_pts_secs: f64,
}

impl DirectAudioDecoder {
    pub(super) fn open(config: Arc<CodecConfig>) -> Result<Self, String> {
        if !ensure_ffmpeg_init() {
            return Err("ffmpeg init failed".into());
        }
        let ff_id = to_ff_codec_id(config.codec_id);
        // SAFETY: `avcodec_find_decoder` returns a static immutable codec descriptor or null.
        let codec = unsafe { ffmpeg::ffi::avcodec_find_decoder(ff_id) };
        if codec.is_null() {
            return Err(format!("no FFmpeg audio decoder for {:?}", config.codec_id));
        }

        let mut codec_ctx = OwnedCodecContext::alloc(codec)?;
        {
            let ctx = codec_ctx.as_mut_ref();
            ctx.time_base = ffmpeg::ffi::AVRational {
                num: 1,
                den: 1_000_000,
            };
            if config.sample_rate > 0 {
                ctx.sample_rate = c_int::try_from(config.sample_rate)
                    .map_err(|_| format!("invalid sample rate: {}", config.sample_rate))?;
            }
            if config.channels > 0 {
                let channels = c_int::from(config.channels);
                // SAFETY: `ctx.ch_layout` is an exclusively owned `AVChannelLayout` field
                // inside `codec_ctx`; `av_channel_layout_default` initializes it in place.
                unsafe {
                    ffmpeg::ffi::av_channel_layout_default(&mut ctx.ch_layout, channels);
                }
            }
        }
        codec_ctx.set_extradata(&config.extradata)?;
        codec_ctx
            .open(codec)
            .map_err(|rc| format!("avcodec_open2 audio {:?} failed: {rc}", config.codec_id))?;

        let packet = OwnedPacket::alloc()?;
        let frame = OwnedFrame::alloc()?;
        Ok(Self {
            config,
            codec_ctx,
            packet,
            frame,
            resampler: None,
            fallback_pts_secs: 0.0,
        })
    }

    pub(super) fn flush(&mut self) {
        self.codec_ctx.flush();
        self.resampler = None;
    }

    pub(super) fn decode_packet(
        &mut self,
        coded: &CodedFrame,
        out: &mut Vec<DecodedAudioChunk>,
    ) -> Result<(), String> {
        self.packet.fill(
            &coded.data,
            coded.pts_us,
            coded.dts_us,
            coded.duration_us,
            false,
        )?;

        let mut send_rc = self.codec_ctx.send_packet(&self.packet);
        if send_rc == ffmpeg::ffi::AVERROR(ffmpeg::ffi::EAGAIN) {
            self.drain_frames(out)?;
            send_rc = self.codec_ctx.send_packet(&self.packet);
        }
        self.packet.unref();
        if send_rc < 0 && send_rc != ffmpeg::ffi::AVERROR(ffmpeg::ffi::EAGAIN) {
            return Err(format!("avcodec_send_packet audio failed: {send_rc}"));
        }
        self.drain_frames(out)
    }

    fn drain_frames(&mut self, out: &mut Vec<DecodedAudioChunk>) -> Result<(), String> {
        loop {
            let rc = self.codec_ctx.receive_frame(&mut self.frame);
            if rc < 0 {
                break;
            }
            let mut decoded = ffmpeg::util::frame::Audio::empty();
            // SAFETY: Both `decoded` and `self.frame` are valid `AVFrame`s on this thread.
            let ref_rc =
                unsafe { ffmpeg::ffi::av_frame_ref(decoded.as_mut_ptr(), self.frame.as_ptr()) };
            let pts_us = {
                let f = self.frame.as_ref();
                if f.best_effort_timestamp != ffmpeg::ffi::AV_NOPTS_VALUE {
                    Some(f.best_effort_timestamp)
                } else if f.pts != ffmpeg::ffi::AV_NOPTS_VALUE {
                    Some(f.pts)
                } else {
                    None
                }
            };
            self.frame.unref();
            if ref_rc != 0 {
                continue;
            }

            let rate = decoded.rate();
            let fmt = decoded.format();
            if rate == 0 || decoded.samples() == 0 {
                continue;
            }
            let mut layout = decoded.channel_layout();
            if layout.is_empty() {
                layout = ffmpeg::ChannelLayout::default(i32::from(decoded.channels()));
                decoded.set_channel_layout(layout);
            }
            let needs_new = match &self.resampler {
                Some((sf, sl, sr, _)) => *sf != fmt || *sl != layout || *sr != rate,
                None => true,
            };
            if needs_new {
                let ctx = ffmpeg::software::resampling::Context::get(
                    fmt,
                    layout,
                    rate,
                    ffmpeg::format::Sample::F32(ffmpeg::format::sample::Type::Packed),
                    ffmpeg::ChannelLayout::STEREO,
                    AUDIO_OUT_RATE,
                )
                .map_err(|e| e.to_string())?;
                self.resampler = Some((fmt, layout, rate, ctx));
            }

            let scaled = (decoded.samples() as u64)
                .checked_mul(u64::from(AUDIO_OUT_RATE))
                .ok_or_else(|| "audio resample capacity overflow".to_string())?;
            let out_cap = usize::try_from(scaled / u64::from(rate) + 64)
                .map_err(|_| "audio resample capacity exceeds usize".to_string())?;
            let mut resampled = ffmpeg::util::frame::Audio::empty();
            // SAFETY: `resampled` is an empty owned `Audio` frame and `out_cap` is a
            // checked non-overflowing sample count for packed stereo F32 output.
            unsafe {
                resampled.alloc(
                    ffmpeg::format::Sample::F32(ffmpeg::format::sample::Type::Packed),
                    out_cap,
                    ffmpeg::ChannelLayout::STEREO,
                );
            }
            self.resampler
                .as_mut()
                .ok_or_else(|| "missing swresample context".to_string())?
                .3
                .run(&decoded, &mut resampled)
                .map_err(|e| e.to_string())?;

            let out_frames = resampled.samples();
            if out_frames == 0 {
                continue;
            }
            let byte_len = out_frames
                .checked_mul(2 * std::mem::size_of::<f32>())
                .ok_or_else(|| "audio output byte length overflow".to_string())?;
            let raw = &resampled.data(0)[..byte_len.min(resampled.data(0).len())];
            let mut samples = Vec::with_capacity(raw.len() / 4);
            for &chunk in raw.as_chunks::<4>().0 {
                samples.push(f32::from_ne_bytes(chunk));
            }
            let pts_secs = pts_us
                .map(|p| us_to_secs(p).max(0.0))
                .unwrap_or(self.fallback_pts_secs);
            self.fallback_pts_secs = pts_secs + (out_frames as f64 / f64::from(AUDIO_OUT_RATE));

            out.push(DecodedAudioChunk {
                pts_secs,
                sample_rate: AUDIO_OUT_RATE,
                channels: 2,
                samples,
            });
        }
        Ok(())
    }
}
