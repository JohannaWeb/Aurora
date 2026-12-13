use super::WebmTrackState;
use super::ebml::{
    BLOCK_DURATION_ID, BLOCK_ID, EbmlRead, REFERENCE_BLOCK_ID, iter_ebml_children, read_ebml_size,
    read_ebml_uint, ticks_to_us,
};
use crate::media::bytestream::{DemuxedCodedFrame, ParseError};
use crate::media::coded_frame::{CodedFrame, TrackType};
use std::collections::BTreeMap;
use std::sync::Arc;

pub(super) fn parse_block_group(
    slice: &[u8],
    base_time_us: i64,
    timestamp_scale_ns: u64,
    tracks: &BTreeMap<u64, WebmTrackState>,
    out: &mut Vec<DemuxedCodedFrame>,
) -> Result<(), ParseError> {
    let mut block_payload: Option<&[u8]> = None;
    let mut block_duration_ticks: Option<u64> = None;
    let mut has_reference_block = false;

    iter_ebml_children(slice, |id, p| {
        match id {
            BLOCK_ID => block_payload = Some(p),
            BLOCK_DURATION_ID => block_duration_ticks = read_ebml_uint(p),
            REFERENCE_BLOCK_ID => has_reference_block = true,
            _ => {}
        }
        Ok(())
    })?;

    if let Some(bp) = block_payload {
        let dur_us = block_duration_ticks.map(|t| ticks_to_us(t as i64, timestamp_scale_ns));
        parse_block(
            bp,
            false,
            dur_us,
            has_reference_block,
            base_time_us,
            timestamp_scale_ns,
            tracks,
            out,
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn parse_block(
    payload: &[u8],
    is_simple_block: bool,
    explicit_duration_us: Option<i64>,
    has_reference_block: bool,
    base_time_us: i64,
    timestamp_scale_ns: u64,
    tracks: &BTreeMap<u64, WebmTrackState>,
    out: &mut Vec<DemuxedCodedFrame>,
) -> Result<(), ParseError> {
    let (track_num_opt, after_track) = match read_ebml_size(payload, 0) {
        EbmlRead::Ok(v) => v,
        _ => {
            return Err(ParseError::Corrupted(
                "invalid WebM block track VINT".into(),
            ));
        }
    };
    let track_num = track_num_opt
        .ok_or_else(|| ParseError::Corrupted("WebM block track number cannot be unknown".into()))?
        as u64;
    if after_track + 3 > payload.len() {
        return Err(ParseError::Corrupted("truncated WebM block header".into()));
    }
    let rel_ticks = i16::from_be_bytes([payload[after_track], payload[after_track + 1]]) as i64;
    let flags = payload[after_track + 2];
    let body = &payload[after_track + 3..];

    let Some(track) = tracks.get(&track_num) else {
        return Err(ParseError::Corrupted(format!(
            "WebM block references unknown track number {track_num}"
        )));
    };

    let pts_us = base_time_us.saturating_add(ticks_to_us(rel_ticks, timestamp_scale_ns));
    let is_keyframe = match track.track_type {
        TrackType::Audio => true,
        _ if is_simple_block => (flags & 0x80) != 0,
        _ => !has_reference_block,
    };
    let lacing = (flags >> 1) & 0x03;
    let slices = unpack_matroska_lacing(body, lacing)?;
    let frame_count = slices.len().max(1) as i64;
    let per_frame_dur_us = explicit_duration_us
        .map(|d| (d / frame_count).max(0))
        .unwrap_or_else(|| (track.default_duration_ns / 1000) as i64);

    for (idx, frame_bytes) in slices.into_iter().enumerate() {
        let frame_pts = pts_us.saturating_add(per_frame_dur_us.saturating_mul(idx as i64));
        out.push(DemuxedCodedFrame {
            track_id: track_num,
            frame: CodedFrame {
                pts_us: frame_pts,
                dts_us: frame_pts,
                duration_us: per_frame_dur_us,
                is_keyframe: is_keyframe && idx == 0,
                data: frame_bytes.to_vec(),
                codec_config: Arc::clone(&track.codec_config),
            },
        });
    }
    Ok(())
}

fn unpack_matroska_lacing(body: &[u8], lacing: u8) -> Result<Vec<&[u8]>, ParseError> {
    if lacing == 0 {
        return Ok(vec![body]);
    }
    let Some(&count_minus_one) = body.first() else {
        return Err(ParseError::Corrupted(
            "truncated Matroska lace header".into(),
        ));
    };
    let frame_count = count_minus_one as usize + 1;
    let mut pos = 1usize;

    match lacing {
        // Xiph lacing
        1 => {
            let mut sizes = Vec::with_capacity(frame_count);
            for _ in 0..frame_count - 1 {
                let mut sz = 0usize;
                loop {
                    let b = *body
                        .get(pos)
                        .ok_or_else(|| ParseError::Corrupted("truncated Xiph lace".into()))?;
                    pos += 1;
                    sz += b as usize;
                    if b != 255 {
                        break;
                    }
                }
                sizes.push(sz);
            }
            slice_laced_frames(body, pos, &sizes)
        }
        // Fixed-size lacing
        2 => {
            let rem = body.len().saturating_sub(pos);
            if !rem.is_multiple_of(frame_count) {
                return Err(ParseError::Corrupted(
                    "Matroska fixed-size lace not divisible by frame count".into(),
                ));
            }
            let sz = rem / frame_count;
            let mut out = Vec::with_capacity(frame_count);
            for _ in 0..frame_count {
                out.push(&body[pos..pos + sz]);
                pos += sz;
            }
            Ok(out)
        }
        // EBML lacing
        3 => {
            let mut sizes = Vec::with_capacity(frame_count);
            let (first_opt, next) = match read_ebml_size(body, pos) {
                EbmlRead::Ok(v) => v,
                _ => return Err(ParseError::Corrupted("truncated EBML lace size".into())),
            };
            let mut prev = first_opt
                .ok_or_else(|| ParseError::Corrupted("invalid EBML lace size".into()))?
                as i64;
            pos = next;
            sizes.push(prev as usize);
            for _ in 1..frame_count - 1 {
                let (delta_opt, next_pos) = match read_ebml_size(body, pos) {
                    EbmlRead::Ok(v) => v,
                    _ => return Err(ParseError::Corrupted("truncated EBML lace delta".into())),
                };
                let vlen = next_pos - pos;
                let raw = delta_opt
                    .ok_or_else(|| ParseError::Corrupted("invalid EBML lace delta".into()))?
                    as i64;
                let bias = (1i64 << (7 * vlen - 1)) - 1;
                prev += raw - bias;
                if prev < 0 {
                    return Err(ParseError::Corrupted(
                        "negative EBML lace frame size".into(),
                    ));
                }
                pos = next_pos;
                sizes.push(prev as usize);
            }
            slice_laced_frames(body, pos, &sizes)
        }
        _ => Err(ParseError::Corrupted("invalid Matroska lacing mode".into())),
    }
}

fn slice_laced_frames<'a>(
    body: &'a [u8],
    mut pos: usize,
    sizes: &[usize],
) -> Result<Vec<&'a [u8]>, ParseError> {
    let mut out = Vec::with_capacity(sizes.len() + 1);
    for &sz in sizes {
        let end = pos
            .checked_add(sz)
            .ok_or_else(|| ParseError::Corrupted("laced frame overflow".into()))?;
        if end > body.len() {
            return Err(ParseError::Corrupted(
                "laced frame exceeds block size".into(),
            ));
        }
        out.push(&body[pos..end]);
        pos = end;
    }
    out.push(&body[pos..]);
    Ok(out)
}

pub(super) fn fill_inferred_durations(frames: &mut [DemuxedCodedFrame]) {
    for i in 0..frames.len() {
        if frames[i].frame.duration_us > 0 {
            continue;
        }
        let tid = frames[i].track_id;
        let pts = frames[i].frame.pts_us;
        let mut inferred = None;
        for next in &frames[i + 1..] {
            if next.track_id == tid && next.frame.pts_us > pts {
                inferred = Some(next.frame.pts_us - pts);
                break;
            }
        }
        if inferred.is_none() {
            // Fall back to previous frame's duration on the same track, or 20ms default (Opus/video).
            for prev in frames[..i].iter().rev() {
                if prev.track_id == tid && prev.frame.duration_us > 0 {
                    inferred = Some(prev.frame.duration_us);
                    break;
                }
            }
        }
        frames[i].frame.duration_us = inferred.unwrap_or(20_000);
    }
}
