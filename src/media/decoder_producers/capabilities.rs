//! What the decoders of this build can do.

use crate::media::coded_frame::CodecId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DecoderCapabilities {
    /// Decoding keeps up with the frame rate.
    pub(crate) smooth: bool,
    pub(crate) power_efficient: bool,
}

/// 1080p at 60 fps. FFmpeg decodes H.264, VP9 and AV1 about five times faster
/// than this on a desktop CPU with the four threads a decoder gets, which
/// leaves room for slower machines and for painting.
const SMOOTH_PIXELS_PER_SEC: f64 = 1920.0 * 1080.0 * 60.0;

/// Video is decoded on the CPU, so it is never power efficient.
pub(crate) fn video_capabilities(
    codec: CodecId,
    width: u32,
    height: u32,
    framerate: f64,
) -> Option<DecoderCapabilities> {
    let pixels_per_sec = f64::from(width) * f64::from(height) * framerate;
    has_decoder(codec).then_some(DecoderCapabilities {
        smooth: pixels_per_sec <= SMOOTH_PIXELS_PER_SEC,
        power_efficient: false,
    })
}

pub(crate) fn audio_capabilities(codec: CodecId) -> Option<DecoderCapabilities> {
    has_decoder(codec).then_some(DecoderCapabilities {
        smooth: true,
        power_efficient: true,
    })
}

/// Whether the linked FFmpeg decodes `codec` in software.
#[cfg(feature = "media-ffmpeg")]
pub(crate) fn has_decoder(codec: CodecId) -> bool {
    use ffmpeg_next as ffmpeg;
    // SAFETY: `avcodec_find_decoder` returns a static codec descriptor, whose
    // name is a static C string, or null.
    let name = unsafe {
        ffmpeg::ffi::avcodec_find_decoder(super::to_ff_codec_id(codec))
            .as_ref()
            .map(|decoder| std::ffi::CStr::from_ptr(decoder.name))
    };
    // FFmpeg's own AV1 decoder only drives hardware; software decoding needs
    // libdav1d or libaom.
    name.is_some_and(|name| name != c"av1")
}

#[cfg(not(feature = "media-ffmpeg"))]
pub(crate) fn has_decoder(_codec: CodecId) -> bool {
    false
}

#[cfg(all(test, feature = "media-ffmpeg"))]
mod tests {
    use super::*;

    #[test]
    fn video_is_smooth_up_to_1080p60_and_never_power_efficient() {
        for (width, height, framerate, smooth) in [
            (1280, 720, 60.0, true),
            (1920, 1080, 60.0, true),
            (1080, 1920, 60.0, true),
            (3840, 2160, 30.0, false),
        ] {
            assert_eq!(
                video_capabilities(CodecId::H264, width, height, framerate),
                Some(DecoderCapabilities {
                    smooth,
                    power_efficient: false
                }),
                "{width}x{height} at {framerate}"
            );
        }
    }
}
