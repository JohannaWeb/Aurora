use super::{MediaTickUpdate, MseMediaPlayer};
use crate::media::coded_frame::{secs_to_us, us_to_secs};
use crate::media::video_frame::DecodedVideoFrame;
use std::time::{Duration, Instant};

/// Minimum interval between JS `timeupdate` events (HTML spec allows 15–250ms).
const TIMEUPDATE_INTERVAL: Duration = Duration::from_millis(250);

impl MseMediaPlayer {
    pub(crate) fn play(&mut self, now: Instant) {
        if self.ended && self.duration.is_finite() && self.duration > 0.0 {
            self.seek(0.0, now);
        }
        self.playing = true;
        self.ended = false;
        self.stalled_for_buffer = false;
        self.last_tick = Some(now);
        self.audio_sink.set_playing(true);
    }

    pub(crate) fn pause(&mut self, now: Instant) {
        self.advance_clock_only(now);
        self.playing = false;
        self.stalled_for_buffer = false;
        self.last_tick = None;
        self.audio_sink.set_playing(false);
    }

    pub(crate) fn seek(&mut self, target_secs: f64, now: Instant) {
        let mut t = if target_secs.is_finite() {
            target_secs.max(0.0)
        } else {
            0.0
        };
        if self.duration.is_finite() && self.duration > 0.0 {
            t = t.min(self.duration);
        }
        self.current_time = t;
        self.ended = false;
        self.stalled_for_buffer = false;
        self.last_tick = self.playing.then_some(now);
        self.audio_sink.seek(t);
        self.video_sink.clear_for_seek();

        let target_us = secs_to_us(t);
        if let Some(vp) = self.video_producer.as_ref() {
            vp.seek(target_us);
        }
        if let Some(ap) = self.audio_producer.as_ref() {
            ap.seek(target_us);
        }
    }

    pub(crate) fn set_playback_rate(&mut self, rate: f64, now: Instant) {
        self.advance_clock_only(now);
        if rate.is_finite() && rate > 0.0 {
            self.playback_rate = rate;
            self.audio_sink.set_playback_rate(rate);
        }
    }

    pub(crate) fn set_volume(&mut self, volume: f64) {
        if volume.is_finite() {
            self.volume = volume.clamp(0.0, 1.0);
            self.audio_sink.set_volume(self.volume);
        }
    }

