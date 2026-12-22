/// Check whether `mime` is a supported MSE container + codecs string.
///
/// Follows RFC 6381 / MSE rules: MP4 and WebM containers require an explicit,
/// non-empty `codecs` parameter whose entries are all supported by Aurora's
/// software/FFmpeg decode pipeline.
pub(crate) fn is_mime_supported(mime: &str) -> bool {
    let trimmed = mime.trim();
    if trimmed.is_empty() {
        return false;
    }

    let mut parts = trimmed.split(';');
    let essence = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let container = match essence.as_str() {
        "video/mp4" => Container::VideoMp4,
        "audio/mp4" => Container::AudioMp4,
        "video/webm" => Container::VideoWebm,
        "audio/webm" => Container::AudioWebm,
        _ => return false,
    };

    let mut codecs_param: Option<String> = None;
    for raw_param in parts {
        let param = raw_param.trim();
        if param.is_empty() {
            continue;
        }
        let Some((name, val)) = param.split_once('=') else {
            return false;
        };
        let name_lc = name.trim().to_ascii_lowercase();
        let val = val.trim();
        let unquoted = if let Some(rest) = val.strip_prefix('"') {
            let Some(inner) = rest.strip_suffix('"') else {
                return false;
            };
            inner
        } else if let Some(rest) = val.strip_prefix('\'') {
            let Some(inner) = rest.strip_suffix('\'') else {
                return false;
            };
            inner
        } else {
            val
        };
        if name_lc == "codecs" {
            if codecs_param.is_some() {
                return false;
            }
            codecs_param = Some(unquoted.to_string());
        }
    }

    let Some(codecs_str) = codecs_param else {
        return false;
    };
    codecs_str
        .split(',')
        .all(|codec| is_codec_supported(container, codec))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Container {
    VideoMp4,
    AudioMp4,
    VideoWebm,
    AudioWebm,
}

fn is_codec_supported(container: Container, codec: &str) -> bool {
    let lc = codec.trim().to_ascii_lowercase();
    if lc.is_empty() {
        return false;
    }
    let is_mp4_audio = || {
        matches!(
            lc.as_str(),
            "mp4a.40.2" | "mp4a.40.5" | "mp4a.40.29" | "mp4a.67" | "opus"
        )
    };
    let is_mp4_video = || {
        lc == "avc1"
            || lc.starts_with("avc1.")
            || lc == "avc3"
            || lc.starts_with("avc3.")
            || lc == "vp09"
            || lc.starts_with("vp09.")
            || lc == "vp9"
            || lc == "av01"
            || lc.starts_with("av01.")
    };
    let is_webm_audio = || lc == "opus" || lc == "vorbis";
    let is_webm_video = || {
        lc == "vp8"
            || lc == "vp9"
            || lc == "vp09"
            || lc.starts_with("vp09.")
            || lc == "av01"
            || lc.starts_with("av01.")
    };

    match container {
        Container::VideoMp4 => is_mp4_video() || is_mp4_audio(),
        Container::AudioMp4 => is_mp4_audio(),
        Container::VideoWebm => is_webm_video() || is_webm_audio(),
        Container::AudioWebm => is_webm_audio(),
    }
}

#[cfg(test)]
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
