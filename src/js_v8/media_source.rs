//! Media Source Extensions (W3C MSE): `MediaSource`, `SourceBuffer`,
//! `SourceBufferList`, `TimeRanges`, and the `URL.createObjectURL` /
//! `URL.revokeObjectURL` object registry.
//!
//! Native Rust helpers validate container/codec MIME strings and parse
//! appended ISO-BMFF (fMP4) and EBML (WebM) segments so `SourceBuffer.buffered`
//! and `HTMLMediaElement.duration`/`readyState` reflect real segment metadata
//! without panicking on malformed or truncated media bytes.

use super::node_create::v8_str;
use super::registry::NodeRegistry;
use super::text_encoding::buffer_source_bytes;
use std::rc::Rc;
use std::time::Instant;

/// Maximum per-`SourceBuffer` byte budget before `appendBuffer` throws
/// `QuotaExceededError` (matches Chromium's ~150 MiB video buffer ceiling).
const SOURCE_BUFFER_QUOTA_BYTES: usize = 150 * 1024 * 1024;

#[derive(Debug, Default, PartialEq)]
pub(crate) struct SegmentParseResult {
    /// Track media timescale from `moov/trak/mdia/mdhd` (or WebM `TimecodeScale`).
    pub(crate) timescale: Option<u32>,
    /// Default sample duration from `moov/mvex/trex` in timescale ticks.
    pub(crate) default_sample_duration: Option<u32>,
    /// Presentation duration in seconds from `moov/mvhd` or WebM `Info/Duration`.
    pub(crate) movie_duration: Option<f64>,
    /// Extracted media ranges `(start_sec, end_sec)` from `moof` or WebM `Cluster`.
    pub(crate) ranges: Vec<(f64, f64)>,
}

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
    let codec_tokens: Vec<&str> = codecs_str
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if codec_tokens.is_empty() {
        return false;
    }

    codec_tokens
        .iter()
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
        lc == "mp4a"
            || lc == "mp4a.40"
            || lc.starts_with("mp4a.40.")
            || lc == "opus"
            || lc.starts_with("opus.")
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
    let is_webm_audio = || lc == "opus" || lc.starts_with("opus.") || lc == "vorbis";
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

/// Parse an ISO-BMFF (fMP4) or EBML (WebM) initialization or media segment.
///
/// Extracts track timescale, default sample duration, presentation duration,
/// and media fragment `[start_sec, end_sec]` intervals. Never panics on
/// truncated, corrupted, or unknown byte streams.
pub(crate) fn parse_media_segment(
    bytes: &[u8],
    fallback_timescale: u32,
    fallback_sample_dur: u32,
) -> SegmentParseResult {
    if bytes.len() >= 4 && looks_like_webm(bytes) {
        return parse_webm_segment(bytes, fallback_timescale);
    }
    parse_fmp4_segment(bytes, fallback_timescale, fallback_sample_dur)
}

fn looks_like_webm(bytes: &[u8]) -> bool {
    // EBML Header (0x1A45DFA3), Segment (0x18538067), Info (0x1549A966),
    // Tracks (0x1654AE6B), or Cluster (0x1F43B675).
    matches!(
        &bytes[..4],
        [0x1A, 0x45, 0xDF, 0xA3]
            | [0x18, 0x53, 0x80, 0x67]
            | [0x15, 0x49, 0xA9, 0x66]
            | [0x16, 0x54, 0xAE, 0x6B]
            | [0x1F, 0x43, 0xB6, 0x75]
    )
}

fn read_u32_be(slice: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let arr: [u8; 4] = slice.get(offset..end)?.try_into().ok()?;
    Some(u32::from_be_bytes(arr))
}

fn read_u64_be(slice: &[u8], offset: usize) -> Option<u64> {
    let end = offset.checked_add(8)?;
    let arr: [u8; 8] = slice.get(offset..end)?.try_into().ok()?;
    Some(u64::from_be_bytes(arr))
}

fn iter_boxes(slice: &[u8], mut f: impl FnMut([u8; 4], &[u8])) {
    let mut offset = 0usize;
    while offset + 8 <= slice.len() {
        let Some(size32) = read_u32_be(slice, offset) else {
            break;
        };
        let fourcc: [u8; 4] = match slice[offset + 4..offset + 8].try_into() {
            Ok(b) => b,
            Err(_) => break,
        };
        let (header_len, box_end) = if size32 == 1 {
            let Some(size64) = read_u64_be(slice, offset + 8) else {
                break;
            };
            let Ok(size) = usize::try_from(size64) else {
                break;
            };
            if size < 16 {
                break;
            }
            let Some(end) = offset.checked_add(size) else {
                break;
            };
            (16usize, end)
        } else if size32 == 0 {
            (8usize, slice.len())
        } else {
            let size = size32 as usize;
            if size < 8 {
                break;
            }
            let Some(end) = offset.checked_add(size) else {
                break;
            };
            (8usize, end)
        };
        if box_end > slice.len() || offset + header_len > box_end {
            break;
        }
        let payload_start = if &fourcc == b"uuid" {
            match (offset + header_len).checked_add(16) {
                Some(s) if s <= box_end => s,
                _ => break,
            }
        } else {
            offset + header_len
        };
        f(fourcc, &slice[payload_start..box_end]);
        offset = box_end;
    }
}

pub(crate) fn parse_fmp4_segment(
    bytes: &[u8],
    fallback_timescale: u32,
    fallback_sample_dur: u32,
) -> SegmentParseResult {
    let mut result = SegmentParseResult::default();
    iter_boxes(bytes, |fourcc, payload| match &fourcc {
        b"moov" => parse_moov(payload, &mut result),
        b"moof" => parse_moof(payload, fallback_timescale, fallback_sample_dur, &mut result),
        _ => {}
    });
    result
}

fn parse_moov(moov: &[u8], out: &mut SegmentParseResult) {
    iter_boxes(moov, |fourcc, payload| match &fourcc {
        b"mvhd" => {
            if payload.len() < 4 {
                return;
            }
            let version = payload[0];
            let (ts, dur_opt) = if version == 0 {
                let ts = read_u32_be(payload, 12).unwrap_or(0);
                let dur = read_u32_be(payload, 16).unwrap_or(0);
                let dur_opt = (dur > 0 && dur != u32::MAX).then_some(dur as u64);
                (ts, dur_opt)
            } else if version == 1 {
                let ts = read_u32_be(payload, 20).unwrap_or(0);
                let dur = read_u64_be(payload, 24).unwrap_or(0);
                let dur_opt = (dur > 0 && dur != u64::MAX).then_some(dur);
                (ts, dur_opt)
            } else {
                (0, None)
            };
            if ts > 0
                && let Some(dur) = dur_opt
            {
                out.movie_duration = Some(dur as f64 / ts as f64);
            }
        }
        b"trak" => {
            iter_boxes(payload, |c, p| {
                if &c == b"mdia" {
                    iter_boxes(p, |mc, mp| {
                        if &mc == b"mdhd" && out.timescale.is_none() && mp.len() >= 4 {
                            let version = mp[0];
                            let ts = if version == 0 {
                                read_u32_be(mp, 12)
                            } else if version == 1 {
                                read_u32_be(mp, 20)
                            } else {
                                None
                            };
                            if let Some(ts) = ts.filter(|&v| v > 0) {
                                out.timescale = Some(ts);
                            }
                        }
                    });
                }
            });
        }
        b"mvex" => {
            iter_boxes(payload, |c, p| {
                if &c == b"trex"
                    && out.default_sample_duration.is_none()
                    && let Some(dur) = read_u32_be(p, 12).filter(|&v| v > 0)
                {
                    out.default_sample_duration = Some(dur);
                }
            });
        }
        _ => {}
    });
}

