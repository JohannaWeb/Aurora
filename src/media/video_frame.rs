//! Decoded video frame types shared across MSE decoding, GPU YUV upload, and
//! Blitz CPU rasterization.

use std::sync::Arc;

/// YUV color matrix signaled by the video decoder.
#[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum YuvColorSpace {
    Bt601 = 0,
    Bt709 = 1,
    Bt2020 = 2,
}

/// Decoded video pixel storage.
///
/// Standard 8-bit `Yuv420p` frames bypass CPU `swscale` entirely and upload
/// directly to GPU `R8Unorm` textures for WGSL YUV->RGBA conversion.
#[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
#[derive(Clone)]
pub(crate) enum VideoFramePixels {
    Yuv420p {
        y: Arc<[u8]>,
        u: Arc<[u8]>,
        v: Arc<[u8]>,
        color_space: YuvColorSpace,
        full_range: bool,
    },
    Rgba8(peniko::Blob<u8>),
}

impl VideoFramePixels {
    /// Convert to tightly packed RGBA8 on CPU (used for headless screenshots and tests).
    #[cfg_attr(not(any(feature = "v8", test)), allow(dead_code))]
    pub(crate) fn to_rgba8_blob(&self, width: u32, height: u32) -> peniko::Blob<u8> {
        match self {
            Self::Rgba8(blob) => blob.clone(),
            Self::Yuv420p {
                y,
                u,
                v,
                color_space,
                full_range,
            } => {
                let w = width as usize;
                let h = height as usize;
                let cw = w.div_ceil(2);
                let (kr, kb) = match color_space {
                    YuvColorSpace::Bt601 => (0.299f32, 0.114f32),
                    YuvColorSpace::Bt709 => (0.2126f32, 0.0722f32),
                    YuvColorSpace::Bt2020 => (0.2627f32, 0.0593f32),
                };
                let kg = 1.0 - kr - kb;
                let r_v = 2.0 * (1.0 - kr);
                let b_u = 2.0 * (1.0 - kb);
                let g_u = -2.0 * kb * (1.0 - kb) / kg;
                let g_v = -2.0 * kr * (1.0 - kr) / kg;

                let mut rgba = vec![255u8; w * h * 4];
                for py in 0..h {
                    let cy = py / 2;
                    let y_row = py * w;
                    let uv_row = cy * cw;
                    let out_row = py * w * 4;
                    for px in 0..w {
                        let y_raw = y.get(y_row + px).copied().unwrap_or(0) as f32 / 255.0;
                        let u_raw = u.get(uv_row + (px / 2)).copied().unwrap_or(128) as f32 / 255.0;
                        let v_raw = v.get(uv_row + (px / 2)).copied().unwrap_or(128) as f32 / 255.0;

                        let (yv, cb, cr) = if *full_range {
                            (y_raw, u_raw - 0.5, v_raw - 0.5)
                        } else {
                            (
                                ((y_raw - 16.0 / 255.0) * (255.0 / 219.0)).clamp(0.0, 1.0),
                                (u_raw - 128.0 / 255.0) * (255.0 / 224.0),
                                (v_raw - 128.0 / 255.0) * (255.0 / 224.0),
                            )
                        };
                        let r = (yv + r_v * cr).clamp(0.0, 1.0);
                        let g = (yv + g_u * cb + g_v * cr).clamp(0.0, 1.0);
                        let b = (yv + b_u * cb).clamp(0.0, 1.0);
                        let idx = out_row + px * 4;
                        rgba[idx] = (r * 255.0 + 0.5) as u8;
                        rgba[idx + 1] = (g * 255.0 + 0.5) as u8;
                        rgba[idx + 2] = (b * 255.0 + 0.5) as u8;
                    }
                }
                peniko::Blob::from(rgba)
            }
        }
    }
}

/// One decoded video frame ready for GPU YUV upload or CPU screenshot rasterization.
#[cfg_attr(not(any(feature = "v8", test)), allow(dead_code))]
#[derive(Clone)]
pub(crate) struct DecodedVideoFrame {
    pub(crate) pts_secs: f64,
    pub(crate) duration_secs: f64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: VideoFramePixels,
}

impl DecodedVideoFrame {
    #[cfg_attr(not(any(feature = "v8", test)), allow(dead_code))]
    pub(crate) fn to_rgba8_blob(&self) -> peniko::Blob<u8> {
        self.pixels.to_rgba8_blob(self.width, self.height)
    }
}
