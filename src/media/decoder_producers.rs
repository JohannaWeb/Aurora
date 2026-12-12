//! Direct-packet on-demand FFmpeg decoders, bounded Producer threads, and
//! `DisplayingVideoSink` adapted from Ladybird's `LibMedia`.
//!
//! Unlike ad-hoc demuxing (concatenating `[init + segment]` into `avformat`),
//! [`DirectVideoDecoder`] and [`DirectAudioDecoder`] open `AVCodecContext`
//! directly with `CodecConfig.extradata` (`avcC`, `av1C`, `vpcC`,
//! `AudioSpecificConfig`, `OpusHead`, Vorbis headers) and consume elementary
//! [`CodedFrame`] packets pulled on demand from [`TrackBufferDemuxer`].
//!
//! Backpressure keeps at most [`VIDEO_FRAME_QUEUE_CAPACITY`] decoded video
//! frames (~6 frames) and ~0.75 s of decoded audio in memory at any time.

use crate::media::audio::AudioQueue;
#[cfg(feature = "media-ffmpeg")]
use crate::media::coded_frame::{CodecConfig, CodecId, CodedFrame, us_to_secs};
#[cfg(feature = "media-ffmpeg")]
use crate::media::mse::{DecodedAudioChunk, VideoFramePixels, YuvColorSpace};
use crate::media::mse::DecodedVideoFrame;
#[cfg(feature = "media-ffmpeg")]
use crate::media::track_buffer::DemuxError;
use crate::media::track_buffer::TrackBufferDemuxer;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};

#[cfg(feature = "media-ffmpeg")]
use ffmpeg_next as ffmpeg;

/// Bounded decoded video frame queue size (backpressures decoder thread).
const VIDEO_FRAME_QUEUE_CAPACITY: usize = 6;

/// Target audio pre-buffer ahead of playback before the audio producer pauses decoding.
#[cfg(feature = "media-ffmpeg")]
const AUDIO_PREBUFFER_SECS: f64 = 0.75;

