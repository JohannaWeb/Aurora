use super::{ensure_ffmpeg_init, to_ff_codec_id};
use crate::media::coded_frame::{CodecConfig, CodedFrame, us_to_secs};
use crate::media::mse::DecodedAudioChunk;
use ffmpeg_next as ffmpeg;
use std::sync::Arc;

const AUDIO_OUT_RATE: u32 = 48_000;

pub(super) struct DirectAudioDecoder {
    pub(super) config: Arc<CodecConfig>,
    codec_ctx: *mut ffmpeg::ffi::AVCodecContext,
    packet: *mut ffmpeg::ffi::AVPacket,
    frame: *mut ffmpeg::ffi::AVFrame,
    resampler: Option<(
        ffmpeg::format::Sample,
        ffmpeg::ChannelLayout,
        u32,
        ffmpeg::software::resampling::Context,
    )>,
    fallback_pts_secs: f64,
}

unsafe impl Send for DirectAudioDecoder {}

impl DirectAudioDecoder {
    pub(super) fn open(config: Arc<CodecConfig>) -> Result<Self, String> {
        if !ensure_ffmpeg_init() {
            return Err("ffmpeg init failed".into());
        }
        unsafe {
            let ff_id = to_ff_codec_id(config.codec_id);
            let codec = ffmpeg::ffi::avcodec_find_decoder(ff_id);
            if codec.is_null() {
                return Err(format!("no FFmpeg audio decoder for {:?}", config.codec_id));
            }
            let ctx = ffmpeg::ffi::avcodec_alloc_context3(codec);
            if ctx.is_null() {
                return Err("avcodec_alloc_context3 audio failed".into());
            }
            (*ctx).time_base = ffmpeg::ffi::AVRational {
                num: 1,
                den: 1_000_000,
            };
            if config.sample_rate > 0 {
                (*ctx).sample_rate = config.sample_rate as std::ffi::c_int;
            }
            if config.channels > 0 {
                ffmpeg::ffi::av_channel_layout_default(
                    &mut (*ctx).ch_layout,
                    config.channels as std::ffi::c_int,
                );
            }
            if !config.extradata.is_empty() {
                let sz = config.extradata.len();
                let pad = ffmpeg::ffi::AV_INPUT_BUFFER_PADDING_SIZE as usize;
                let buf = ffmpeg::ffi::av_mallocz(sz + pad) as *mut u8;
                if buf.is_null() {
                    let mut ctx_mut = ctx;
                    ffmpeg::ffi::avcodec_free_context(&mut ctx_mut);
                    return Err("av_mallocz audio extradata failed".into());
                }
                std::ptr::copy_nonoverlapping(config.extradata.as_ptr(), buf, sz);
                (*ctx).extradata = buf;
                (*ctx).extradata_size = sz as std::ffi::c_int;
            }
            let rc = ffmpeg::ffi::avcodec_open2(ctx, codec, std::ptr::null_mut());
            if rc < 0 {
                let mut ctx_mut = ctx;
                ffmpeg::ffi::avcodec_free_context(&mut ctx_mut);
                return Err(format!(
                    "avcodec_open2 audio {:?} failed: {rc}",
                    config.codec_id
                ));
            }
            let packet = ffmpeg::ffi::av_packet_alloc();
            let frame = ffmpeg::ffi::av_frame_alloc();
            if packet.is_null() || frame.is_null() {
                let mut p = packet;
                let mut f = frame;
                let mut c = ctx;
                ffmpeg::ffi::av_packet_free(&mut p);
                ffmpeg::ffi::av_frame_free(&mut f);
                ffmpeg::ffi::avcodec_free_context(&mut c);
                return Err("audio packet/frame alloc failed".into());
            }
            Ok(Self {
                config,
                codec_ctx: ctx,
                packet,
                frame,
                resampler: None,
                fallback_pts_secs: 0.0,
            })
        }
    }

    pub(super) fn flush(&mut self) {
        unsafe {
            ffmpeg::ffi::avcodec_flush_buffers(self.codec_ctx);
        }
        self.resampler = None;
    }

