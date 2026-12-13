//! Private RAII wrappers over FFmpeg C allocations so every allocation has a
//! single owner and destructor, even on early initialization failure.

#![deny(clippy::undocumented_unsafe_blocks)]

use ffmpeg_next as ffmpeg;
use std::ffi::c_int;
use std::ptr::NonNull;

/// Owned `AVCodecContext` freed via `avcodec_free_context` on drop.
pub(super) struct OwnedCodecContext {
    ptr: NonNull<ffmpeg::ffi::AVCodecContext>,
}

impl OwnedCodecContext {
    pub(super) fn alloc(codec: *const ffmpeg::ffi::AVCodec) -> Result<Self, String> {
        // SAFETY: `codec` is a static descriptor returned by `avcodec_find_decoder`
        // (or null, which FFmpeg handles); `avcodec_alloc_context3` allocates a fresh
        // context owned exclusively by this wrapper on the calling thread.
        let raw = unsafe { ffmpeg::ffi::avcodec_alloc_context3(codec) };
        let ptr = NonNull::new(raw).ok_or_else(|| "avcodec_alloc_context3 failed".to_string())?;
        Ok(Self { ptr })
    }

    pub(super) fn as_mut_ref(&mut self) -> &mut ffmpeg::ffi::AVCodecContext {
        // SAFETY: `self.ptr` is non-null, properly aligned, and exclusively owned
        // by `&mut self` (not `Send`/`Sync`, confined to the decoder thread).
        unsafe { self.ptr.as_mut() }
    }

    pub(super) fn set_extradata(&mut self, extradata: &[u8]) -> Result<(), String> {
        if extradata.is_empty() {
            return Ok(());
        }
        let sz = extradata.len();
        let sz_cint =
            c_int::try_from(sz).map_err(|_| format!("codec extradata too large: {sz} bytes"))?;
        let pad = usize::try_from(ffmpeg::ffi::AV_INPUT_BUFFER_PADDING_SIZE)
            .map_err(|_| "invalid AV_INPUT_BUFFER_PADDING_SIZE".to_string())?;
        let alloc_sz = sz
            .checked_add(pad)
            .ok_or_else(|| "extradata allocation size overflow".to_string())?;

        // SAFETY: `av_mallocz` allocates `alloc_sz` zeroed bytes; on non-null return
        // we copy `sz <= alloc_sz` bytes from `extradata` (non-overlapping with fresh
        // FFmpeg heap memory) and transfer ownership to `AVCodecContext`, which frees
        // `extradata` inside `avcodec_free_context`.
        unsafe {
            let buf = ffmpeg::ffi::av_mallocz(alloc_sz) as *mut u8;
            if buf.is_null() {
                return Err("av_mallocz extradata failed".into());
            }
            std::ptr::copy_nonoverlapping(extradata.as_ptr(), buf, sz);
            let ctx = self.ptr.as_mut();
            if !ctx.extradata.is_null() {
                ffmpeg::ffi::av_freep(&mut ctx.extradata as *mut *mut u8 as *mut std::ffi::c_void);
            }
            ctx.extradata = buf;
            ctx.extradata_size = sz_cint;
        }
        Ok(())
    }

    pub(super) fn open(&mut self, codec: *const ffmpeg::ffi::AVCodec) -> Result<(), c_int> {
        // SAFETY: `self.ptr` is an exclusively owned allocated context and `codec`
        // matches the decoder used to allocate it; no dictionary options are passed.
        let rc =
            unsafe { ffmpeg::ffi::avcodec_open2(self.ptr.as_ptr(), codec, std::ptr::null_mut()) };
        if rc < 0 { Err(rc) } else { Ok(()) }
    }

    pub(super) fn flush(&mut self) {
        // SAFETY: `self.ptr` is an exclusively owned opened codec context.
        unsafe {
            ffmpeg::ffi::avcodec_flush_buffers(self.ptr.as_ptr());
        }
    }

    pub(super) fn send_packet(&mut self, packet: &OwnedPacket) -> c_int {
        // SAFETY: Both `self.ptr` and `packet.ptr` are valid, exclusively accessed on
        // the decoder thread, and FFmpeg does not retain the `AVPacket` struct pointer.
        unsafe { ffmpeg::ffi::avcodec_send_packet(self.ptr.as_ptr(), packet.ptr.as_ptr()) }
    }

    pub(super) fn send_eof(&mut self) -> c_int {
        // SAFETY: Passing a null packet signals EOF/drain on a valid opened context.
        unsafe { ffmpeg::ffi::avcodec_send_packet(self.ptr.as_ptr(), std::ptr::null()) }
    }

