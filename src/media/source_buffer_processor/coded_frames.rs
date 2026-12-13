use super::{AppendMode, SourceBufferProcessor};
use crate::media::bytestream::DemuxedCodedFrame;
use crate::media::coded_frame::{secs_to_us, us_to_secs};
use std::collections::BTreeMap;

impl SourceBufferProcessor {
    /// W3C MSE §3.5.8 Coded Frame Processing Algorithm.
    /// Returns `true` if `timestamp_offset_us` was modified (e.g. `sequence` mode).
    pub(super) fn run_coded_frame_processing(&mut self, frames: Vec<DemuxedCodedFrame>) -> bool {
        let mut timestamp_offset_updated = false;
        // When a muxed media segment contains frames from multiple tracks, merge
        // per-track decode-order queues by earliest presentation timestamp so
        // each track stays in strict decode order (no false B-frame DTS
        // discontinuities) while `sequence` mode aligns to the earliest PTS
        // across all tracks in the segment.
        let ordered = order_multitrack_frames(frames);
        for DemuxedCodedFrame { track_id, frame } in ordered {
            let mut frame = frame;
            // Ensure non-negative frame duration.
            if frame.duration_us < 0 {
                frame.duration_us = 0;
            }
            let raw_pts = frame.pts_us;
            let raw_dts = frame.dts_us;
            let frame_duration = frame.duration_us;

            // Step 1.1: Loop Top (restarted once on discontinuity).
            let mut restarted = false;
            loop {
                let (mut pts, mut dts) = if self.generate_timestamps_flag {
                    (0i64, 0i64)
                } else {
                    (raw_pts, raw_dts)
                };

                // Step 1.3: sequence mode + group start timestamp -> update timestampOffset.
                if self.mode == AppendMode::Sequence
                    && let Some(group_start) = self.group_start_timestamp_us.take()
                {
                    self.timestamp_offset_us = group_start.saturating_sub(pts);
                    timestamp_offset_updated = true;
                    self.group_end_timestamp_us = group_start;
                    self.unset_all_track_timestamps();
                    self.set_all_need_rap(true);
                }

                // Step 1.4: Apply timestampOffset.
                if self.timestamp_offset_us != 0 {
                    pts = pts.saturating_add(self.timestamp_offset_us);
                    dts = dts.saturating_add(self.timestamp_offset_us);
                }

                // Step 1.5: Look up target track buffer.
                let Some(tb) = self.track_buffers.get(&track_id) else {
                    break;
                };
                let last_dts = tb.last_decode_timestamp_us;
                let last_dur = tb.last_frame_duration_us.unwrap_or(0);

                // Step 1.6: Discontinuity check (floor at 100ms per W3C MSE §3.5.8 so
                // minor 20ms Opus/AAC or VFR jitter never triggers a spurious RAP drop).
                let is_discontinuous = if let Some(ldts) = last_dts {
                    let max_step = last_dur.saturating_mul(2).max(100_000);
                    dts < ldts || dts.saturating_sub(ldts) > max_step
                } else {
                    false
                };

                if is_discontinuous && !restarted {
                    restarted = true;
                    match self.mode {
                        AppendMode::Segments => {
                            self.group_end_timestamp_us = pts;
                        }
                        AppendMode::Sequence => {
                            self.group_start_timestamp_us = Some(self.group_end_timestamp_us);
                        }
                    }
                    self.unset_all_track_timestamps();
                    self.set_all_need_rap(true);
                    continue;
                }

                // Step 1.7: Compute frame end timestamp.
                let frame_end = pts.saturating_add(frame_duration);

                // Step 1.8 & 1.9: Enforce [appendWindowStart, appendWindowEnd] in
                // double-precision seconds (allowing 1us tolerance for separate
                // microsecond rounding of pts and frame_duration).
                let pts_secs = us_to_secs(pts);
                let end_secs = us_to_secs(frame_end);
                let outside_start = pts < self.append_window_start_us
                    && pts_secs < self.append_window_start_secs - 1e-6;
                let outside_end = self.append_window_end_secs.is_finite()
                    && frame_end > self.append_window_end_us
                    && end_secs > self.append_window_end_secs + 1e-6;
                if outside_start || outside_end {
                    if let Some(tb) = self.track_buffers.get_mut(&track_id) {
                        tb.need_random_access_point_flag = true;
                    }
                    break;
                }

                // Step 1.10: Require Random Access Point if flag is set.
                let Some(tb) = self.track_buffers.get_mut(&track_id) else {
                    break;
                };
                if tb.need_random_access_point_flag {
                    if !frame.is_keyframe {
                        break;
                    }
                    tb.need_random_access_point_flag = false;
                }

                // Step 1.14 & 1.15: Remove existing overlapping coded frames and their
                // decoding dependants up to the next RAP:
                // - If highest end timestamp is unset: remove frames in [pts, frame_end).
                // - If highest end timestamp is set and <= pts: remove frames in
                //   [highest_end_timestamp, frame_end).
                // - Otherwise (highest_end_timestamp > pts, e.g. a B-frame within the
                //   same coded frame group): do NOT remove earlier-decoded reference frames.
                let overlap_end = if frame_duration > 0 {
                    frame_end
                } else {
                    pts.saturating_add(1)
                };
                match tb.highest_end_timestamp_us {
                    None => {
                        tb.demuxer
                            .remove_coded_frames_and_dependants_in_range(pts, overlap_end);
                    }
                    Some(het) if het <= pts => {
                        tb.demuxer
                            .remove_coded_frames_and_dependants_in_range(het, overlap_end);
                    }
                    Some(_) => {}
                }

                // Step 1.16: Store coded frame with adjusted timestamps in track buffer.
                frame.pts_us = pts;
                frame.dts_us = dts;
                tb.demuxer.add_coded_frame(frame);

                // Step 1.17 & 1.18: Update last decode timestamp and last frame duration.
                tb.last_decode_timestamp_us = Some(dts);
                tb.last_frame_duration_us = Some(frame_duration);

                // Step 1.19: Update highest end timestamp on track buffer.
                if tb.highest_end_timestamp_us.is_none_or(|h| frame_end > h) {
                    tb.highest_end_timestamp_us = Some(frame_end);
                }

                // Step 1.20: Update group end timestamp.
                if frame_end > self.group_end_timestamp_us {
                    self.group_end_timestamp_us = frame_end;
                }

                // Step 1.21: If generate timestamps flag is true, set timestampOffset = frame_end.
                if self.generate_timestamps_flag {
                    self.timestamp_offset_us = frame_end;
                    timestamp_offset_updated = true;
                }
                break;
            }
        }
        timestamp_offset_updated
    }

