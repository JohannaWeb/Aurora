use super::{ensure_ffmpeg_init, to_ff_codec_id};
use crate::media::coded_frame::{CodecConfig, CodecId, CodedFrame, us_to_secs};
use crate::media::mse::{DecodedVideoFrame, VideoFramePixels, YuvColorSpace};
use ffmpeg_next as ffmpeg;
use std::sync::Arc;

pub(super) struct DirectVideoDecoder {
    pub(super) config: Arc<CodecConfig>,
    codec_ctx: *mut ffmpeg::ffi::AVCodecContext,
    packet: *mut ffmpeg::ffi::AVPacket,
    frame: *mut ffmpeg::ffi::AVFrame,
    scaler: Option<(ffmpeg::format::Pixel, u32, u32, ffmpeg::software::scaling::Context)>,
}

unsafe impl Send for DirectVideoDecoder {}

impl DirectVideoDecoder {
    pub(super) fn open(config: Arc<CodecConfig>) -> Result<Self, String> {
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
                return Err(format!(
                    "avcodec_open2 video {:?} failed: {rc}",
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

    pub(super) fn flush(&mut self) {
        unsafe {
            ffmpeg::ffi::avcodec_flush_buffers(self.codec_ctx);
        }
    }

    pub(super) fn decode_packet(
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

    pub(super) fn send_eof_and_drain(&mut self, out: &mut Vec<DecodedVideoFrame>) {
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
                    || unsafe {
                        (*self.frame).color_range == ffmpeg::ffi::AVColorRange::AVCOL_RANGE_JPEG
                    };

                let (y_plane, u_plane, v_plane) = unsafe {
                    let cw = (w as usize).div_ceil(2);
                    let ch = (h as usize).div_ceil(2);
                    let y = copy_plane(
                        (*self.frame).data[0],
                        (*self.frame).linesize[0],
                        w as usize,
                        h as usize,
                    );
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

unsafe fn copy_plane(
    ptr: *const u8,
    linesize: std::ffi::c_int,
    width: usize,
    height: usize,
) -> Vec<u8> {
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

impl Drop for DirectVideoDecoder {
    fn drop(&mut self) {
        unsafe {
            ffmpeg::ffi::av_packet_free(&mut self.packet);
            ffmpeg::ffi::av_frame_free(&mut self.frame);
            ffmpeg::ffi::avcodec_free_context(&mut self.codec_ctx);
        }
    }
}
