use super::{AppendMode, SourceBufferProcessor};
use crate::media::coded_frame::secs_to_us;

impl SourceBufferProcessor {
    /// W3C MSE §3.5.4 Prepare Append Algorithm + §3.5.12 Coded Frame Eviction.
    /// Returns `Err(())` (`QuotaExceededError`) if the buffer remains full after eviction.
    pub(crate) fn prepare_append(
        &mut self,
        new_data_size: usize,
        current_time_secs: f64,
    ) -> Result<(), ()> {
        let current_time_us = if current_time_secs.is_finite() && current_time_secs >= 0.0 {
            secs_to_us(current_time_secs)
        } else {
            0
        };
        self.run_coded_frame_eviction(new_data_size, current_time_us);
        if self.buffer_full_flag {
            return Err(());
        }
        Ok(())
    }

    /// W3C MSE §3.5.12 Coded Frame Eviction Algorithm.
    pub(crate) fn run_coded_frame_eviction(&mut self, new_data_size: usize, current_time_us: i64) {
        let cap = self.capacity_in_bytes();
        let projected = self.total_buffered_bytes().saturating_add(new_data_size);
        self.buffer_full_flag = projected > cap;
        if !self.buffer_full_flag || self.track_buffers.is_empty() {
            return;
        }

        let bytes_to_evict = projected - cap;
        let mut evicted = 0usize;

        // Pass 1: Plan cross-track earliest-first eviction without holding locks,
        // then drain and recompute ranges once per affected track.
        struct PrefixPlan {
            track_id: u64,
            summary: Vec<(i64, usize)>,
            count: usize,
        }
        let mut prefix_plans: Vec<PrefixPlan> = self
            .track_buffers
            .iter()
            .map(|(&track_id, tb)| PrefixPlan {
                track_id,
                summary: tb.demuxer.evictable_prefix_summary(current_time_us),
                count: 0,
            })
            .collect();
        let mut planned_bytes = 0usize;
        while planned_bytes < bytes_to_evict {
            let mut oldest: Option<(usize, i64)> = None;
            for (idx, plan) in prefix_plans.iter().enumerate() {
                if let Some(&(ts, _)) = plan.summary.get(plan.count)
                    && oldest.is_none_or(|(_, best)| ts < best)
                {
                    oldest = Some((idx, ts));
                }
            }
            let Some((best_idx, _)) = oldest else {
                break;
            };
            let plan = &mut prefix_plans[best_idx];
            let bytes = plan.summary[plan.count].1;
            plan.count += 1;
            planned_bytes = planned_bytes.saturating_add(bytes);
        }
        for plan in prefix_plans {
            if plan.count > 0 {
                evicted += self.track_buffers[&plan.track_id]
                    .demuxer
                    .evict_earliest_batch(plan.count, current_time_us);
            }
        }

        // Pass 2: If still over budget, plan cross-track latest-first eviction,
        // then truncate and recompute ranges once per affected track.
        if evicted < bytes_to_evict {
            struct SuffixPlan {
                track_id: u64,
                summary: Vec<(i64, i64, usize)>,
                count: usize,
            }
            let mut suffix_plans: Vec<SuffixPlan> = self
                .track_buffers
                .iter()
                .map(|(&track_id, tb)| SuffixPlan {
                    track_id,
                    summary: tb.demuxer.evictable_suffix_summary(current_time_us),
                    count: 0,
                })
                .collect();
            let mut planned_suffix_bytes = evicted;
            let mut first_matched_last_dts: Option<(u64, i64)> = None;
            while planned_suffix_bytes < bytes_to_evict {
                let mut latest: Option<(usize, i64)> = None;
                for (idx, plan) in suffix_plans.iter().enumerate() {
                    if let Some(&(ts, _, _)) = plan.summary.get(plan.count)
                        && latest.is_none_or(|(_, best)| ts > best)
                    {
                        latest = Some((idx, ts));
                    }
                }
                let Some((best_idx, _)) = latest else {
                    break;
                };
                let plan = &mut suffix_plans[best_idx];
                let (_, dts, bytes) = plan.summary[plan.count];
                if first_matched_last_dts.is_none()
                    && self.track_buffers[&plan.track_id].last_decode_timestamp_us == Some(dts)
                {
                    first_matched_last_dts = Some((plan.track_id, dts));
                }
                plan.count += 1;
                planned_suffix_bytes = planned_suffix_bytes.saturating_add(bytes);
            }
            let mut matched_reset_dts: Option<i64> = None;
            for plan in suffix_plans {
                if plan.count > 0 {
                    let (_n, removed_dts) = self.track_buffers[&plan.track_id]
                        .demuxer
                        .evict_latest_batch(plan.count, current_time_us);
                    if let Some((match_tid, match_dts)) = first_matched_last_dts
                        && match_tid == plan.track_id
                        && removed_dts.contains(&match_dts)
                    {
                        matched_reset_dts = Some(match_dts);
                    }
                }
            }
            if let Some(rdts) = matched_reset_dts {
                if self.mode == AppendMode::Segments {
                    self.group_end_timestamp_us = rdts;
                } else {
                    self.group_start_timestamp_us = Some(self.group_end_timestamp_us);
                }
                self.unset_all_track_timestamps();
                self.set_all_need_rap(true);
            }
        }

        if self.total_buffered_bytes().saturating_add(new_data_size) <= cap {
            self.buffer_full_flag = false;
        }
    }
}