    pub(super) fn decode_packet(
        &mut self,
        coded: &CodedFrame,
        out: &mut Vec<DecodedAudioChunk>,
    ) -> Result<(), String> {
        unsafe {
            ffmpeg::ffi::av_packet_unref(self.packet);
            let rc = ffmpeg::ffi::av_new_packet(self.packet, coded.data.len() as std::ffi::c_int);
            if rc < 0 {
                return Err(format!("av_new_packet audio failed: {rc}"));
            }
            if !coded.data.is_empty() {
                std::ptr::copy_nonoverlapping(
                    coded.data.as_ptr(),
                    (*self.packet).data,
                    coded.data.len(),
                );
            }
            (*self.packet).pts = coded.pts_us;
            (*self.packet).dts = coded.dts_us;
            (*self.packet).duration = coded.duration_us;

            let mut send_rc = ffmpeg::ffi::avcodec_send_packet(self.codec_ctx, self.packet);
            if send_rc == ffmpeg::ffi::AVERROR(ffmpeg::ffi::EAGAIN) {
                self.drain_frames(out)?;
                send_rc = ffmpeg::ffi::avcodec_send_packet(self.codec_ctx, self.packet);
            }
            ffmpeg::ffi::av_packet_unref(self.packet);
            if send_rc < 0 && send_rc != ffmpeg::ffi::AVERROR(ffmpeg::ffi::EAGAIN) {
                return Err(format!("avcodec_send_packet audio failed: {send_rc}"));
            }
            self.drain_frames(out)
        }
    }

    unsafe fn drain_frames(&mut self, out: &mut Vec<DecodedAudioChunk>) -> Result<(), String> {
        loop {
            let rc = unsafe { ffmpeg::ffi::avcodec_receive_frame(self.codec_ctx, self.frame) };
            if rc < 0 {
                break;
            }
            let mut decoded = ffmpeg::util::frame::Audio::empty();
            let ref_rc = unsafe { ffmpeg::ffi::av_frame_ref(decoded.as_mut_ptr(), self.frame) };
            let pts_us = unsafe {
                let p = (*self.frame).best_effort_timestamp;
                if p != ffmpeg::ffi::AV_NOPTS_VALUE {
                    Some(p)
                } else if (*self.frame).pts != ffmpeg::ffi::AV_NOPTS_VALUE {
                    Some((*self.frame).pts)
                } else {
                    None
                }
            };
            unsafe { ffmpeg::ffi::av_frame_unref(self.frame) };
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
                layout = ffmpeg::ChannelLayout::default(decoded.channels() as i32);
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

            let out_cap =
                ((decoded.samples() as u64 * AUDIO_OUT_RATE as u64) / rate as u64 + 64) as usize;
            let mut resampled = ffmpeg::util::frame::Audio::empty();
            unsafe {
                resampled.alloc(
                    ffmpeg::format::Sample::F32(ffmpeg::format::sample::Type::Packed),
                    out_cap,
                    ffmpeg::ChannelLayout::STEREO,
                );
            }
            self.resampler
                .as_mut()
                .unwrap()
                .3
                .run(&decoded, &mut resampled)
                .map_err(|e| e.to_string())?;

            let out_frames = resampled.samples();
            if out_frames == 0 {
                continue;
            }
            let byte_len = out_frames * 2 * std::mem::size_of::<f32>();
            let raw = &resampled.data(0)[..byte_len.min(resampled.data(0).len())];
            let mut samples = Vec::with_capacity(raw.len() / 4);
            for &chunk in raw.as_chunks::<4>().0 {
                samples.push(f32::from_ne_bytes(chunk));
            }
            let pts_secs = pts_us
                .map(|p| us_to_secs(p).max(0.0))
                .unwrap_or(self.fallback_pts_secs);
            self.fallback_pts_secs = pts_secs + (out_frames as f64 / AUDIO_OUT_RATE as f64);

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

impl Drop for DirectAudioDecoder {
    fn drop(&mut self) {
        unsafe {
            ffmpeg::ffi::av_packet_free(&mut self.packet);
            ffmpeg::ffi::av_frame_free(&mut self.frame);
            ffmpeg::ffi::avcodec_free_context(&mut self.codec_ctx);
        }
    }
}