fn parse_moof(
    moof: &[u8],
    fallback_timescale: u32,
    fallback_sample_dur: u32,
    out: &mut SegmentParseResult,
) {
    iter_boxes(moof, |fourcc, payload| {
        if &fourcc != b"traf" {
            return;
        }
        let mut tfhd_default_dur: Option<u32> = None;
        let mut base_decode_time: Option<u64> = None;
        let mut total_sample_dur: u64 = 0;

        iter_boxes(payload, |tc, tp| match &tc {
            b"tfhd" => {
                if tp.len() < 8 {
                    return;
                }
                let flags = u32::from_be_bytes([0, tp[1], tp[2], tp[3]]);
                let mut cursor = 8usize;
                if flags & 0x00_0001 != 0 {
                    cursor = cursor.saturating_add(8);
                }
                if flags & 0x00_0002 != 0 {
                    cursor = cursor.saturating_add(4);
                }
                if flags & 0x00_0008 != 0
                    && let Some(dur) = read_u32_be(tp, cursor).filter(|&v| v > 0)
                {
                    tfhd_default_dur = Some(dur);
                }
            }
            b"tfdt" => {
                if tp.len() < 4 {
                    return;
                }
                let version = tp[0];
                if version == 0 {
                    if let Some(t) = read_u32_be(tp, 4) {
                        base_decode_time = Some(t as u64);
                    }
                } else if version == 1
                    && let Some(t) = read_u64_be(tp, 4)
                {
                    base_decode_time = Some(t);
                }
            }
            b"trun" => {
                if tp.len() < 8 {
                    return;
                }
                let flags = u32::from_be_bytes([0, tp[1], tp[2], tp[3]]);
                let Some(sample_count) = read_u32_be(tp, 4) else {
                    return;
                };
                let mut cursor = 8usize;
                if flags & 0x00_0001 != 0 {
                    cursor = cursor.saturating_add(4);
                }
                if flags & 0x00_0004 != 0 {
                    cursor = cursor.saturating_add(4);
                }
                let has_duration = flags & 0x00_0100 != 0;
                let entry_stride = (usize::from(has_duration)
                    + usize::from(flags & 0x00_0200 != 0)
                    + usize::from(flags & 0x00_0400 != 0)
                    + usize::from(flags & 0x00_0800 != 0))
                    * 4;

                if has_duration && entry_stride > 0 {
                    for _ in 0..sample_count {
                        let Some(dur) = read_u32_be(tp, cursor) else {
                            break;
                        };
                        total_sample_dur = total_sample_dur.saturating_add(dur as u64);
                        cursor = match cursor.checked_add(entry_stride) {
                            Some(next) if next <= tp.len() => next,
                            _ => break,
                        };
                    }
                } else {
                    let default_dur = tfhd_default_dur
                        .or(out.default_sample_duration)
                        .unwrap_or(fallback_sample_dur);
                    total_sample_dur = total_sample_dur
                        .saturating_add((sample_count as u64).saturating_mul(default_dur as u64));
                }
            }
            _ => {}
        });

        let timescale = out.timescale.unwrap_or(fallback_timescale);
        if timescale > 0
            && let Some(base_time) = base_decode_time
            && total_sample_dur > 0
        {
            let start = base_time as f64 / timescale as f64;
            let end = (base_time.saturating_add(total_sample_dur)) as f64 / timescale as f64;
            if end > start {
                out.ranges.push((start, end));
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Lightweight EBML / WebM parser for Info (TimecodeScale/Duration) + Cluster
// ---------------------------------------------------------------------------

fn read_ebml_id(bytes: &[u8], offset: usize) -> Option<(u32, usize)> {
    let first = *bytes.get(offset)?;
    if first == 0 {
        return None;
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 4 || offset + len > bytes.len() {
        return None;
    }
    let mut id = 0u32;
    for i in 0..len {
        id = (id << 8) | bytes[offset + i] as u32;
    }
    Some((id, offset + len))
}

fn read_ebml_size(bytes: &[u8], offset: usize) -> Option<(Option<usize>, usize)> {
    let first = *bytes.get(offset)?;
    if first == 0 {
        return None;
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 8 || offset + len > bytes.len() {
        return None;
    }
    let mask = if len == 8 { 0 } else { (1u8 << (8 - len)) - 1 };
    let mut val = (first & mask) as u64;
    let mut all_ones = (first & mask) == mask;
    for i in 1..len {
        let b = bytes[offset + i];
        if b != 0xFF {
            all_ones = false;
        }
        val = (val << 8) | b as u64;
    }
    if all_ones {
        return Some((None, offset + len));
    }
    Some((usize::try_from(val).ok(), offset + len))
}

fn read_ebml_uint(slice: &[u8]) -> Option<u64> {
    if slice.is_empty() || slice.len() > 8 {
        return None;
    }
    let mut v = 0u64;
    for &b in slice {
        v = (v << 8) | b as u64;
    }
    Some(v)
}

fn read_ebml_float(slice: &[u8]) -> Option<f64> {
    match slice.len() {
        4 => Some(f32::from_be_bytes(slice.try_into().ok()?) as f64),
        8 => Some(f64::from_be_bytes(slice.try_into().ok()?)),
        _ => None,
    }
}

fn iter_ebml(slice: &[u8], mut f: impl FnMut(u32, &[u8])) {
    let mut offset = 0usize;
    while offset < slice.len() {
        let Some((id, after_id)) = read_ebml_id(slice, offset) else {
            break;
        };
        let Some((size_opt, payload_start)) = read_ebml_size(slice, after_id) else {
            break;
        };
        let payload_end = match size_opt {
            Some(sz) => match payload_start.checked_add(sz) {
                Some(end) if end <= slice.len() => end,
                _ => slice.len(),
            },
            None => slice.len(),
        };
        f(id, &slice[payload_start..payload_end]);
        if payload_end <= offset {
            break;
        }
        offset = payload_end;
    }
}

fn parse_webm_segment(bytes: &[u8], fallback_timescale: u32) -> SegmentParseResult {
    // Store WebM ticks-per-second as `timescale` (default TimecodeScale = 1_000_000 ns => 1000 ticks/sec).
    let mut result = SegmentParseResult::default();
    let default_ticks_per_sec = if fallback_timescale > 0 {
        fallback_timescale
    } else {
        1000
    };
    walk_webm_elements(bytes, default_ticks_per_sec, &mut result);
    result
}

fn walk_webm_elements(slice: &[u8], default_ticks_per_sec: u32, out: &mut SegmentParseResult) {
    iter_ebml(slice, |id, payload| match id {
        0x1853_8067 => walk_webm_elements(payload, default_ticks_per_sec, out), // Segment
        0x1549_A966 => {
            // Info
            let mut ns_scale: u64 = 1_000_000;
            let mut dur_ticks: Option<f64> = None;
            iter_ebml(payload, |cid, cp| match cid {
                0x2A_D7B1 => {
                    if let Some(v) = read_ebml_uint(cp).filter(|&x| x > 0) {
                        ns_scale = v;
                    }
                }
                0x4489 => {
                    if let Some(d) = read_ebml_float(cp).filter(|&d| d.is_finite() && d > 0.0) {
                        dur_ticks = Some(d);
                    }
                }
                _ => {}
            });
            let ticks_per_sec = (1_000_000_000u64 / ns_scale).max(1) as u32;
            out.timescale = Some(ticks_per_sec);
            if let Some(d) = dur_ticks {
                out.movie_duration = Some(d * (ns_scale as f64) / 1_000_000_000.0);
            }
        }
        0x1F43_B675 => {
            // Cluster
            let mut cluster_time: Option<u64> = None;
            let mut min_rel: Option<i64> = None;
            let mut max_rel: Option<i64> = None;
            let mut prev_rel: Option<i64> = None;
            let mut last_delta: i64 = 0;

            let mut record_block = |bp: &[u8]| {
                if let Some((_, after_track)) = read_ebml_size(bp, 0)
                    && let Some(rel_bytes) = bp.get(after_track..after_track + 2)
                {
                    let rel = i16::from_be_bytes([rel_bytes[0], rel_bytes[1]]) as i64;
                    min_rel = Some(min_rel.map_or(rel, |m| m.min(rel)));
                    max_rel = Some(max_rel.map_or(rel, |m| m.max(rel)));
                    if let Some(prev) = prev_rel {
                        let d = rel - prev;
                        if d > 0 {
                            last_delta = d;
                        }
                    }
                    prev_rel = Some(rel);
                }
            };

            iter_ebml(payload, |cid, cp| match cid {
                0xE7 => {
                    if let Some(t) = read_ebml_uint(cp) {
                        cluster_time = Some(t);
                    }
                }
                0xA3 => record_block(cp),
                0xA0 => iter_ebml(cp, |gid, gp| {
                    if gid == 0xA1 {
                        record_block(gp);
                    }
                }),
                _ => {}
            });

            if let Some(ct) = cluster_time {
                let tps = out.timescale.unwrap_or(default_ticks_per_sec) as f64;
                if tps > 0.0 {
                    let start_ticks = (ct as i64 + min_rel.unwrap_or(0)).max(0) as f64;
                    let pad = if last_delta > 0 { last_delta } else { 20 };
                    let end_ticks = (ct as i64 + max_rel.unwrap_or(0) + pad).max(0) as f64;
                    let start = start_ticks / tps;
                    let end = end_ticks / tps;
                    if end > start {
                        out.ranges.push((start, end));
                    }
                }
            }
        }
        _ => {}
    });
}

// ---------------------------------------------------------------------------
// V8 native callbacks
// ---------------------------------------------------------------------------

fn mse_is_type_supported_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let val = args.get(0);
    if val.is_undefined() || val.is_null() {
        rv.set(v8::Boolean::new(scope, false).into());
        return;
    }
    let mime = val
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    rv.set(v8::Boolean::new(scope, is_mime_supported(&mime)).into());
}

fn mse_parse_segment_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(bytes) = buffer_source_bytes(args.get(0)) else {
        rv.set(v8::null(scope).into());
        return;
    };
    let fallback_ts = args.get(1).uint32_value(scope).unwrap_or(0);
    let fallback_dur = args.get(2).uint32_value(scope).unwrap_or(0);
    let parsed = parse_media_segment(&bytes, fallback_ts, fallback_dur);

    let obj = v8::Object::new(scope);
    if let Some(ts) = parsed.timescale {
        let k = v8_str(scope, "timescale");
        let v = v8::Integer::new_from_unsigned(scope, ts);
        obj.set(scope, k.into(), v.into());
    }
    if let Some(dur) = parsed.default_sample_duration {
        let k = v8_str(scope, "defaultSampleDuration");
        let v = v8::Integer::new_from_unsigned(scope, dur);
        obj.set(scope, k.into(), v.into());
    }
    if let Some(mdur) = parsed.movie_duration {
        let k = v8_str(scope, "movieDuration");
        let v = v8::Number::new(scope, mdur);
        obj.set(scope, k.into(), v.into());
    }
    let ranges_arr = v8::Array::new(scope, parsed.ranges.len() as i32);
    for (idx, (start, end)) in parsed.ranges.iter().enumerate() {
        let pair = v8::Array::new(scope, 2);
        let s = v8::Number::new(scope, *start);
        let e = v8::Number::new(scope, *end);
        pair.set_index(scope, 0, s.into());
        pair.set_index(scope, 1, e.into());
        ranges_arr.set_index(scope, idx as u32, pair.into());
    }
    let rk = v8_str(scope, "ranges");
    obj.set(scope, rk.into(), ranges_arr.into());
    rv.set(obj.into());
}

fn element_node_id(scope: &mut v8::PinScope<'_, '_>, val: v8::Local<v8::Value>) -> Option<u32> {
    let obj = val.to_object(scope)?;
    let key = v8_str(scope, "__aurora_node_id");
    let id = obj.get(scope, key.into())?.uint32_value(scope)?;
    (id > 0).then_some(id)
}

fn media_append_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _rv: v8::ReturnValue,
) {
    let Some(node_id) = element_node_id(scope, args.get(0)) else {
        return;
    };
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let sb_id = args.get(1).uint32_value(scope).unwrap_or(0);
    let mime = args
        .get(2)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let Some(bytes) = buffer_source_bytes(args.get(3)) else {
        return;
    };
    let ts_offset = args.get(4).number_value(scope).unwrap_or(0.0);
    let r_start = args.get(5).number_value(scope);
    let r_end = args.get(6).number_value(scope);
    let range_hint = match (r_start, r_end) {
        (Some(s), Some(e)) if s.is_finite() && e.is_finite() && e > s => Some((s, e)),
        _ => None,
    };

    let mut players = registry.media_players.borrow_mut();
    let player = players.entry(node_id).or_default();
    player.append_buffer(sb_id, &mime, &bytes, ts_offset, range_hint);
}

fn media_remove_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _rv: v8::ReturnValue,
) {
    let Some(node_id) = element_node_id(scope, args.get(0)) else {
        return;
    };
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let sb_id = args.get(1).uint32_value(scope).unwrap_or(0);
    let start = args.get(2).number_value(scope).unwrap_or(0.0);
    let end = args.get(3).number_value(scope).unwrap_or(0.0);
    if let Some(player) = registry.media_players.borrow_mut().get_mut(&node_id) {
        player.remove_range(sb_id, start, end);
    }
}

fn media_control_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _rv: v8::ReturnValue,
) {
    let Some(node_id) = element_node_id(scope, args.get(0)) else {
        return;
    };
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let cmd = args
        .get(1)
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let now = crate::clock::now();
    let mut players = registry.media_players.borrow_mut();
    if cmd == "detach" {
        if let Some(player) = players.get_mut(&node_id) {
            player.reset();
        }
        return;
    }
    let player = players.entry(node_id).or_default();
    match cmd.as_str() {
        "play" => player.play(now),
        "pause" => player.pause(now),
        "seek" => {
            if let Some(t) = args.get(2).number_value(scope) {
                player.seek(t, now);
            }
        }
        "rate" => {
            if let Some(r) = args.get(2).number_value(scope) {
                player.set_playback_rate(r, now);
            }
        }
        "volume" => {
            if let Some(v) = args.get(2).number_value(scope) {
                player.set_volume(v);
            }
        }
        "muted" => player.set_muted(args.get(2).boolean_value(scope)),
        "duration" => {
            if let Some(d) = args.get(2).number_value(scope) {
                player.set_duration(d);
            }
        }
        "ended" => player.set_media_source_ended(args.get(2).boolean_value(scope)),
        _ => {}
    }
}

fn media_quality_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let (total, dropped) = element_node_id(scope, args.get(0))
        .and_then(|node_id| {
            let registry = scope.get_current_context().get_slot::<NodeRegistry>()?;
            let players = registry.media_players.borrow();
            players.get(&node_id).map(|p| p.quality_counts())
        })
        .unwrap_or((0, 0));

    let obj = v8::Object::new(scope);
    let tk = v8_str(scope, "totalVideoFrames");
    let tv = v8::Number::new(scope, total as f64);
    obj.set(scope, tk.into(), tv.into());
    let dk = v8_str(scope, "droppedVideoFrames");
    let dv = v8::Number::new(scope, dropped as f64);
    obj.set(scope, dk.into(), dv.into());
    let ck = v8_str(scope, "corruptedVideoFrames");
    let cv = v8::Number::new(scope, 0.0);
    obj.set(scope, ck.into(), cv.into());
    rv.set(obj.into());
}

/// True if any `<video>`/`<audio>` element is currently playing or decoding frames.
pub(super) fn has_active_players(registry: &NodeRegistry) -> bool {
    registry
        .media_players
        .borrow()
        .values()
        .any(|p| p.is_active())
}

/// True if any background FFmpeg decoder worker still has segments in flight.
pub(super) fn has_pending_decodes(registry: &NodeRegistry) -> bool {
    registry
        .media_players
        .borrow()
        .values()
        .any(|p| p.has_pending_decode())
}

/// Advance all MSE media players, upload new video frames into Blitz, and sync
/// playback state (`currentTime`, `videoWidth`/`videoHeight`, `timeupdate`, `ended`)
/// back to each JS `<video>`/`<audio>` element.
///
/// Returns `true` when at least one video frame was uploaded or JS state changed.
pub(super) fn advance_players(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    now: Instant,
) -> bool {
    if registry.media_players.borrow().is_empty() {
        return false;
    }

    let mut updates = Vec::new();
    let render_doc = registry.render_document();
    {
        let mut players = registry.media_players.borrow_mut();
        for (&node_id, player) in players.iter_mut() {
            let mut update = player.advance(now);
            if update.frame.is_none()
                && let Some(ref doc_rc) = render_doc
                && let Some(dom_node) = registry.nodes.borrow().get(&node_id).cloned()
                && !doc_rc.borrow().element_has_raster_frame(&dom_node)
                && let Some(current) = player.current_frame()
            {
                update.frame = Some(current);
            }
            updates.push((node_id, update));
        }
    }

    let mut changed = false;
    for (node_id, update) in updates {
        if let Some(frame) = update.frame
            && let Some(ref doc_rc) = render_doc
            && let Some(dom_node) = registry.nodes.borrow().get(&node_id).cloned()
            && doc_rc
                .borrow_mut()
                .set_element_raster_frame(&dom_node, frame.width, frame.height, frame.rgba)
        {
            changed = true;
        }

        if (update.timeupdate_due || update.dimensions_changed || update.newly_ended)
            && let Some(wrapper) = registry.lookup_js_wrapper(scope, node_id)
        {
            let hook_key = v8_str(scope, "__aurora_media_sync__");
            if let Some(hook_val) = wrapper.get(scope, hook_key.into())
                && let Ok(hook_fn) = v8::Local::<v8::Function>::try_from(hook_val)
            {
                let info = v8::Object::new(scope);
                let ct_k = v8_str(scope, "currentTime");
                let ct_v = v8::Number::new(scope, update.current_time);
                info.set(scope, ct_k.into(), ct_v.into());
                let vw_k = v8_str(scope, "videoWidth");
                let vw_v = v8::Integer::new_from_unsigned(scope, update.video_width);
                info.set(scope, vw_k.into(), vw_v.into());
                let vh_k = v8_str(scope, "videoHeight");
                let vh_v = v8::Integer::new_from_unsigned(scope, update.video_height);
                info.set(scope, vh_k.into(), vh_v.into());
                let dc_k = v8_str(scope, "dimensionsChanged");
                let dc_v = v8::Boolean::new(scope, update.dimensions_changed);
                info.set(scope, dc_k.into(), dc_v.into());
                let tu_k = v8_str(scope, "timeupdate");
                let tu_v = v8::Boolean::new(scope, update.timeupdate_due);
                info.set(scope, tu_k.into(), tu_v.into());
                let en_k = v8_str(scope, "ended");
                let en_v = v8::Boolean::new(scope, update.newly_ended);
                info.set(scope, en_k.into(), en_v.into());

                v8::tc_scope!(let tc, scope);
                let _ = hook_fn.call(tc, wrapper.into(), &[info.into()]);
                changed = true;
            }
        }
    }

    changed
}

/// Install `TimeRanges`, `SourceBufferList`, `SourceBuffer`, `MediaSource`,
/// and the `URL.createObjectURL` / `URL.revokeObjectURL` object registry.
///
/// Must run after `v8_base.js` and `event_constructors.js` (so `EventTarget`,
/// `Event`, `DOMException`, and `URL` exist) and before `v8_post.js` (so
/// media elements and `navigator.mediaCapabilities` can bind to MSE).
pub(super) fn install(scope: &mut v8::PinScope<'_, '_>) {
    let global = scope.get_current_context().global(scope);
    if let Some(f) = v8::Function::new(scope, mse_is_type_supported_cb) {
        let k = v8_str(scope, "__aurora_mse_is_type_supported__");
        global.set(scope, k.into(), f.into());
    }
    if let Some(f) = v8::Function::new(scope, mse_parse_segment_cb) {
        let k = v8_str(scope, "__aurora_mse_parse_segment__");
        global.set(scope, k.into(), f.into());
    }
    if let Some(f) = v8::Function::new(scope, media_append_cb) {
        let k = v8_str(scope, "__aurora_media_append__");
        global.set(scope, k.into(), f.into());
    }
    if let Some(f) = v8::Function::new(scope, media_remove_cb) {
        let k = v8_str(scope, "__aurora_media_remove__");
        global.set(scope, k.into(), f.into());
    }
    if let Some(f) = v8::Function::new(scope, media_control_cb) {
        let k = v8_str(scope, "__aurora_media_control__");
        global.set(scope, k.into(), f.into());
    }
    if let Some(f) = v8::Function::new(scope, media_quality_cb) {
        let k = v8_str(scope, "__aurora_media_quality__");
        global.set(scope, k.into(), f.into());
    }

    v8::tc_scope!(let scope, scope);
    let source = format!(
        r#"
        (function() {{
            var QUOTA_BYTES = {quota};
            var MERGE_EPS = 0.005;

            function defineToStringTag(proto, name) {{
                Object.defineProperty(proto, Symbol.toStringTag, {{
                    value: name,
                    configurable: true
                }});
            }}

            function normalizeRanges(ranges) {{
                if (!ranges || !ranges.length) return [];
                var copy = [];
                for (var i = 0; i < ranges.length; i++) {{
                    var r = ranges[i];
                    if (r && r.length >= 2 && isFinite(r[0]) && isFinite(r[1]) && r[1] > r[0]) {{
                        copy.push([Number(r[0]), Number(r[1])]);
                    }}
                }}
                if (!copy.length) return [];
                copy.sort(function(a, b) {{ return a[0] - b[0] || a[1] - b[1]; }});
                var merged = [copy[0]];
                for (var j = 1; j < copy.length; j++) {{
                    var prev = merged[merged.length - 1];
                    var cur = copy[j];
                    if (cur[0] <= prev[1] + MERGE_EPS) {{
                        if (cur[1] > prev[1]) prev[1] = cur[1];
                    }} else {{
                        merged.push(cur);
                    }}
                }}
                return merged;
            }}

            function subtractRange(ranges, start, end) {{
                var out = [];
                for (var i = 0; i < ranges.length; i++) {{
                    var s = ranges[i][0];
                    var e = ranges[i][1];
                    if (e <= start || s >= end) {{
                        out.push([s, e]);
                    }} else {{
                        if (s < start) out.push([s, start]);
                        if (e > end) out.push([end, e]);
                    }}
                }}
                return out;
            }}

            function intersectRanges(a, b) {{
                var out = [];
                var i = 0, j = 0;
                while (i < a.length && j < b.length) {{
                    var s = Math.max(a[i][0], b[j][0]);
                    var e = Math.min(a[i][1], b[j][1]);
                    if (e > s) out.push([s, e]);
                    if (a[i][1] < b[j][1]) i++;
                    else j++;
                }}
                return out;
            }}

            // ---------------------------------------------------------------
            // TimeRanges
            // ---------------------------------------------------------------
            function TimeRanges(ranges) {{
                this._ranges = normalizeRanges(ranges);
            }}
            defineToStringTag(TimeRanges.prototype, 'TimeRanges');
            Object.defineProperty(TimeRanges.prototype, 'length', {{
                get: function() {{ return this._ranges.length; }},
                enumerable: true,
                configurable: true
            }});
            TimeRanges.prototype.start = function(index) {{
                var i = Number(index);
                if (!isFinite(i) || i < 0 || Math.floor(i) >= this._ranges.length) {{
                    throw new DOMException('Failed to execute \'start\' on \'TimeRanges\': The index provided (' + index + ') is out of range.', 'IndexSizeError');
                }}
                return this._ranges[Math.floor(i)][0];
            }};
            TimeRanges.prototype.end = function(index) {{
                var i = Number(index);
                if (!isFinite(i) || i < 0 || Math.floor(i) >= this._ranges.length) {{
                    throw new DOMException('Failed to execute \'end\' on \'TimeRanges\': The index provided (' + index + ') is out of range.', 'IndexSizeError');
                }}
                return this._ranges[Math.floor(i)][1];
            }};

            // ---------------------------------------------------------------
            // SourceBufferList
            // ---------------------------------------------------------------
            function SourceBufferList() {{
                this._items = [];
                this.onaddsourcebuffer = null;
                this.onremovesourcebuffer = null;
            }}
            SourceBufferList.prototype = Object.create(EventTarget.prototype);
            SourceBufferList.prototype.constructor = SourceBufferList;
            defineToStringTag(SourceBufferList.prototype, 'SourceBufferList');
            Object.defineProperty(SourceBufferList.prototype, 'length', {{
                get: function() {{ return this._items.length; }},
                enumerable: true,
                configurable: true
            }});
            SourceBufferList.prototype._syncIndices = function(prevLen) {{
                var len = this._items.length;
                for (var i = 0; i < len; i++) {{
                    this[i] = this._items[i];
                }}
                for (var j = len; j < prevLen; j++) {{
                    delete this[j];
                }}
            }};
            SourceBufferList.prototype._add = function(sb) {{
                var prev = this._items.length;
                this._items.push(sb);
                this._syncIndices(prev);
                this.dispatchEvent(new Event('addsourcebuffer'));
            }};
            SourceBufferList.prototype._remove = function(sb) {{
                var idx = this._items.indexOf(sb);
                if (idx < 0) return false;
                var prev = this._items.length;
                this._items.splice(idx, 1);
                this._syncIndices(prev);
                this.dispatchEvent(new Event('removesourcebuffer'));
                return true;
            }};
            SourceBufferList.prototype._clear = function() {{
                var prev = this._items.length;
                this._items.length = 0;
                this._syncIndices(prev);
            }};
            SourceBufferList.prototype[Symbol.iterator] = function() {{
                var items = this._items.slice();
                var idx = 0;
                return {{
                    next: function() {{
                        if (idx < items.length) return {{ value: items[idx++], done: false }};
                        return {{ value: undefined, done: true }};
                    }}
                }};
            }};

            // ---------------------------------------------------------------
            // SourceBuffer
            // ---------------------------------------------------------------
            var nextSourceBufferId = 1;
            function SourceBuffer(mediaSource, mimeType) {{
                this._id = nextSourceBufferId++;
                this._mediaSource = mediaSource;
                this._mimeType = mimeType;
                this._mode = 'segments';
                this._updating = false;
                this._timestampOffset = 0;
                this._appendWindowStart = 0;
                this._appendWindowEnd = Infinity;
                this._ranges = [];
                this._segments = [];
                this._initSegment = null;
                this._byteSize = 0;
                this._timescale = 0;
                this._defaultSampleDuration = 0;
                this._hasInit = false;
                this._pendingOp = null;
                this.audioTracks = [];
                this.videoTracks = [];
                this.textTracks = [];
                this.onupdatestart = null;
                this.onupdate = null;
                this.onupdateend = null;
                this.onerror = null;
                this.onabort = null;
            }}
            SourceBuffer.prototype = Object.create(EventTarget.prototype);
            SourceBuffer.prototype.constructor = SourceBuffer;
            defineToStringTag(SourceBuffer.prototype, 'SourceBuffer');

            function requireAttachedNotUpdating(sb, method) {{
                if (!sb._mediaSource) {{
                    throw new DOMException('Failed to execute \'' + method + '\' on \'SourceBuffer\': This SourceBuffer has been removed from the parent media source.', 'InvalidStateError');
                }}
                if (sb._updating) {{
                    throw new DOMException('Failed to execute \'' + method + '\' on \'SourceBuffer\': This SourceBuffer is still processing an append or remove.', 'InvalidStateError');
                }}
            }}

            Object.defineProperty(SourceBuffer.prototype, 'mode', {{
                get: function() {{ return this._mode; }},
                set: function(v) {{
                    var s = String(v);
                    if (s !== 'segments' && s !== 'sequence') {{
                        throw new TypeError('Failed to set \'mode\' on \'SourceBuffer\': invalid mode \'' + s + '\'.');
                    }}
                    requireAttachedNotUpdating(this, 'mode');
                    if (this._mediaSource._readyState === 'ended') {{
                        this._mediaSource._reopen();
                    }}
                    this._mode = s;
                }},
                enumerable: true,
                configurable: true
            }});
            Object.defineProperty(SourceBuffer.prototype, 'updating', {{
                get: function() {{ return this._updating; }},
                enumerable: true,
                configurable: true
            }});
            Object.defineProperty(SourceBuffer.prototype, 'buffered', {{
                get: function() {{
                    if (!this._mediaSource) {{
                        throw new DOMException('This SourceBuffer has been removed from the parent media source.', 'InvalidStateError');
                    }}
                    return new TimeRanges(this._ranges);
                }},
                enumerable: true,
                configurable: true
            }});
            Object.defineProperty(SourceBuffer.prototype, 'timestampOffset', {{
                get: function() {{ return this._timestampOffset; }},
                set: function(v) {{
                    var n = Number(v);
                    if (!isFinite(n)) throw new TypeError('timestampOffset must be finite');
                    requireAttachedNotUpdating(this, 'timestampOffset');
                    if (this._mediaSource._readyState === 'ended') {{
                        this._mediaSource._reopen();
                    }}
                    this._timestampOffset = n;
                }},
                enumerable: true,
                configurable: true
            }});
            Object.defineProperty(SourceBuffer.prototype, 'appendWindowStart', {{
                get: function() {{ return this._appendWindowStart; }},
                set: function(v) {{
                    var n = Number(v);
                    if (!isFinite(n) || n < 0 || n >= this._appendWindowEnd) {{
                        throw new TypeError('Invalid appendWindowStart');
                    }}
                    requireAttachedNotUpdating(this, 'appendWindowStart');
                    this._appendWindowStart = n;
                }},
                enumerable: true,
                configurable: true
            }});
            Object.defineProperty(SourceBuffer.prototype, 'appendWindowEnd', {{
                get: function() {{ return this._appendWindowEnd; }},
                set: function(v) {{
                    var n = Number(v);
                    if (isNaN(n) || n <= this._appendWindowStart) {{
                        throw new TypeError('Invalid appendWindowEnd');
                    }}
                    requireAttachedNotUpdating(this, 'appendWindowEnd');
                    this._appendWindowEnd = n;
                }},
                enumerable: true,
                configurable: true
            }});

            SourceBuffer.prototype.appendBuffer = function(data) {{
                requireAttachedNotUpdating(this, 'appendBuffer');
                var bytes;
                if (data instanceof ArrayBuffer) {{
                    bytes = new Uint8Array(data.slice(0));
                }} else if (ArrayBuffer.isView(data)) {{
                    bytes = new Uint8Array(data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength));
                }} else {{
                    throw new TypeError('Failed to execute \'appendBuffer\' on \'SourceBuffer\': parameter 1 is not of type \'(ArrayBuffer or ArrayBufferView)\'.');
                }}
                if (this._byteSize + bytes.byteLength > QUOTA_BYTES) {{
                    throw new DOMException('Failed to execute \'appendBuffer\' on \'SourceBuffer\': The SourceBuffer is full, and cannot free space to append additional buffers.', 'QuotaExceededError');
                }}
                var ms = this._mediaSource;
                if (ms._readyState === 'ended') {{
                    ms._reopen();
                }}
                this._updating = true;
                var op = {{ aborted: false }};
                this._pendingOp = op;
                var self = this;

                queueMicrotask(function() {{
                    if (op.aborted || !self._mediaSource) return;
                    self.dispatchEvent(new Event('updatestart'));
                    if (op.aborted || !self._mediaSource) return;

                    var parsed = globalThis.__aurora_mse_parse_segment__(
                        bytes,
                        self._timescale,
                        self._defaultSampleDuration
                    );
                    if (parsed) {{
                        if (parsed.timescale && parsed.timescale > 0) {{
                            self._timescale = parsed.timescale;
                            self._hasInit = true;
                            self._initSegment = bytes;
                        }}
                        if (parsed.defaultSampleDuration && parsed.defaultSampleDuration > 0) {{
                            self._defaultSampleDuration = parsed.defaultSampleDuration;
                        }}
                        if (parsed.movieDuration && parsed.movieDuration > 0 && isNaN(ms._duration)) {{
                            ms._duration = parsed.movieDuration;
                        }}
                        if (parsed.ranges && parsed.ranges.length > 0) {{
                            var offset = self._timestampOffset;
                            var winStart = self._appendWindowStart;
                            var winEnd = self._appendWindowEnd;
                            var segStart = Infinity;
                            var segEnd = -Infinity;
                            for (var i = 0; i < parsed.ranges.length; i++) {{
                                var s = parsed.ranges[i][0] + offset;
                                var e = parsed.ranges[i][1] + offset;
                                if (e <= winStart || s >= winEnd) continue;
                                s = Math.max(s, winStart);
                                e = Math.min(e, winEnd);
                                if (e > s) {{
                                    self._ranges.push([s, e]);
                                    if (s < segStart) segStart = s;
                                    if (e > segEnd) segEnd = e;
                                }}
                            }}
                            self._ranges = normalizeRanges(self._ranges);
                            if (segEnd > segStart) {{
                                self._segments.push({{ start: segStart, end: segEnd, byteLength: bytes.byteLength }});
                                self._byteSize += bytes.byteLength;
                                if (isFinite(ms._duration) && segEnd > ms._duration) {{
                                    ms._duration = segEnd;
                                }}
                            }}
                        }} else if (!parsed.timescale && bytes.byteLength > 0) {{
                            self._byteSize += bytes.byteLength;
                        }}
                    }}

                    if (ms._mediaElement && typeof globalThis.__aurora_media_append__ === 'function') {{
                        var hintStart = NaN;
                        var hintEnd = NaN;
                        if (parsed && parsed.ranges && parsed.ranges.length > 0) {{
                            hintStart = parsed.ranges[0][0] + self._timestampOffset;
                            hintEnd = parsed.ranges[parsed.ranges.length - 1][1] + self._timestampOffset;
                        }}
                        globalThis.__aurora_media_append__(
                            ms._mediaElement,
                            self._id,
                            self._mimeType,
                            bytes,
                            self._timestampOffset,
                            hintStart,
                            hintEnd
                        );
                    }}

                    self._updating = false;
                    self._pendingOp = null;
                    ms._notifyElementUpdate(self._hasInit);
                    self.dispatchEvent(new Event('update'));
                    self.dispatchEvent(new Event('updateend'));
                }});
            }};

            SourceBuffer.prototype.remove = function(start, end) {{
                requireAttachedNotUpdating(this, 'remove');
                var s = Number(start);
                var e = Number(end);
                if (isNaN(s) || isNaN(e) || s < 0 || e <= s) {{
                    throw new TypeError('Failed to execute \'remove\' on \'SourceBuffer\': Invalid remove range.');
                }}
                var ms = this._mediaSource;
                if (ms._readyState === 'ended') {{
                    ms._reopen();
                }}
                this._updating = true;
                var op = {{ aborted: false }};
                this._pendingOp = op;
                var self = this;

                queueMicrotask(function() {{
                    if (op.aborted || !self._mediaSource) return;
                    self.dispatchEvent(new Event('updatestart'));
                    if (op.aborted || !self._mediaSource) return;

                    self._ranges = subtractRange(self._ranges, s, e);
                    var remaining = [];
                    var newSize = 0;
                    for (var i = 0; i < self._segments.length; i++) {{
                        var seg = self._segments[i];
                        if (seg.end <= s || seg.start >= e) {{
                            remaining.push(seg);
                            newSize += seg.byteLength;
                        }}
                    }}
                    self._segments = remaining;
                    self._byteSize = newSize;
                    if (ms._mediaElement && typeof globalThis.__aurora_media_remove__ === 'function') {{
                        globalThis.__aurora_media_remove__(ms._mediaElement, self._id, s, e);
                    }}

                    self._updating = false;
                    self._pendingOp = null;
                    ms._notifyElementUpdate(self._hasInit);
                    self.dispatchEvent(new Event('update'));
                    self.dispatchEvent(new Event('updateend'));
                }});
            }};

            SourceBuffer.prototype.abort = function() {{
                if (!this._mediaSource || this._mediaSource._readyState !== 'open') {{
                    throw new DOMException('Failed to execute \'abort\' on \'SourceBuffer\': The parent media source is not open.', 'InvalidStateError');
                }}
                if (this._updating) {{
                    if (this._pendingOp) this._pendingOp.aborted = true;
                    this._pendingOp = null;
                    this._updating = false;
                    this.dispatchEvent(new Event('abort'));
                    this.dispatchEvent(new Event('updateend'));
                }}
                this._appendWindowStart = 0;
                this._appendWindowEnd = Infinity;
            }};

            SourceBuffer.prototype.changeType = function(type) {{
                requireAttachedNotUpdating(this, 'changeType');
                var mime = String(type || '');
                if (!mime) {{
                    throw new TypeError('Failed to execute \'changeType\' on \'SourceBuffer\': The type provided is empty.');
                }}
                if (!MediaSource.isTypeSupported(mime)) {{
                    throw new DOMException('Failed to execute \'changeType\' on \'SourceBuffer\': The type provided (\'' + mime + '\') is unsupported.', 'NotSupportedError');
                }}
                if (this._mediaSource._readyState === 'ended') {{
                    this._mediaSource._reopen();
                }}
                this._mimeType = mime;
                this._timescale = 0;
                this._defaultSampleDuration = 0;
            }};

            // ---------------------------------------------------------------
            // MediaSource
            // ---------------------------------------------------------------
            function MediaSource() {{
                this._readyState = 'closed';
                this._duration = NaN;
                this._mediaElement = null;
                this._liveSeekableRange = null;
                this.sourceBuffers = new SourceBufferList();
                this.activeSourceBuffers = new SourceBufferList();
                this.onsourceopen = null;
                this.onsourceended = null;
                this.onsourceclose = null;
            }}
            MediaSource.prototype = Object.create(EventTarget.prototype);
            MediaSource.prototype.constructor = MediaSource;
            defineToStringTag(MediaSource.prototype, 'MediaSource');

            MediaSource.isTypeSupported = function(type) {{
                if (arguments.length < 1 || type === undefined || type === null) return false;
                return !!globalThis.__aurora_mse_is_type_supported__(String(type));
            }};
            MediaSource.canConstructInDedicatedWorker = false;

            Object.defineProperty(MediaSource.prototype, 'readyState', {{
                get: function() {{ return this._readyState; }},
                enumerable: true,
                configurable: true
            }});
            Object.defineProperty(MediaSource.prototype, 'duration', {{
                get: function() {{
                    return this._readyState === 'closed' ? NaN : this._duration;
                }},
                set: function(v) {{
                    var n = Number(v);
                    if (isNaN(n) || n < 0) {{
                        throw new TypeError('Failed to set \'duration\' on \'MediaSource\': The duration provided is invalid.');
                    }}
                    if (this._readyState !== 'open') {{
                        throw new DOMException('Failed to set \'duration\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
                    }}
                    var items = this.sourceBuffers._items;
                    for (var i = 0; i < items.length; i++) {{
                        if (items[i]._updating) {{
                            throw new DOMException('Failed to set \'duration\' on \'MediaSource\': Updating is true on one or more SourceBuffers.', 'InvalidStateError');
                        }}
                    }}
                    this._duration = n;
                    this._notifyElementUpdate(false);
                }},
                enumerable: true,
                configurable: true
            }});

            MediaSource.prototype._reopen = function() {{
                if (this._readyState !== 'ended') return;
                this._readyState = 'open';
                var self = this;
                queueMicrotask(function() {{
                    if (self._readyState === 'open') {{
                        self.dispatchEvent(new Event('sourceopen'));
                    }}
                }});
            }};

            MediaSource.prototype.addSourceBuffer = function(type) {{
                var mime = String(type || '');
                if (!mime) {{
                    throw new TypeError('Failed to execute \'addSourceBuffer\' on \'MediaSource\': The type provided is empty.');
                }}
                if (this._readyState !== 'open') {{
                    throw new DOMException('Failed to execute \'addSourceBuffer\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
                }}
                if (!MediaSource.isTypeSupported(mime)) {{
                    throw new DOMException('Failed to execute \'addSourceBuffer\' on \'MediaSource\': The type provided (\'' + mime + '\') is unsupported.', 'NotSupportedError');
                }}
                var sb = new SourceBuffer(this, mime);
                this.sourceBuffers._add(sb);
                this.activeSourceBuffers._add(sb);
                return sb;
            }};

            MediaSource.prototype.removeSourceBuffer = function(sb) {{
                if (!(sb instanceof SourceBuffer) || this.sourceBuffers._items.indexOf(sb) < 0) {{
                    throw new DOMException('Failed to execute \'removeSourceBuffer\' on \'MediaSource\': The SourceBuffer provided is not contained in this MediaSource.', 'NotFoundError');
                }}
                if (sb._updating) {{
                    if (sb._pendingOp) sb._pendingOp.aborted = true;
                    sb._pendingOp = null;
                    sb._updating = false;
                    sb.dispatchEvent(new Event('abort'));
                    sb.dispatchEvent(new Event('updateend'));
                }}
                sb._mediaSource = null;
                this.activeSourceBuffers._remove(sb);
                this.sourceBuffers._remove(sb);
            }};

            MediaSource.prototype.endOfStream = function(error) {{
                if (this._readyState !== 'open') {{
                    throw new DOMException('Failed to execute \'endOfStream\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
                }}
                var items = this.sourceBuffers._items;
                for (var i = 0; i < items.length; i++) {{
                    if (items[i]._updating) {{
                        throw new DOMException('Failed to execute \'endOfStream\' on \'MediaSource\': Updating is true on one or more SourceBuffers.', 'InvalidStateError');
                    }}
                }}
                if (error !== undefined && error !== 'network' && error !== 'decode') {{
                    throw new TypeError('Failed to execute \'endOfStream\' on \'MediaSource\': Invalid error value.');
                }}
                this._readyState = 'ended';
                if (!error && (!isFinite(this._duration) || isNaN(this._duration))) {{
                    var maxEnd = 0;
                    for (var j = 0; j < items.length; j++) {{
                        var r = items[j]._ranges;
                        if (r.length && r[r.length - 1][1] > maxEnd) {{
                            maxEnd = r[r.length - 1][1];
                        }}
                    }}
                    if (maxEnd > 0) this._duration = maxEnd;
                }}
                this._notifyElementUpdate(false);
                var self = this;
                queueMicrotask(function() {{
                    self.dispatchEvent(new Event('sourceended'));
                }});
            }};

            MediaSource.prototype.setLiveSeekableRange = function(start, end) {{
                if (this._readyState !== 'open') {{
                    throw new DOMException('Failed to execute \'setLiveSeekableRange\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
                }}
                var s = Number(start);
                var e = Number(end);
                if (!isFinite(s) || !isFinite(e) || s < 0 || s > e) {{
                    throw new TypeError('Invalid live seekable range');
                }}
                this._liveSeekableRange = [s, e];
            }};

            MediaSource.prototype.clearLiveSeekableRange = function() {{
                if (this._readyState !== 'open') {{
                    throw new DOMException('Failed to execute \'clearLiveSeekableRange\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
                }}
                this._liveSeekableRange = null;
            }};

            MediaSource.prototype._computeBuffered = function() {{
                var active = this.activeSourceBuffers._items;
                if (!active.length) return new TimeRanges([]);
                var acc = active[0]._ranges.slice();
                for (var i = 1; i < active.length; i++) {{
                    acc = intersectRanges(acc, active[i]._ranges);
                    if (!acc.length) break;
                }}
                return new TimeRanges(acc);
            }};

            MediaSource.prototype._notifyElementUpdate = function(initReceived) {{
                var el = this._mediaElement;
                if (el && typeof globalThis.__aurora_media_control__ === 'function') {{
                    if (typeof this._duration === 'number' && isFinite(this._duration)) {{
                        globalThis.__aurora_media_control__(el, 'duration', this._duration);
                    }}
                    globalThis.__aurora_media_control__(el, 'ended', this._readyState === 'ended');
                }}
                if (!el || typeof el.__aurora_mse_update__ !== 'function') return;
                var items = this.activeSourceBuffers._items;
                var anyInit = !!initReceived;
                var anyBuffered = false;
                for (var i = 0; i < items.length; i++) {{
                    if (items[i]._hasInit) anyInit = true;
                    if (items[i]._ranges.length > 0) anyBuffered = true;
                }}
                el.__aurora_mse_update__({{
                    duration: this._duration,
                    hasInit: anyInit,
                    hasBuffered: anyBuffered,
                    ended: this._readyState === 'ended'
                }});
            }};

            MediaSource.prototype._attachToElement = function(el) {{
                if (this._readyState !== 'closed' || this._mediaElement) return false;
                this._mediaElement = el;
                this._readyState = 'open';
                var self = this;
                queueMicrotask(function() {{
                    if (self._mediaElement === el && self._readyState === 'open') {{
                        self.dispatchEvent(new Event('sourceopen'));
                    }}
                }});
                return true;
            }};

            MediaSource.prototype._detach = function() {{
                var items = this.sourceBuffers._items.slice();
                for (var i = 0; i < items.length; i++) {{
                    if (items[i]._pendingOp) items[i]._pendingOp.aborted = true;
                    items[i]._pendingOp = null;
                    items[i]._updating = false;
                    items[i]._mediaSource = null;
                }}
                var prevEl = this._mediaElement;
                this.activeSourceBuffers._clear();
                this.sourceBuffers._clear();
                this._mediaElement = null;
                this._duration = NaN;
                this._liveSeekableRange = null;
                if (prevEl && typeof globalThis.__aurora_media_control__ === 'function') {{
                    globalThis.__aurora_media_control__(prevEl, 'detach', 0);
                }}
                if (this._readyState !== 'closed') {{
                    this._readyState = 'closed';
                    this.dispatchEvent(new Event('sourceclose'));
                }}
            }};

            globalThis.TimeRanges = TimeRanges;
            globalThis.SourceBufferList = SourceBufferList;
            globalThis.SourceBuffer = SourceBuffer;
            globalThis.MediaSource = MediaSource;

            // ---------------------------------------------------------------
            // Object URL registry (Blob + MediaSource)
            // ---------------------------------------------------------------
            var objectUrls = new Map();
            var nextObjectUrlId = 1;

            function createObjectURL(obj) {{
                var isMediaSource = obj instanceof MediaSource;
                var isBlob = typeof Blob === 'function' && obj instanceof Blob;
                if (!isMediaSource && !isBlob) {{
                    throw new TypeError('Failed to execute \'createObjectURL\' on \'URL\': Overload resolution failed.');
                }}
                var url = 'blob:aurora/' + (nextObjectUrlId++);
                objectUrls.set(url, obj);
                return url;
            }}

            function revokeObjectURL(url) {{
                objectUrls.delete(String(url));
            }}

            if (typeof globalThis.URL === 'function') {{
                globalThis.URL.createObjectURL = createObjectURL;
                globalThis.URL.revokeObjectURL = revokeObjectURL;
            }}
            globalThis.__aurora_resolve_object_url__ = function(url) {{
                var key = String(url || '');
                return objectUrls.has(key) ? objectUrls.get(key) : null;
            }};
        }})();
        "#,
        quota = SOURCE_BUFFER_QUOTA_BYTES,
    );

    if let Some(code) = v8::String::new(scope, &source)
        && let Some(script) = v8::Script::compile(scope, code, None)
        && script.run(scope).is_none()
    {
        let msg = scope
            .exception()
            .and_then(|e| e.to_string(scope))
            .map(|s| s.to_rust_string_lossy(scope))
            .unwrap_or_else(|| "unknown error".into());
        log::warn!(target: "aurora::js", "[JS] media_source bootstrap failed: {msg}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box_wrap(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let len = (8 + payload.len()) as u32;
        let mut out = Vec::with_capacity(len as usize);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(payload);
        out
    }

    fn build_init_segment(mvhd_ts: u32, mvhd_dur: u32, mdhd_ts: u32, trex_dur: u32) -> Vec<u8> {
        let mut mvhd = vec![0u8; 20];
        mvhd[12..16].copy_from_slice(&mvhd_ts.to_be_bytes());
        mvhd[16..20].copy_from_slice(&mvhd_dur.to_be_bytes());

        let mut mdhd = vec![0u8; 20];
        mdhd[12..16].copy_from_slice(&mdhd_ts.to_be_bytes());
        let mdia = box_wrap(b"mdia", &box_wrap(b"mdhd", &mdhd));
        let trak = box_wrap(b"trak", &mdia);

        let mut trex = vec![0u8; 20];
        trex[4..8].copy_from_slice(&1u32.to_be_bytes());
        trex[12..16].copy_from_slice(&trex_dur.to_be_bytes());
        let mvex = box_wrap(b"mvex", &box_wrap(b"trex", &trex));

        let mut moov_payload = Vec::new();
        moov_payload.extend_from_slice(&box_wrap(b"mvhd", &mvhd));
        moov_payload.extend_from_slice(&trak);
        moov_payload.extend_from_slice(&mvex);
        box_wrap(b"moov", &moov_payload)
    }

    fn build_media_segment(base_time: u64, sample_durs: &[u32]) -> Vec<u8> {
        // tfhd: version 0, flags 0, track_id 1
        let mut tfhd = vec![0u8; 8];
        tfhd[4..8].copy_from_slice(&1u32.to_be_bytes());

        // tfdt: version 1 (64-bit baseMediaDecodeTime)
        let mut tfdt = vec![0u8; 12];
        tfdt[0] = 1;
        tfdt[4..12].copy_from_slice(&base_time.to_be_bytes());

        // trun: version 0, flags 0x000100 (sample-duration-present)
        let mut trun = Vec::new();
        trun.extend_from_slice(&[0x00, 0x00, 0x01, 0x00]);
        trun.extend_from_slice(&(sample_durs.len() as u32).to_be_bytes());
        for &d in sample_durs {
            trun.extend_from_slice(&d.to_be_bytes());
        }

        let mut traf_payload = Vec::new();
        traf_payload.extend_from_slice(&box_wrap(b"tfhd", &tfhd));
        traf_payload.extend_from_slice(&box_wrap(b"tfdt", &tfdt));
        traf_payload.extend_from_slice(&box_wrap(b"trun", &trun));
        box_wrap(b"moof", &box_wrap(b"traf", &traf_payload))
    }

    #[test]
    fn mime_support_accepts_youtube_containers_and_rejects_unsupported() {
        assert!(is_mime_supported(r#"video/mp4; codecs="avc1.4d401f""#));
        assert!(is_mime_supported(r#"video/mp4; codecs="avc1.4D400C""#));
        assert!(is_mime_supported(r#"video/mp4; codecs="av01.0.04M.08""#));
        assert!(is_mime_supported(r#"video/mp4; codecs="vp09.00.10.08""#));
        assert!(is_mime_supported(r#"video/mp4; codecs="avc1.4d401f, mp4a.40.2""#));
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
        assert!(!is_mime_supported(r#"audio/mp4; codecs="avc1.4d401f""#));
        assert!(!is_mime_supported(r#"video/ogg; codecs="theora""#));
    }

    #[test]
    fn fmp4_parser_extracts_init_and_fragment_ranges() {
        let init = build_init_segment(1000, 19_000, 90_000, 3_000);
        let parsed_init = parse_media_segment(&init, 0, 0);
        assert_eq!(parsed_init.timescale, Some(90_000));
        assert_eq!(parsed_init.default_sample_duration, Some(3_000));
        assert_eq!(parsed_init.movie_duration, Some(19.0));
        assert!(parsed_init.ranges.is_empty());

        let seg1 = build_media_segment(0, &[3_000; 30]); // 1.0s at 90kHz
        let p1 = parse_media_segment(&seg1, 90_000, 3_000);
        assert_eq!(p1.ranges, vec![(0.0, 1.0)]);

        let seg2 = build_media_segment(90_000, &[3_000; 60]); // [1.0, 3.0]
        let p2 = parse_media_segment(&seg2, 90_000, 3_000);
        assert_eq!(p2.ranges, vec![(1.0, 3.0)]);
    }

    #[test]
    fn fmp4_parser_survives_truncated_and_garbage_input() {
        assert_eq!(parse_media_segment(&[], 0, 0), SegmentParseResult::default());
        assert_eq!(
            parse_media_segment(&[0x00, 0x00, 0x00, 0x00, b'm', b'o', b'o', b'f', 0xFF], 90_000, 0),
            SegmentParseResult::default()
        );
        assert_eq!(
            parse_media_segment(&[0xFF, 0xFF, 0xFF, 0xFF, b'm', b'o', b'o', b'v'], 90_000, 0),
            SegmentParseResult::default()
        );
    }

    #[test]
    fn webm_parser_extracts_cluster_range() {
        // Minimal WebM Cluster: ID 0x1F43B675, Timecode (0xE7) = 2000ms,
        // two SimpleBlocks (0xA3) at rel 0ms and rel 40ms.
        let mut cluster_body = Vec::new();
        // Timecode element: 0xE7, size 2 (0x82), value 2000 (0x07D0)
        cluster_body.extend_from_slice(&[0xE7, 0x82, 0x07, 0xD0]);
        // SimpleBlock 1: 0xA3, size 4 (0x84), track=1 (0x81), rel=0 (0x0000), flags=0x80
        cluster_body.extend_from_slice(&[0xA3, 0x84, 0x81, 0x00, 0x00, 0x80]);
        // SimpleBlock 2: 0xA3, size 4 (0x84), track=1 (0x81), rel=40 (0x0028), flags=0x00
        cluster_body.extend_from_slice(&[0xA3, 0x84, 0x81, 0x00, 0x28, 0x00]);

        let mut cluster = vec![0x1F, 0x43, 0xB6, 0x75, 0x80 | (cluster_body.len() as u8)];
        cluster.extend_from_slice(&cluster_body);

        let parsed = parse_media_segment(&cluster, 1000, 0);
        assert_eq!(parsed.ranges, vec![(2.0, 2.08)]);
    }
}