#[cfg(feature = "media-ffmpeg")]
fn ensure_ffmpeg_init() -> bool {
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
fn to_ff_codec_id(id: CodecId) -> ffmpeg::ffi::AVCodecID {
    use ffmpeg::ffi::AVCodecID;
    match id {
        CodecId::H264 => AVCodecID::AV_CODEC_ID_H264,
        CodecId::Vp8 => AVCodecID::AV_CODEC_ID_VP8,
        CodecId::Vp9 => AVCodecID::AV_CODEC_ID_VP9,
        CodecId::Av1 => AVCodecID::AV_CODEC_ID_AV1,
        CodecId::Aac => AVCodecID::AV_CODEC_ID_AAC,
        CodecId::Opus => AVCodecID::AV_CODEC_ID_OPUS,
        CodecId::Vorbis => AVCodecID::AV_CODEC_ID_VORBIS,
    }
}

// ---------------------------------------------------------------------------
// DirectVideoDecoder (raw AVCodecContext fed CodedFrame packets directly)
// ---------------------------------------------------------------------------

#[cfg(feature = "media-ffmpeg")]
struct DirectVideoDecoder {
    config: Arc<CodecConfig>,
    codec_ctx: *mut ffmpeg::ffi::AVCodecContext,
    packet: *mut ffmpeg::ffi::AVPacket,
    frame: *mut ffmpeg::ffi::AVFrame,
    scaler: Option<(ffmpeg::format::Pixel, u32, u32, ffmpeg::software::scaling::Context)>,
}

#[cfg(feature = "media-ffmpeg")]
unsafe impl Send for DirectVideoDecoder {}

#[cfg(feature = "media-ffmpeg")]
impl DirectVideoDecoder {
    fn open(config: Arc<CodecConfig>) -> Result<Self, String> {
        if !ensure_ffmpeg_init() {
            return Err("ffmpeg init failed".into());
        }
        unsafe {
            let ff_id = to_ff_codec_id(config.codec_id);
            let codec = ffmpeg::ffi::avcodec_find_decoder(ff_id);
            if codec.is_null() {
                return Err(format!("no FFmpeg decoder found for {:?}", config.codec_id));
            }
            let ctx = ffmpeg::ffi::avcodec_alloc_context3(codec);
            if ctx.is_null() {
                return Err("avcodec_alloc_context3 failed".into());
            }
            (*ctx).time_base = ffmpeg::ffi::AVRational {
                num: 1,
                den: 1_000_000,
            };
            let threads = std::thread::available_parallelism()
                .map(|n| n.get().min(4) as std::ffi::c_int)
                .unwrap_or(2);
            (*ctx).thread_count = threads;
            // Use slice-only threading for VP8 and tiny clips (<128px) so 1-2 frame
            // streams emit immediately without frame-threading delay; allow full
            // frame+slice multithreading for normal AV1/VP9/H.264 video playback.
            if config.codec_id == CodecId::Vp8 || (config.width > 0 && config.width < 128) {
                (*ctx).thread_type = ffmpeg::ffi::FF_THREAD_SLICE as std::ffi::c_int;
            }
            if config.width > 0 && config.height > 0 {
                (*ctx).width = config.width as std::ffi::c_int;
                (*ctx).height = config.height as std::ffi::c_int;
            }
            if !config.extradata.is_empty() {
                let sz = config.extradata.len();
                let pad = ffmpeg::ffi::AV_INPUT_BUFFER_PADDING_SIZE as usize;
                let buf = ffmpeg::ffi::av_mallocz(sz + pad) as *mut u8;
                if buf.is_null() {
                    let mut ctx_mut = ctx;
                    ffmpeg::ffi::avcodec_free_context(&mut ctx_mut);
                    return Err("av_mallocz extradata failed".into());
                }
                std::ptr::copy_nonoverlapping(config.extradata.as_ptr(), buf, sz);
                (*ctx).extradata = buf;
                (*ctx).extradata_size = sz as std::ffi::c_int;
            }
            let rc = ffmpeg::ffi::avcodec_open2(ctx, codec, std::ptr::null_mut());
            if rc < 0 {
                let mut ctx_mut = ctx;
                ffmpeg::ffi::avcodec_free_context(&mut ctx_mut);
                return Err(format!("avcodec_open2 video {:?} failed: {rc}", config.codec_id));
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
                return Err("av_packet_alloc / av_frame_alloc failed".into());
            }
            Ok(Self {
                config,
                codec_ctx: ctx,
                packet,
                frame,
                scaler: None,
            })
        }
    }

    fn flush(&mut self) {
        unsafe {
            ffmpeg::ffi::avcodec_flush_buffers(self.codec_ctx);
        }
    }

    fn decode_packet(
        &mut self,
        coded: &CodedFrame,
        out: &mut Vec<DecodedVideoFrame>,
    ) -> Result<(), String> {
        unsafe {
            ffmpeg::ffi::av_packet_unref(self.packet);
            let rc = ffmpeg::ffi::av_new_packet(self.packet, coded.data.len() as std::ffi::c_int);
            if rc < 0 {
                return Err(format!("av_new_packet failed: {rc}"));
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
            if coded.is_keyframe {
                (*self.packet).flags |= ffmpeg::ffi::AV_PKT_FLAG_KEY;
            }

            // Retry once if FFmpeg signals EAGAIN (output buffer full): drain pending
            // frames first so reference packets are never silently dropped.
            let mut send_rc = ffmpeg::ffi::avcodec_send_packet(self.codec_ctx, self.packet);
            if send_rc == ffmpeg::ffi::AVERROR(ffmpeg::ffi::EAGAIN) {
                self.drain_frames(coded.duration_us, out)?;
                send_rc = ffmpeg::ffi::avcodec_send_packet(self.codec_ctx, self.packet);
            }
            ffmpeg::ffi::av_packet_unref(self.packet);
            if send_rc < 0 && send_rc != ffmpeg::ffi::AVERROR(ffmpeg::ffi::EAGAIN) {
                return Err(format!("avcodec_send_packet video failed: {send_rc}"));
            }
            self.drain_frames(coded.duration_us, out)
        }
    }

    fn send_eof_and_drain(&mut self, out: &mut Vec<DecodedVideoFrame>) {
        unsafe {
            let _ = ffmpeg::ffi::avcodec_send_packet(self.codec_ctx, std::ptr::null());
            let _ = self.drain_frames(33_333, out);
        }
    }

    unsafe fn drain_frames(
        &mut self,
        fallback_dur_us: i64,
        out: &mut Vec<DecodedVideoFrame>,
    ) -> Result<(), String> {
        loop {
            let rc = unsafe { ffmpeg::ffi::avcodec_receive_frame(self.codec_ctx, self.frame) };
            if rc < 0 {
                break;
            }
            let w = unsafe { (*self.frame).width } as u32;
            let h = unsafe { (*self.frame).height } as u32;
            let raw_fmt = unsafe { (*self.frame).format };
            let fmt = ffmpeg::format::Pixel::from(unsafe {
                std::mem::transmute::<i32, ffmpeg::ffi::AVPixelFormat>(raw_fmt)
            });
            if w == 0 || h == 0 || fmt == ffmpeg::format::Pixel::None {
                unsafe { ffmpeg::ffi::av_frame_unref(self.frame) };
                continue;
            }

            let pts_us = unsafe {
                let p = (*self.frame).best_effort_timestamp;
                if p != ffmpeg::ffi::AV_NOPTS_VALUE {
                    p
                } else if (*self.frame).pts != ffmpeg::ffi::AV_NOPTS_VALUE {
                    (*self.frame).pts
                } else {
                    0
                }
            };
            let dur_us = unsafe {
                let d = (*self.frame).duration;
                if d > 0 { d } else { fallback_dur_us.max(16_666) }
            };

            let is_yuv420p = raw_fmt == ffmpeg::ffi::AVPixelFormat::AV_PIX_FMT_YUV420P as i32
                || raw_fmt == ffmpeg::ffi::AVPixelFormat::AV_PIX_FMT_YUVJ420P as i32;

            let pixels = if is_yuv420p {
                // Zero-swscale fast path: extract tightly packed planar Y, U, V bytes
                // directly for GPU wgpu YUV420P -> RGBA8 conversion.
                let color_space = unsafe {
                    use ffmpeg::ffi::AVColorSpace;
                    match (*self.frame).colorspace {
                        AVColorSpace::AVCOL_SPC_BT709 => YuvColorSpace::Bt709,
                        AVColorSpace::AVCOL_SPC_BT2020_NCL | AVColorSpace::AVCOL_SPC_BT2020_CL => {
                            YuvColorSpace::Bt2020
                        }
                        AVColorSpace::AVCOL_SPC_BT470BG | AVColorSpace::AVCOL_SPC_SMPTE170M => {
                            YuvColorSpace::Bt601
                        }
                        _ if h >= 720 => YuvColorSpace::Bt709,
                        _ => YuvColorSpace::Bt601,
                    }
                };
                let full_range = raw_fmt == ffmpeg::ffi::AVPixelFormat::AV_PIX_FMT_YUVJ420P as i32
                    || unsafe { (*self.frame).color_range == ffmpeg::ffi::AVColorRange::AVCOL_RANGE_JPEG };

                let (y_plane, u_plane, v_plane) = unsafe {
                    let cw = (w as usize).div_ceil(2);
                    let ch = (h as usize).div_ceil(2);
                    let y = copy_plane((*self.frame).data[0], (*self.frame).linesize[0], w as usize, h as usize);
                    let u = copy_plane((*self.frame).data[1], (*self.frame).linesize[1], cw, ch);
                    let v = copy_plane((*self.frame).data[2], (*self.frame).linesize[2], cw, ch);
                    (y, u, v)
                };
                unsafe { ffmpeg::ffi::av_frame_unref(self.frame) };

                VideoFramePixels::Yuv420p {
                    y: y_plane.into(),
                    u: u_plane.into(),
                    v: v_plane.into(),
                    color_space,
                    full_range,
                }
            } else {
                // Fallback for non-YUV420P formats (e.g. 10-bit, 4:4:4, RGB).
                let needs_scaler = match &self.scaler {
                    Some((sf, sw, sh, _)) => *sf != fmt || *sw != w || *sh != h,
                    None => true,
                };
                if needs_scaler {
                    let ctx = ffmpeg::software::scaling::Context::get(
                        fmt,
                        w,
                        h,
                        ffmpeg::format::Pixel::RGBA,
                        w,
                        h,
                        ffmpeg::software::scaling::Flags::BILINEAR,
                    )
                    .map_err(|e| e.to_string())?;
                    self.scaler = Some((fmt, w, h, ctx));
                }

                let mut rgba = ffmpeg::util::frame::Video::empty();
                unsafe {
                    let mut src_view = ffmpeg::util::frame::Video::empty();
                    let ref_rc = ffmpeg::ffi::av_frame_ref(src_view.as_mut_ptr(), self.frame);
                    if ref_rc == 0 {
                        self.scaler
                            .as_mut()
                            .unwrap()
                            .3
                            .run(&src_view, &mut rgba)
                            .map_err(|e| e.to_string())?;
                    }
                    ffmpeg::ffi::av_frame_unref(self.frame);
                }

                let stride = rgba.stride(0);
                let row_len = w as usize * 4;
                let data = rgba.data(0);
                let mut rgba_pixels = Vec::with_capacity(row_len * h as usize);
                for row in 0..h as usize {
                    let start = row * stride;
                    rgba_pixels.extend_from_slice(&data[start..start + row_len]);
                }
                VideoFramePixels::Rgba8(peniko::Blob::from(rgba_pixels))
            };

            out.push(DecodedVideoFrame {
                pts_secs: us_to_secs(pts_us).max(0.0),
                duration_secs: us_to_secs(dur_us).max(0.016),
                width: w,
                height: h,
                pixels,
            });
        }
        Ok(())
    }
}

#[cfg(feature = "media-ffmpeg")]
unsafe fn copy_plane(ptr: *const u8, linesize: std::ffi::c_int, width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0u8; width * height];
    if ptr.is_null() || linesize <= 0 {
        return out;
    }
    let stride = linesize as usize;
    for row in 0..height {
        unsafe {
            let src = ptr.add(row * stride);
            let dst = out.as_mut_ptr().add(row * width);
            std::ptr::copy_nonoverlapping(src, dst, width);
        }
    }
    out
}

#[cfg(feature = "media-ffmpeg")]
impl Drop for DirectVideoDecoder {
    fn drop(&mut self) {
        unsafe {
            ffmpeg::ffi::av_packet_free(&mut self.packet);
            ffmpeg::ffi::av_frame_free(&mut self.frame);
            ffmpeg::ffi::avcodec_free_context(&mut self.codec_ctx);
        }
    }
}

// ---------------------------------------------------------------------------
// DirectAudioDecoder (raw AVCodecContext + swresample -> stereo f32 @ 48 kHz)
// ---------------------------------------------------------------------------

#[cfg(feature = "media-ffmpeg")]
const AUDIO_OUT_RATE: u32 = 48_000;

#[cfg(feature = "media-ffmpeg")]
struct DirectAudioDecoder {
    config: Arc<CodecConfig>,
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

#[cfg(feature = "media-ffmpeg")]
unsafe impl Send for DirectAudioDecoder {}

#[cfg(feature = "media-ffmpeg")]
impl DirectAudioDecoder {
    fn open(config: Arc<CodecConfig>) -> Result<Self, String> {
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
                return Err(format!("avcodec_open2 audio {:?} failed: {rc}", config.codec_id));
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

    fn flush(&mut self) {
        unsafe {
            ffmpeg::ffi::avcodec_flush_buffers(self.codec_ctx);
        }
        self.resampler = None;
    }

    fn decode_packet(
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

#[cfg(feature = "media-ffmpeg")]
impl Drop for DirectAudioDecoder {
    fn drop(&mut self) {
        unsafe {
            ffmpeg::ffi::av_packet_free(&mut self.packet);
            ffmpeg::ffi::av_frame_free(&mut self.frame);
            ffmpeg::ffi::avcodec_free_context(&mut self.codec_ctx);
        }
    }
}

// ---------------------------------------------------------------------------
// VideoProducer (bounded on-demand decode thread pulling from TrackBufferDemuxer)
// ---------------------------------------------------------------------------

struct VideoProducerState {
    queue: VecDeque<DecodedVideoFrame>,
    pending_seek_us: Option<i64>,
    exit: bool,
    total_decoded: u64,
    in_flight_first_frame: bool,
}

pub(crate) struct VideoProducer {
    demuxer: TrackBufferDemuxer,
    state: Arc<(Mutex<VideoProducerState>, Condvar)>,
}

impl VideoProducer {
    pub(crate) fn spawn(demuxer: TrackBufferDemuxer) -> Self {
        let state = Arc::new((
            Mutex::new(VideoProducerState {
                queue: VecDeque::with_capacity(VIDEO_FRAME_QUEUE_CAPACITY),
                pending_seek_us: None,
                exit: false,
                total_decoded: 0,
                in_flight_first_frame: cfg!(feature = "media-ffmpeg"),
            }),
            Condvar::new(),
        ));

        #[cfg(feature = "media-ffmpeg")]
        {
            let worker_state = Arc::clone(&state);
            let worker_demux = demuxer.clone();
            let _ = std::thread::Builder::new()
                .name("aurora-vid-dec".into())
                .spawn(move || video_producer_loop(worker_demux, worker_state));
        }

        Self { demuxer, state }
    }

    pub(crate) fn pull(&self) -> Option<DecodedVideoFrame> {
        let mut st = self.state.0.lock().unwrap();
        let frame = st.queue.pop_front();
        if frame.is_some() {
            self.state.1.notify_all();
        }
        frame
    }

    pub(crate) fn seek(&self, target_us: i64) {
        {
            let mut st = self.state.0.lock().unwrap();
            st.pending_seek_us = Some(target_us);
            st.queue.clear();
        }
        self.demuxer.abort_blocking_reads();
        self.state.1.notify_all();
    }

    pub(crate) fn total_decoded(&self) -> u64 {
        self.state.0.lock().unwrap().total_decoded
    }

    pub(crate) fn awaiting_first_frame(&self) -> bool {
        let st = self.state.0.lock().unwrap();
        st.in_flight_first_frame && st.total_decoded == 0 && self.demuxer.frame_count() > 0
    }

    pub(crate) fn has_queued_frames(&self) -> bool {
        !self.state.0.lock().unwrap().queue.is_empty()
    }

    pub(crate) fn notify_playback_position(&self, current_time_us: i64) {
        #[cfg(feature = "media-ffmpeg")]
        self.demuxer.bridge_gap_if_reached(current_time_us);
        #[cfg(not(feature = "media-ffmpeg"))]
        let _ = current_time_us;
    }
}

impl Drop for VideoProducer {
    fn drop(&mut self) {
        {
            let mut st = self.state.0.lock().unwrap();
            st.exit = true;
        }
        self.demuxer.abort_blocking_reads();
        self.state.1.notify_all();
    }
}

#[cfg(feature = "media-ffmpeg")]
fn video_producer_loop(
    demuxer: TrackBufferDemuxer,
    state: Arc<(Mutex<VideoProducerState>, Condvar)>,
) {
    let mut decoder: Option<DirectVideoDecoder> = None;
    let mut skip_before_secs: Option<f64> = None;
    let mut decoded_batch = Vec::new();

    loop {
        // 1. Check exit, seek, and backpressure.
        let seek_target = {
            let mut st = state.0.lock().unwrap();
            loop {
                if st.exit {
                    return;
                }
                if let Some(t) = st.pending_seek_us.take() {
                    break Some(t);
                }
                if st.queue.len() < VIDEO_FRAME_QUEUE_CAPACITY {
                    break None;
                }
                st = state.1.wait(st).unwrap();
            }
        };

        if let Some(target_us) = seek_target {
            demuxer.reset_abort();
            let _ = demuxer.seek_to_most_recent_keyframe(target_us);
            if let Some(dec) = decoder.as_mut() {
                dec.flush();
            }
            skip_before_secs = Some((us_to_secs(target_us) - 0.02).max(0.0));
        }

        // 2. Pull next coded frame from TrackBufferDemuxer.
        let coded = match demuxer.get_next_sample() {
            Ok(f) => f,
            Err(DemuxError::Aborted) => {
                demuxer.reset_abort();
                continue;
            }
            Err(DemuxError::EndOfStream) => {
                if let Some(dec) = decoder.as_mut() {
                    decoded_batch.clear();
                    dec.send_eof_and_drain(&mut decoded_batch);
                    // Flush FFmpeg out of permanent AVERROR_EOF state so subsequent
                    // appends (after MediaSource reopen) or seeks decode cleanly.
                    dec.flush();
                    enqueue_video_batch(&state, &mut decoded_batch, &mut skip_before_secs);
                }
                // Wait for a seek or new data or exit.
                let mut st = state.0.lock().unwrap();
                st.in_flight_first_frame = false;
                if !st.exit && st.pending_seek_us.is_none() {
                    let _ = state.1.wait_timeout(st, std::time::Duration::from_millis(50));
                }
                continue;
            }
        };

        // 3. Reopen AVCodecContext seamlessly if CodecConfig changed (quality switch / changeType).
        let need_reopen = match &decoder {
            Some(d) => !Arc::ptr_eq(&d.config, &coded.codec_config) && *d.config != *coded.codec_config,
            None => true,
        };
        if need_reopen {
            if let Some(mut old) = decoder.take() {
                decoded_batch.clear();
                old.send_eof_and_drain(&mut decoded_batch);
                enqueue_video_batch(&state, &mut decoded_batch, &mut skip_before_secs);
            }
            match DirectVideoDecoder::open(Arc::clone(&coded.codec_config)) {
                Ok(d) => decoder = Some(d),
                Err(err) => {
                    log::warn!(target: "aurora::media", "[MEDIA] video decoder open failed: {err}");
                    let mut st = state.0.lock().unwrap();
                    st.in_flight_first_frame = false;
                    continue;
                }
            }
        }

        // 4. Decode coded frame packet directly!
        decoded_batch.clear();
        if let Some(dec) = decoder.as_mut()
            && let Err(err) = dec.decode_packet(&coded, &mut decoded_batch)
        {
            log::debug!(target: "aurora::media", "[MEDIA] video packet skipped: {err}");
        }
        enqueue_video_batch(&state, &mut decoded_batch, &mut skip_before_secs);
    }
}

#[cfg(feature = "media-ffmpeg")]
fn enqueue_video_batch(
    state: &Arc<(Mutex<VideoProducerState>, Condvar)>,
    batch: &mut Vec<DecodedVideoFrame>,
    skip_before_secs: &mut Option<f64>,
) {
    if batch.is_empty() {
        return;
    }
    let mut st = state.0.lock().unwrap();
    for frame in batch.drain(..) {
        if let Some(cutoff) = *skip_before_secs {
            if frame.pts_secs + frame.duration_secs <= cutoff {
                continue;
            }
            *skip_before_secs = None;
        }
        st.total_decoded += 1;
        st.in_flight_first_frame = false;
        st.queue.push_back(frame);
    }
}

// ---------------------------------------------------------------------------
// AudioProducer (on-demand decode thread feeding AudioSink with backpressure)
// ---------------------------------------------------------------------------

struct AudioProducerState {
    pending_seek_us: Option<i64>,
    exit: bool,
}

pub(crate) struct AudioProducer {
    demuxer: TrackBufferDemuxer,
    state: Arc<(Mutex<AudioProducerState>, Condvar)>,
}

impl AudioProducer {
    pub(crate) fn spawn(demuxer: TrackBufferDemuxer, audio_queue: Arc<Mutex<AudioQueue>>) -> Self {
        let state = Arc::new((
            Mutex::new(AudioProducerState {
                pending_seek_us: None,
                exit: false,
            }),
            Condvar::new(),
        ));

        #[cfg(feature = "media-ffmpeg")]
        {
            let worker_state = Arc::clone(&state);
            let worker_demux = demuxer.clone();
            let _ = std::thread::Builder::new()
                .name("aurora-aud-dec".into())
                .spawn(move || audio_producer_loop(worker_demux, audio_queue, worker_state));
        }
        #[cfg(not(feature = "media-ffmpeg"))]
        let _ = audio_queue;

        Self { demuxer, state }
    }

    pub(crate) fn seek(&self, target_us: i64) {
        {
            let mut st = self.state.0.lock().unwrap();
            st.pending_seek_us = Some(target_us);
        }
        self.demuxer.abort_blocking_reads();
        self.state.1.notify_all();
    }

    pub(crate) fn notify_playback_position(&self, current_time_us: i64) {
        #[cfg(feature = "media-ffmpeg")]
        self.demuxer.bridge_gap_if_reached(current_time_us);
        #[cfg(not(feature = "media-ffmpeg"))]
        let _ = current_time_us;
    }
}

impl Drop for AudioProducer {
    fn drop(&mut self) {
        {
            let mut st = self.state.0.lock().unwrap();
            st.exit = true;
        }
        self.demuxer.abort_blocking_reads();
        self.state.1.notify_all();
    }
}

#[cfg(feature = "media-ffmpeg")]
fn audio_producer_loop(
    demuxer: TrackBufferDemuxer,
    audio_queue: Arc<Mutex<AudioQueue>>,
    state: Arc<(Mutex<AudioProducerState>, Condvar)>,
) {
    let mut decoder: Option<DirectAudioDecoder> = None;
    let mut chunks = Vec::new();

    loop {
        let seek_target = {
            let mut st = state.0.lock().unwrap();
            if st.exit {
                return;
            }
            st.pending_seek_us.take()
        };

        if let Some(target_us) = seek_target {
            demuxer.reset_abort();
            let _ = demuxer.seek_to_most_recent_keyframe(target_us);
            if let Some(dec) = decoder.as_mut() {
                dec.flush();
            }
        }

        // Backpressure when AudioSink already has >= 0.75s queued.
        let buffered = audio_queue.lock().map(|q| q.queued_secs()).unwrap_or(0.0);
        if buffered >= AUDIO_PREBUFFER_SECS {
            let st = state.0.lock().unwrap();
            if st.exit {
                return;
            }
            if st.pending_seek_us.is_none() {
                let _ = state.1.wait_timeout(st, std::time::Duration::from_millis(25));
            }
            continue;
        }

        let coded = match demuxer.get_next_sample() {
            Ok(f) => f,
            Err(DemuxError::Aborted) => {
                demuxer.reset_abort();
                continue;
            }
            Err(DemuxError::EndOfStream) => {
                let st = state.0.lock().unwrap();
                if st.exit {
                    return;
                }
                if st.pending_seek_us.is_none() {
                    let _ = state.1.wait_timeout(st, std::time::Duration::from_millis(50));
                }
                continue;
            }
        };

        let need_reopen = match &decoder {
            Some(d) => !Arc::ptr_eq(&d.config, &coded.codec_config) && *d.config != *coded.codec_config,
            None => true,
        };
        if need_reopen {
            match DirectAudioDecoder::open(Arc::clone(&coded.codec_config)) {
                Ok(d) => decoder = Some(d),
                Err(err) => {
                    log::warn!(target: "aurora::media", "[MEDIA] audio decoder open failed: {err}");
                    continue;
                }
            }
        }

        chunks.clear();
        if let Some(dec) = decoder.as_mut()
            && let Err(err) = dec.decode_packet(&coded, &mut chunks)
        {
            log::debug!(target: "aurora::media", "[MEDIA] audio packet skipped: {err}");
        }
        if !chunks.is_empty()
            && let Ok(mut q) = audio_queue.lock()
        {
            q.push_chunks(std::mem::take(&mut chunks));
        }
    }
}

// ---------------------------------------------------------------------------
// DisplayingVideoSink (Ladybird's pull-based video presentation sink)
// ---------------------------------------------------------------------------

#[derive(Default)]
pub(crate) struct DisplayingVideoSink {
    current_frame: Option<DecodedVideoFrame>,
    next_frame: Option<DecodedVideoFrame>,
    dropped_frames: u64,
}

impl DisplayingVideoSink {
    /// Pull decoded frames from `producer` up to `current_time_secs`, dropping
    /// any late frames behind the master clock, and return `Some(frame)` when
    /// the displayed frame changed.
    pub(crate) fn update(
        &mut self,
        producer: &VideoProducer,
        current_time_secs: f64,
    ) -> Option<DecodedVideoFrame> {
        let mut changed = false;

        loop {
            if self.next_frame.is_none() {
                self.next_frame = producer.pull();
            }
            let Some(next) = self.next_frame.as_ref() else {
                break;
            };
            // Always present the very first decoded frame immediately (even at t=0 or paused).
            if self.current_frame.is_none() {
                self.current_frame = self.next_frame.take();
                changed = true;
                continue;
            }
            if next.pts_secs > current_time_secs + 0.004 {
                break;
            }
            // Frame is due! Check if it's already late and a newer frame is waiting.
            let frame_end = next.pts_secs + next.duration_secs * 1.5;
            if current_time_secs > frame_end
                && let Some(newer) = producer.pull()
            {
                self.dropped_frames += 1;
                self.next_frame = Some(newer);
                continue;
            }
            self.current_frame = self.next_frame.take();
            changed = true;
        }

        if changed {
            self.current_frame.clone()
        } else {
            None
        }
    }

    pub(crate) fn clear_for_seek(&mut self) {
        self.current_frame = None;
        self.next_frame = None;
    }

    pub(crate) fn current_frame(&self) -> Option<DecodedVideoFrame> {
        self.current_frame.clone()
    }

    pub(crate) fn dropped_frames(&self) -> u64 {
        self.dropped_frames
    }
}
