//! Media types: which containers and codecs Aurora plays.

use crate::media::coded_frame::{CodecId, TrackType};
use crate::media::decoder_producers::has_decoder;

/// Whether `MediaSource.isTypeSupported(mime)`: a byte stream format Aurora
/// parses, with a non-empty `codecs` parameter (RFC 6381) that lists only
/// codecs it decodes.
pub(crate) fn is_mime_supported(mime: &str) -> bool {
    MediaType::parse(mime).is_some_and(|media_type| {
        media_type.codecs().is_some_and(|codecs| {
            codecs
                .split(',')
                .all(|codec| media_type.codec_id(codec).is_some_and(has_decoder))
        })
    })
}

/// `HTMLMediaElement.canPlayType(mime)`, for files.
pub(crate) fn can_play_type(mime: &str) -> &'static str {
    let Some(media_type) = MediaType::parse(mime) else {
        return "";
    };
    let codecs = media_type.codecs();
    let playable = |codec| media_type.file_codec_id(codec).is_some_and(has_decoder);
    match codecs {
        Some(codecs) if codecs.split(',').all(playable) => "probably",
        Some(_) => "",
        None if media_type.implied_codec().is_some_and(has_decoder) => "probably",
        None if media_type.holds_various_codecs() => "maybe",
        None => "",
    }
}

/// A parsed `type/subtype; name=value` string.
pub(crate) struct MediaType {
    essence: String,
    parameters: Vec<(String, String)>,
}

impl MediaType {
    pub(crate) fn parse(mime: &str) -> Option<Self> {
        let mut parts = mime.trim().split(';');
        let essence = parts.next()?.trim().to_ascii_lowercase();
        let (kind, subtype) = essence.split_once('/')?;
        if kind.is_empty() || subtype.is_empty() {
            return None;
        }
        let mut parameters: Vec<(String, String)> = Vec::new();
        for part in parts.map(str::trim).filter(|part| !part.is_empty()) {
            let (name, value) = part.split_once('=')?;
            let name = name.trim().to_ascii_lowercase();
            if name == "codecs" && parameters.iter().any(|(other, _)| *other == name) {
                return None;
            }
            parameters.push((name, unquote(value.trim())?.to_string()));
        }
        Some(Self {
            essence,
            parameters,
        })
    }

    /// The part before the slash: `video`, `audio`, `application`…
    pub(crate) fn kind(&self) -> &str {
        self.essence
            .split_once('/')
            .map_or("", |(kind, _subtype)| kind)
    }

    pub(crate) fn has_parameters(&self) -> bool {
        !self.parameters.is_empty()
    }

    /// The one codec of a type whose only parameter is `codecs`.
    pub(crate) fn single_codec(&self) -> Option<&str> {
        match self.parameters.as_slice() {
            [(name, codec)] if name == "codecs" => {
                Some(codec.trim()).filter(|codec| !codec.is_empty() && !codec.contains(','))
            }
            _ => None,
        }
    }

    fn codecs(&self) -> Option<&str> {
        self.parameters
            .iter()
            .find(|(name, _)| name == "codecs")
            .map(|(_, codecs)| codecs.as_str())
    }

    /// Whether files of this type always hold the same codec, so that naming
    /// it is an error.
    pub(crate) fn implies_its_codec(&self) -> bool {
        self.implied_codec().is_some() || matches!(self.essence.as_str(), "audio/aac" | "audio/wav")
    }

    /// The codec that files of this type hold, if Aurora can demux them.
    pub(crate) fn implied_codec(&self) -> Option<CodecId> {
        match self.essence.as_str() {
            "audio/mpeg" | "audio/mp3" => Some(CodecId::Mp3),
            "audio/flac" => Some(CodecId::Flac),
            _ => None,
        }
    }

    fn holds_various_codecs(&self) -> bool {
        matches!(
            self.essence.as_str(),
            "video/mp4" | "audio/mp4" | "video/webm" | "audio/webm" | "audio/ogg"
        )
    }

    /// Like [`Self::codec_id`], for a file rather than an MSE byte stream.
    pub(crate) fn file_codec_id(&self, name: &str) -> Option<CodecId> {
        if self.essence != "audio/ogg" {
            return self.codec_id(name);
        }
        codec_named(&name.trim().to_ascii_lowercase())
            .filter(|codec| matches!(codec, CodecId::Opus | CodecId::Vorbis | CodecId::Flac))
    }

