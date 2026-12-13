#![deny(clippy::undocumented_unsafe_blocks)]

use super::ffmpeg_raii::{OwnedCodecContext, OwnedFrame, OwnedPacket};
use super::{ensure_ffmpeg_init, to_ff_codec_id};
use crate::media::coded_frame::{CodecConfig, CodecId, CodedFrame, us_to_secs};
use crate::media::mse::{DecodedVideoFrame, VideoFramePixels, YuvColorSpace};
use ffmpeg_next as ffmpeg;
use std::ffi::c_int;
use std::sync::Arc;

/// Direct FFmpeg video decoder confined to its owning decode worker thread.
///
/// Intentionally `!Send` / `!Sync` — created inside `video_producer_loop` and
/// dropped on that same thread via RAII wrappers.
pub(super) struct DirectVideoDecoder {
    pub(super) config: Arc<CodecConfig>,
    codec_ctx: OwnedCodecContext,
    packet: OwnedPacket,
    frame: OwnedFrame,
    scaler: Option<(
        ffmpeg::format::Pixel,
        u32,
        u32,
        ffmpeg::software::scaling::Context,
    )>,
}

impl DirectVideoDecoder {
    pub(super) fn open(config: Arc<CodecConfig>) -> Result<Self, String> {
        if !ensure_ffmpeg_init() {
            return Err("ffmpeg init failed".into());
        }
        let ff_id = to_ff_codec_id(config.codec_id);
        // SAFETY: `avcodec_find_decoder` returns a static immutable codec descriptor or null.
        let codec = unsafe { ffmpeg::ffi::avcodec_find_decoder(ff_id) };
        if codec.is_null() {
            return Err(format!("no FFmpeg decoder found for {:?}", config.codec_id));
        }

        let mut codec_ctx = OwnedCodecContext::alloc(codec)?;
        {
            let ctx = codec_ctx.as_mut_ref();
            ctx.time_base = ffmpeg::ffi::AVRational {
                num: 1,
                den: 1_000_000,
            };
            ctx.thread_count = std::thread::available_parallelism()
                .map(|n| n.get().min(4) as c_int)
                .unwrap_or(2);
            if config.codec_id == CodecId::Vp8 || (config.width > 0 && config.width < 128) {
                ctx.thread_type = ffmpeg::ffi::FF_THREAD_SLICE as c_int;
            }
            if config.width > 0 && config.height > 0 {
                ctx.width = c_int::try_from(config.width)
                    .map_err(|_| format!("invalid video width: {}", config.width))?;
                ctx.height = c_int::try_from(config.height)
                    .map_err(|_| format!("invalid video height: {}", config.height))?;
            }
        }
        codec_ctx.set_extradata(&config.extradata)?;
        codec_ctx
            .open(codec)
            .map_err(|rc| format!("avcodec_open2 video {:?} failed: {rc}", config.codec_id))?;

        let packet = OwnedPacket::alloc()?;
        let frame = OwnedFrame::alloc()?;
        Ok(Self {
            config,
            codec_ctx,
            packet,
            frame,
            scaler: None,
        })
    }

    pub(super) fn flush(&mut self) {
        self.codec_ctx.flush();
    }

    pub(super) fn decode_packet(
        &mut self,
        coded: &CodedFrame,
        out: &mut Vec<DecodedVideoFrame>,
    ) -> Result<(), String> {
        self.packet.fill(
            &coded.data,
            coded.pts_us,
            coded.dts_us,
            coded.duration_us,
            coded.is_keyframe,
        )?;

        let mut send_rc = self.codec_ctx.send_packet(&self.packet);
        if send_rc == ffmpeg::ffi::AVERROR(ffmpeg::ffi::EAGAIN) {
            self.drain_frames(coded.duration_us, out)?;
            send_rc = self.codec_ctx.send_packet(&self.packet);
        }
        self.packet.unref();
        if send_rc < 0 && send_rc != ffmpeg::ffi::AVERROR(ffmpeg::ffi::EAGAIN) {
            return Err(format!("avcodec_send_packet video failed: {send_rc}"));
        }
        self.drain_frames(coded.duration_us, out)
    }