    pub(crate) fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        self.audio_sink.set_muted(muted);
    }

    pub(crate) fn set_duration(&mut self, duration: f64) {
        if duration >= 0.0 {
            self.duration = duration;
        }
    }

    pub(crate) fn set_media_source_ended(&mut self, ended: bool) {
        self.media_source_ended = ended;
        if ended && self.stalled_for_buffer && self.playing && !self.ended {
            self.stalled_for_buffer = false;
            self.audio_sink.set_playing(true);
        }
        for sb in self.source_buffers.values() {
            if ended {
                sb.set_reached_end_of_stream();
            } else {
                sb.clear_reached_end_of_stream();
            }
        }
    }

    pub(crate) fn reset(&mut self) {
        // Drop producers first so decoder threads wake and terminate cleanly.
        self.video_producer = None;
        self.audio_producer = None;
        self.video_sink.clear_for_seek();
        self.source_buffers.clear();
        self.audio_sink.set_playing(false);
        self.audio_sink.clear();
        self.playing = false;
        self.ended = false;
        self.media_source_ended = false;
        self.stalled_for_buffer = false;
        self.current_time = 0.0;
        self.duration = f64::NAN;
        self.last_tick = None;
        self.last_timeupdate = None;
        self.video_width = 0;
        self.video_height = 0;
    }

    /// True while video is playing or the video producer is decoding the first frame.
    pub(crate) fn is_active(&self) -> bool {
        (self.playing && !self.ended) || self.has_pending_decode()
    }

    /// True while the video decoder producer has frames buffered in its demuxer
    /// and has not yet emitted & presented its first decoded frame.
    pub(crate) fn has_pending_decode(&self) -> bool {
        self.video_sink.current_frame().is_none()
            && self
                .video_producer
                .as_ref()
                .is_some_and(|p| p.awaiting_first_frame() || p.has_queued_frames())
    }

    pub(crate) fn quality_counts(&self) -> (u64, u64) {
        let total = self
            .video_producer
            .as_ref()
            .map(|p| p.total_decoded())
            .unwrap_or(0);
        let dropped = self.video_sink.dropped_frames();
        (total, dropped)
    }

    /// Returns the currently selected decoded video frame, if any.
    pub(crate) fn current_frame(&self) -> Option<DecodedVideoFrame> {
        self.video_sink.current_frame()
    }

    /// Advance the playback clock, pull from `DisplayingVideoSink`, and report
    /// any newly presented frame or media element events.
    pub(crate) fn advance(&mut self, now: Instant) -> MediaTickUpdate {
        let prev_time = self.current_time;
        let prev_ended = self.ended;
        let prev_stalled = self.stalled_for_buffer;
        self.advance_clock_only(now);

        let cur_us = secs_to_us(self.current_time);
        if let Some(ref vp) = self.video_producer {
            vp.notify_playback_position(cur_us);
        }
        if let Some(ref ap) = self.audio_producer {
            ap.notify_playback_position(cur_us);
        }

        let mut frame_to_present: Option<DecodedVideoFrame> = None;
        let mut dimensions_changed = false;

        if let Some(ref producer) = self.video_producer
            && let Some(frame) = self.video_sink.update(producer, self.current_time)
        {
            if frame.width != self.video_width || frame.height != self.video_height {
                self.video_width = frame.width;
                self.video_height = frame.height;
                dimensions_changed = true;
            }
            frame_to_present = Some(frame);
        }

        let newly_ended = !prev_ended && self.ended;
        let newly_waiting = !prev_stalled && self.stalled_for_buffer && !self.ended;
        let newly_resumed = prev_stalled && !self.stalled_for_buffer && self.playing && !self.ended;
        let time_moved = (self.current_time - prev_time).abs() > 1e-4;
        let timeupdate_due = newly_ended
            || (time_moved
                && self
                    .last_timeupdate
                    .is_none_or(|t| now.saturating_duration_since(t) >= TIMEUPDATE_INTERVAL));
        if timeupdate_due {
            self.last_timeupdate = Some(now);
        }

        MediaTickUpdate {
            frame: frame_to_present,
            current_time: self.current_time,
            video_width: self.video_width,
            video_height: self.video_height,
            dimensions_changed,
            timeupdate_due,
            newly_ended,
            newly_waiting,
            newly_resumed,
        }
    }

    fn advance_clock_only(&mut self, now: Instant) {
        if !self.playing || self.ended {
            return;
        }
        let max_playable = self.max_playable_time();
        if self.stalled_for_buffer {
            // Resume automatically once new media data extends past the stall point (or EOS).
            if self.media_source_ended || max_playable.is_none_or(|m| m > self.current_time + 0.05)
            {
                self.stalled_for_buffer = false;
                self.audio_sink.set_playing(true);
                self.last_tick = Some(now);
            } else {
                self.last_tick = Some(now);
                return;
            }
        }

        let mut next = if let Some(audio_clock) = self.audio_sink.master_clock(now) {
            self.last_tick = Some(now);
            audio_clock
        } else {
            let Some(last) = self.last_tick else {
                self.last_tick = Some(now);
                return;
            };
            let dt = now.saturating_duration_since(last).as_secs_f64();
            self.last_tick = Some(now);
            if dt <= 0.0 {
                return;
            }
            // Clamp huge single-tick jumps (e.g. window dragged or paused by OS).
            self.current_time + dt.min(0.25) * self.playback_rate
        };

        if let Some(max_end) = max_playable
            && next >= max_end
        {
            next = max_end;
            if self.media_source_ended
                && (!self.duration.is_finite() || next + 0.05 >= self.duration)
            {
                if self.duration.is_finite() && self.duration > 0.0 {
                    next = self.duration;
                }
                self.ended = true;
                self.playing = false;
                self.audio_sink.set_playing(false);
            } else if !self.media_source_ended && max_end > 0.0 {
                // Reached the end of buffered data while stream is still open:
                // pause audio output and signal `waiting` until more media arrives.
                self.stalled_for_buffer = true;
                self.audio_sink.set_playing(false);
            }
        }
        self.current_time = next;
    }

    fn max_playable_time(&self) -> Option<f64> {
        // When open, playback cannot advance past the shortest buffered track
        // (matching `HTMLMediaElement.buffered` intersection); once ended, tracks
        // extend to the highest buffered end per W3C MSE §2.4.7.
        let mut bound_us: Option<i64> = None;
        for sb in self.source_buffers.values() {
            let end_us = sb.buffered_ranges(self.media_source_ended).highest_end_us();
            if end_us <= 0 {
                continue;
            }
            bound_us = Some(match bound_us {
                None => end_us,
                Some(prev) if self.media_source_ended => prev.max(end_us),
                Some(prev) => prev.min(end_us),
            });
        }
        let mut max_t = bound_us.map(us_to_secs);
        if self.duration.is_finite() && self.duration > 0.0 {
            max_t = Some(max_t.map_or(self.duration, |m| m.min(self.duration)));
        }
        max_t
    }
}