    /// The codec `name` stands for in this container, if Aurora can demux it
    /// from an MSE byte stream.
    pub(crate) fn codec_id(&self, name: &str) -> Option<CodecId> {
        let codec = codec_named(&name.trim().to_ascii_lowercase())?;
        let demuxed = match self.essence.as_str() {
            "video/mp4" | "audio/mp4" => {
                !matches!(codec, CodecId::Vp8 | CodecId::Vorbis | CodecId::Flac)
            }
            "video/webm" | "audio/webm" => {
                !matches!(codec, CodecId::H264 | CodecId::Aac | CodecId::Flac)
            }
            _ => false,
        };
        let fits = self.kind() == "video" || codec.track_type() == TrackType::Audio;
        (demuxed && fits).then_some(codec)
    }
}

/// The codec an RFC 6381 `codecs` entry (in lower case) names.
pub(crate) fn codec_named(name: &str) -> Option<CodecId> {
    match name.split('.').next()? {
        "avc1" | "avc3" => Some(CodecId::H264),
        "vp09" => Some(CodecId::Vp9),
        "av01" => Some(CodecId::Av1),
        _ => match name {
            "vp8" => Some(CodecId::Vp8),
            "vp9" => Some(CodecId::Vp9),
            "mp4a.40.2" | "mp4a.40.5" | "mp4a.40.29" | "mp4a.67" => Some(CodecId::Aac),
            "opus" => Some(CodecId::Opus),
            "vorbis" => Some(CodecId::Vorbis),
            "flac" => Some(CodecId::Flac),
            _ => None,
        },
    }
}

fn unquote(value: &str) -> Option<&str> {
    for quote in ['"', '\''] {
        if let Some(rest) = value.strip_prefix(quote) {
            return rest.strip_suffix(quote);
        }
    }
    Some(value)
}

#[cfg(all(test, feature = "media-ffmpeg"))]
mod tests {
    use super::*;

    #[test]
    fn mime_support_accepts_youtube_containers_and_rejects_unsupported() {
        assert!(is_mime_supported(r#"video/mp4; codecs="avc1.4d401f""#));
        assert!(is_mime_supported(r#"video/mp4; codecs="avc1.4D400C""#));
        assert!(is_mime_supported(r#"video/mp4; codecs="av01.0.04M.08""#));
        assert!(is_mime_supported(r#"video/mp4; codecs="vp09.00.10.08""#));
        assert!(is_mime_supported(
            r#"video/mp4; codecs="avc1.4d401f, mp4a.40.2""#
        ));
        assert!(is_mime_supported(r#"audio/mp4; codecs="mp4a.40.2""#));
        assert!(is_mime_supported(r#"audio/mp4; codecs="opus""#));
        assert!(is_mime_supported(r#"video/webm; codecs="vp9""#));
        assert!(is_mime_supported(r#"video/webm; codecs="vp8""#));
        assert!(is_mime_supported(r#"audio/webm; codecs="opus""#));
        assert!(is_mime_supported(r#"audio/webm; codecs="vorbis""#));

        // Missing codecs or invalid syntax
        assert!(!is_mime_supported(""));
        assert!(!is_mime_supported("video/mp4"));
        assert!(!is_mime_supported(r#"video/mp4; codecs="""#));
        assert!(!is_mime_supported(r#"video/mp4; codecs="avc1.4d401f"#));
        // Unsupported codecs / containers / container-codec mismatches
        assert!(!is_mime_supported(r#"video/mp4; codecs="hev1.1.6.L93.B0""#));
        assert!(!is_mime_supported(r#"video/mp4; codecs="hvc1.1.6.L93.B0""#));
        assert!(!is_mime_supported(r#"audio/mp4; codecs="ec-3""#));
        assert!(!is_mime_supported(r#"audio/mp4; codecs="ac-3""#));
        assert!(!is_mime_supported(r#"audio/mp4; codecs="flac""#));
        assert!(!is_mime_supported(r#"audio/mp4; codecs="avc1.4d401f""#));
        assert!(!is_mime_supported(r#"video/ogg; codecs="theora""#));
    }
}