    pub(super) fn send_eof_and_drain(&mut self, out: &mut Vec<DecodedVideoFrame>) {
        let _ = self.codec_ctx.send_eof();
        let _ = self.drain_frames(33_333, out);
    }

    fn drain_frames(
        &mut self,
        fallback_dur_us: i64,
        out: &mut Vec<DecodedVideoFrame>,
    ) -> Result<(), String> {
        loop {
            let rc = self.codec_ctx.receive_frame(&mut self.frame);
            if rc < 0 {
                break;
            }
            let result = self.extract_current_frame(fallback_dur_us);
            self.frame.unref();
            if let Some(decoded) = result? {
                out.push(decoded);
            }
        }
        Ok(())
    }

    fn extract_current_frame(
        &mut self,
        fallback_dur_us: i64,
    ) -> Result<Option<DecodedVideoFrame>, String> {
        let (w, h, raw_fmt, pts_us, dur_us, colorspace, color_range) = {
            let f = self.frame.as_ref();
            let Ok(w) = u32::try_from(f.width) else {
                return Ok(None);
            };
            let Ok(h) = u32::try_from(f.height) else {
                return Ok(None);
            };
            let pts_us = if f.best_effort_timestamp != ffmpeg::ffi::AV_NOPTS_VALUE {
                f.best_effort_timestamp
            } else if f.pts != ffmpeg::ffi::AV_NOPTS_VALUE {
                f.pts
            } else {
                0
            };
            let dur_us = if f.duration > 0 {
                f.duration
            } else {
                fallback_dur_us.max(16_666)
            };
            (w, h, f.format, pts_us, dur_us, f.colorspace, f.color_range)
        };

        // SAFETY: FFmpeg populates `AVFrame.format` with a valid `AVPixelFormat`
        // discriminant (or `AV_PIX_FMT_NONE = -1`).
        let fmt = ffmpeg::format::Pixel::from(unsafe {
            std::mem::transmute::<i32, ffmpeg::ffi::AVPixelFormat>(raw_fmt)
        });
        if w == 0 || h == 0 || fmt == ffmpeg::format::Pixel::None {
            return Ok(None);
        }

        let is_yuv420p = raw_fmt == ffmpeg::ffi::AVPixelFormat::AV_PIX_FMT_YUV420P as i32
            || raw_fmt == ffmpeg::ffi::AVPixelFormat::AV_PIX_FMT_YUVJ420P as i32;

        let pixels = if is_yuv420p {
            let color_space = {
                use ffmpeg::ffi::AVColorSpace;
                match colorspace {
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
                || color_range == ffmpeg::ffi::AVColorRange::AVCOL_RANGE_JPEG;

            let f = self.frame.as_ref();
            let w_us = w as usize;
            let h_us = h as usize;
            let cw = w_us.div_ceil(2);
            let ch = h_us.div_ceil(2);
            // SAFETY: `f` is a decoded YUV420P `AVFrame` owned by `self.frame` whose
            // planes 0..3 hold valid memory for `(w_us, h_us)` and `(cw, ch)` at
            // `f.linesize[i]` (which may be negative for bottom-up layouts).
            let (y_plane, u_plane, v_plane) = unsafe {
                let y = copy_plane(f.data[0], f.linesize[0], w_us, h_us)?;
                let u = copy_plane(f.data[1], f.linesize[1], cw, ch)?;
                let v = copy_plane(f.data[2], f.linesize[2], cw, ch)?;
                (y, u, v)
            };

            VideoFramePixels::Yuv420p {
                y: y_plane.into(),
                u: u_plane.into(),
                v: v_plane.into(),
                color_space,
                full_range,
            }
        } else {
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
            let mut src_view = ffmpeg::util::frame::Video::empty();
            // SAFETY: Both `src_view` and `self.frame` are valid `AVFrame`s on this thread.
            let ref_rc =
                unsafe { ffmpeg::ffi::av_frame_ref(src_view.as_mut_ptr(), self.frame.as_ptr()) };
            if ref_rc != 0 {
                return Err(format!("av_frame_ref video failed: {ref_rc}"));
            }
            self.scaler
                .as_mut()
                .ok_or_else(|| "missing swscale context".to_string())?
                .3
                .run(&src_view, &mut rgba)
                .map_err(|e| e.to_string())?;

            let stride = rgba.stride(0);
            let row_len = (w as usize)
                .checked_mul(4)
                .ok_or_else(|| "RGBA row size overflow".to_string())?;
            let total_bytes = row_len
                .checked_mul(h as usize)
                .ok_or_else(|| "RGBA frame size overflow".to_string())?;
            let data = rgba.data(0);
            let mut rgba_pixels = Vec::with_capacity(total_bytes);
            for row in 0..h as usize {
                let start = row
                    .checked_mul(stride)
                    .ok_or_else(|| "RGBA stride offset overflow".to_string())?;
                let end = start
                    .checked_add(row_len)
                    .ok_or_else(|| "RGBA slice end overflow".to_string())?;
                let slice = data
                    .get(start..end)
                    .ok_or_else(|| "RGBA frame buffer shorter than dimensions".to_string())?;
                rgba_pixels.extend_from_slice(slice);
            }
            VideoFramePixels::Rgba8(peniko::Blob::from(rgba_pixels))
        };

        Ok(Some(DecodedVideoFrame {
            pts_secs: us_to_secs(pts_us).max(0.0),
            duration_secs: us_to_secs(dur_us).max(0.016),
            width: w,
            height: h,
            pixels,
        }))
    }
}

/// Copy a planar FFmpeg image plane into tightly packed `width * height` bytes.
///
/// Supports both positive padded strides and FFmpeg's negative (bottom-up)
/// `linesize` convention, where `ptr` points to the bottom-most row in memory
/// and row `r` lives at `ptr.offset(r * linesize)`.
///
/// # Safety
/// For `width > 0 && height > 0`, `ptr` must be valid for reads of `width`
/// bytes at `ptr.offset(row as isize * linesize as isize)` for every
/// `row in 0..height`, and must not alias the newly allocated `Vec`.
pub(super) unsafe fn copy_plane(
    ptr: *const u8,
    linesize: c_int,
    width: usize,
    height: usize,
) -> Result<Vec<u8>, String> {
    let total = width
        .checked_mul(height)
        .ok_or_else(|| format!("plane size overflow: {width}x{height}"))?;
    if total == 0 {
        return Ok(Vec::new());
    }
    if ptr.is_null() {
        return Err("null plane pointer".into());
    }
    if linesize == 0 {
        return Err("zero plane linesize".into());
    }
    let abs_stride = usize::try_from(linesize.unsigned_abs())
        .map_err(|_| format!("plane stride conversion failed: {linesize}"))?;
    if abs_stride < width {
        return Err(format!(
            "plane stride {abs_stride} is smaller than row width {width}"
        ));
    }

    let stride_isize = isize::try_from(linesize)
        .map_err(|_| format!("plane linesize out of isize range: {linesize}"))?;
    let mut out = vec![0u8; total];
    for row in 0..height {
        let row_isize =
            isize::try_from(row).map_err(|_| format!("plane row index overflow: {row}"))?;
        let src_offset = row_isize
            .checked_mul(stride_isize)
            .ok_or_else(|| "plane source offset overflow".to_string())?;
        let dst_offset = row
            .checked_mul(width)
            .ok_or_else(|| "plane destination offset overflow".to_string())?;
        // SAFETY: Caller guarantees each row `0..height` at `ptr.offset(row * linesize)`
        // is valid for `width` readable bytes; `out` is a freshly allocated disjoint buffer
        // of `width * height` bytes so `dst_offset + width <= total`.
        unsafe {
            let src = ptr.offset(src_offset);
            let dst = out.as_mut_ptr().add(dst_offset);
            std::ptr::copy_nonoverlapping(src, dst, width);
        }
    }
    Ok(out)
}