    pub(super) fn receive_frame(&mut self, frame: &mut OwnedFrame) -> c_int {
        // SAFETY: Both `self.ptr` and `frame.ptr` are valid, disjoint, and exclusively
        // borrowed by `&mut self` and `&mut frame`.
        unsafe { ffmpeg::ffi::avcodec_receive_frame(self.ptr.as_ptr(), frame.ptr.as_mut()) }
    }
}

impl Drop for OwnedCodecContext {
    fn drop(&mut self) {
        let mut raw = self.ptr.as_ptr();
        // SAFETY: `raw` was allocated by `avcodec_alloc_context3` and has single
        // ownership in `self`; `avcodec_free_context` frees the context and extradata.
        unsafe {
            ffmpeg::ffi::avcodec_free_context(&mut raw);
        }
    }
}

/// Owned `AVPacket` freed via `av_packet_free` on drop.
pub(super) struct OwnedPacket {
    ptr: NonNull<ffmpeg::ffi::AVPacket>,
}

impl OwnedPacket {
    pub(super) fn alloc() -> Result<Self, String> {
        // SAFETY: `av_packet_alloc` allocates a fresh `AVPacket` owned by this wrapper.
        let raw = unsafe { ffmpeg::ffi::av_packet_alloc() };
        let ptr = NonNull::new(raw).ok_or_else(|| "av_packet_alloc failed".to_string())?;
        Ok(Self { ptr })
    }

    pub(super) fn unref(&mut self) {
        // SAFETY: `self.ptr` is a valid exclusively owned `AVPacket`.
        unsafe {
            ffmpeg::ffi::av_packet_unref(self.ptr.as_ptr());
        }
    }

    pub(super) fn fill(
        &mut self,
        data: &[u8],
        pts: i64,
        dts: i64,
        duration: i64,
        is_keyframe: bool,
    ) -> Result<(), String> {
        let len_cint = c_int::try_from(data.len())
            .map_err(|_| format!("packet payload too large: {} bytes", data.len()))?;
        self.unref();
        // SAFETY: `self.ptr` is exclusively owned; `av_new_packet` allocates a buffer
        // of at least `data.len()` bytes in `pkt.data`, which is disjoint from `data`.
        unsafe {
            let rc = ffmpeg::ffi::av_new_packet(self.ptr.as_ptr(), len_cint);
            if rc < 0 {
                return Err(format!("av_new_packet failed: {rc}"));
            }
            let pkt = self.ptr.as_mut();
            if !data.is_empty() {
                std::ptr::copy_nonoverlapping(data.as_ptr(), pkt.data, data.len());
            }
            pkt.pts = pts;
            pkt.dts = dts;
            pkt.duration = duration;
            if is_keyframe {
                pkt.flags |= ffmpeg::ffi::AV_PKT_FLAG_KEY;
            }
        }
        Ok(())
    }
}

impl Drop for OwnedPacket {
    fn drop(&mut self) {
        let mut raw = self.ptr.as_ptr();
        // SAFETY: `raw` was allocated by `av_packet_alloc` and is owned solely by `self`.
        unsafe {
            ffmpeg::ffi::av_packet_free(&mut raw);
        }
    }
}

/// Owned `AVFrame` freed via `av_frame_free` on drop.
pub(super) struct OwnedFrame {
    ptr: NonNull<ffmpeg::ffi::AVFrame>,
}

impl OwnedFrame {
    pub(super) fn alloc() -> Result<Self, String> {
        // SAFETY: `av_frame_alloc` allocates a fresh `AVFrame` owned by this wrapper.
        let raw = unsafe { ffmpeg::ffi::av_frame_alloc() };
        let ptr = NonNull::new(raw).ok_or_else(|| "av_frame_alloc failed".to_string())?;
        Ok(Self { ptr })
    }

    pub(super) fn as_ref(&self) -> &ffmpeg::ffi::AVFrame {
        // SAFETY: `self.ptr` is non-null, aligned, and borrowed immutably via `&self`.
        unsafe { self.ptr.as_ref() }
    }

    pub(super) fn as_ptr(&self) -> *const ffmpeg::ffi::AVFrame {
        self.ptr.as_ptr()
    }

    pub(super) fn unref(&mut self) {
        // SAFETY: `self.ptr` is exclusively owned by `&mut self`.
        unsafe {
            ffmpeg::ffi::av_frame_unref(self.ptr.as_ptr());
        }
    }
}

impl Drop for OwnedFrame {
    fn drop(&mut self) {
        let mut raw = self.ptr.as_ptr();
        // SAFETY: `raw` was allocated by `av_frame_alloc` and is owned solely by `self`.
        unsafe {
            ffmpeg::ffi::av_frame_free(&mut raw);
        }
    }
}