    /// W3C MSE §3.5.9 Coded Frame Removal Algorithm (`SourceBuffer.remove(start, end)`).
    pub(crate) fn remove(&mut self, start_secs: f64, end_secs: f64) {
        let start_us = secs_to_us(start_secs.max(0.0));
        let end_us = if end_secs.is_infinite() && end_secs.is_sign_positive() {
            i64::MAX
        } else {
            secs_to_us(end_secs)
        };
        if end_us <= start_us {
            return;
        }

        let mut invalidated_last_dts = false;
        for tb in self.track_buffers.values_mut() {
            let removed_dts = tb
                .demuxer
                .remove_coded_frames_and_dependants_in_range(start_us, end_us);
            if let Some(last_dts) = tb.last_decode_timestamp_us
                && removed_dts.contains(&last_dts)
            {
                invalidated_last_dts = true;
            }
        }
        if invalidated_last_dts {
            if self.mode == AppendMode::Segments {
                self.group_end_timestamp_us = start_us;
            } else {
                self.group_start_timestamp_us = Some(self.group_end_timestamp_us);
            }
            self.unset_all_track_timestamps();
            self.set_all_need_rap(true);
        }

        if self.total_buffered_bytes() < self.capacity_in_bytes() {
            self.buffer_full_flag = false;
        }
    }
}

fn order_multitrack_frames(frames: Vec<DemuxedCodedFrame>) -> Vec<DemuxedCodedFrame> {
    if frames.len() <= 1 {
        return frames;
    }
    let first_id = frames[0].track_id;
    if frames.iter().all(|f| f.track_id == first_id) {
        return frames;
    }
    let total = frames.len();
    let mut queues: BTreeMap<u64, std::collections::VecDeque<DemuxedCodedFrame>> = BTreeMap::new();
    for f in frames {
        queues.entry(f.track_id).or_default().push_back(f);
    }
    let mut out = Vec::with_capacity(total);
    while out.len() < total {
        let next_tid = queues
            .iter()
            .filter_map(|(&tid, q)| q.front().map(|f| (f.frame.pts_us, f.frame.dts_us, tid)))
            .min()
            .map(|(_, _, tid)| tid);
        let Some(tid) = next_tid else { break };
        if let Some(q) = queues.get_mut(&tid)
            && let Some(item) = q.pop_front()
        {
            out.push(item);
        }
    }
    out
}
