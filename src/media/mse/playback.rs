use super::{AudioSeek, Hold, MediaTickUpdate, MseMediaPlayer, ReadyState};
use crate::media::coded_frame::secs_to_us;
use crate::media::direct::{DirectSource, nearest_time};
use crate::media::video_frame::DecodedVideoFrame;
use std::time::{Duration, Instant};

/// Minimum interval between JS `timeupdate` events (HTML spec allows 15–250ms).
const TIMEUPDATE_INTERVAL: Duration = Duration::from_millis(250);

impl MseMediaPlayer {
    /// Load from a `MediaSource`, dropping whatever was loaded before.
    pub(crate) fn attach_media_source(&mut self, playing: bool) {
        self.reset();
        self.has_media_source = true;
        self.playing = playing;
        self.hold_clock(Hold::Preroll);
    }

    pub(crate) fn play(&mut self, now: Instant) {
        if self.ended && self.duration.is_finite() && self.duration > 0.0 {
            self.seek(0.0, now);
        }
        self.playing = true;
        self.ended = false;
        self.last_tick = Some(now);
        self.audio_sink.set_playing(self.hold == Hold::None);
    }

    pub(crate) fn pause(&mut self, now: Instant) {
        self.advance_clock(now);
        self.playing = false;
        self.last_tick = None;
        self.audio_sink.set_playing(false);
    }

    /// Move to `target_secs`. With a `MediaSource` the seek completes, and
    /// playback goes on, once the active tracks have decoded that position.
    pub(crate) fn seek(&mut self, target_secs: f64, now: Instant) {
        let mut t = if target_secs.is_finite() {
            target_secs.max(0.0)
        } else {
            0.0
        };
        if self.duration.is_finite() && self.duration > 0.0 {
            t = t.min(self.duration);
        } else if self.direct.is_some() {
            // A stream without an end only has what is buffered.
            t = nearest_time(&self.direct_buffered(), t).unwrap_or(t);
        }
        self.current_time = t;
        self.ended = false;
        self.last_tick = self.playing.then_some(now);
        if self.has_media_source {
            self.seeking = true;
            self.ready_state = self.ready_state.min(ReadyState::Metadata);
            self.reported_ready_state = self.reported_ready_state.min(ReadyState::Metadata);
            self.hold_clock(Hold::Preroll);
        }

        self.video_sink.clear_for_seek();
        let target_us = secs_to_us(t);
        if let Some(direct) = self.direct.as_ref() {
            direct.seek(target_us);
        }
        let epoch = self.audio_sink.seek(t);
        if let Some(track) = self.video.as_ref() {
            track.producer.seek(target_us);
        }
        if let Some(track) = self.audio.as_ref() {
            track.producer.seek(AudioSeek { target_us, epoch });
        }
    }

    pub(crate) fn set_playback_rate(&mut self, rate: f64, now: Instant) {
        self.advance_clock(now);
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
        self.media_changed |= self.media_source_ended != ended;
        self.media_source_ended = ended;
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
        self.video = None;
        self.audio = None;
        self.retired_video_frames = 0;
        self.video_sink.clear_for_seek();
        self.source_buffers.clear();
        self.direct = None;
        self.audio_sink.set_playing(false);
        self.audio_sink.clear();
        self.has_media_source = false;
        self.playing = false;
        self.ended = false;
        self.media_source_ended = false;
        self.hold = Hold::None;
        self.seeking = false;
        self.ready_state = ReadyState::Nothing;
        self.reported_ready_state = ReadyState::Nothing;
        self.media_changed = false;
        self.video_late_since = None;
        self.current_time = 0.0;
        self.duration = f64::NAN;
        self.last_tick = None;
        self.last_timeupdate = None;
        self.video_width = 0;
        self.video_height = 0;
    }

    /// True while [`MseMediaPlayer::advance`] has something to do: playback, a
    /// decode that is under way, or a change to buffered media to account for.
    pub(crate) fn is_active(&self) -> bool {
        (self.playing && !self.ended)
            || self.media_changed
            || self.direct.as_ref().is_some_and(DirectSource::is_active)
            || self.has_pending_decode()
    }

    pub(crate) fn quality_counts(&self) -> (u64, u64) {
        let total = self.retired_video_frames
            + self
                .video
                .as_ref()
                .map_or(0, |track| track.producer.total_decoded());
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
        self.media_changed = false;
        let size = (self.video_width, self.video_height);
        let load = self.poll_direct();
        self.advance_clock(now);

        let cur_us = secs_to_us(self.current_time);
        if let Some(track) = self.video.as_ref() {
            track.producer.notify_playback_position(cur_us);
        }
        if let Some(track) = self.audio.as_ref() {
            track.producer.notify_playback_position(cur_us);
        }
        self.audio_sink.discard_unheard(self.current_time);

        if let Some(direct) = self.direct.as_ref() {
            direct.set_position(cur_us, self.playing);
        }

        let mut frame_to_present: Option<DecodedVideoFrame> = None;
        let mut dimensions_changed = (self.video_width, self.video_height) != size;

        if let Some(track) = self.video.as_ref()
            && let Some(frame) = self.video_sink.update(&track.producer, self.current_time)
        {
            if frame.width != self.video_width || frame.height != self.video_height {
                self.video_width = frame.width;
                self.video_height = frame.height;
                dimensions_changed = true;
            }
            frame_to_present = Some(frame);
        }
        let seek_completed = self.settle(now);
        let ready_state =
            (self.ready_state != self.reported_ready_state).then_some(self.ready_state);
        self.reported_ready_state = self.ready_state;

        let newly_ended = !prev_ended && self.ended;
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
            ready_state,
            seek_completed,
            at_end: self
                .end_of_stream_secs()
                .is_some_and(|end| self.current_time + 1e-4 >= end),
            loading: self.direct.as_ref().map(DirectSource::is_busy),
            load,
        }
    }

    /// Move the clock over media that is there to play, up to the first
    /// position where a track runs out.
    fn advance_clock(&mut self, now: Instant) {
        if !self.playing || self.ended || self.hold != Hold::None {
            return;
        }
        let next = self.next_position(now);
        let mut limit = self.current_time + self.playable_secs().unwrap_or(0.0);
        if self.duration.is_finite() && self.duration > 0.0 {
            limit = limit.min(self.duration);
        }
        if !self.audio_reaches(next) {
            let decoded_end = self.audio_sink.decoded_end_secs().unwrap_or(0.0);
            limit = limit.min(decoded_end.max(self.current_time));
        }
        if let Some(end) = self.end_of_stream_secs()
            && next.min(limit) + 1e-6 >= end
        {
            self.current_time = end;
            self.ended = true;
            self.playing = false;
            self.audio_sink.set_playing(false);
            return;
        }
        if next >= limit || self.video_cannot_keep_up(now) {
            self.current_time = next.min(limit).max(self.current_time);
            self.hold_clock(Hold::Rebuffer);
        } else {
            self.current_time = next;
        }
    }

    /// Where the audio device, or else the wall clock, puts playback at `now`.
    fn next_position(&mut self, now: Instant) -> f64 {
        let last = self.last_tick.replace(now).unwrap_or(now);
        if let Some(audio_clock) = self.audio_sink.master_clock(now) {
            return audio_clock.max(self.current_time);
        }
        if self.audio_sink.output_is_starting() {
            return self.current_time;
        }
        // Clamp huge single-tick jumps (e.g. window dragged or paused by OS).
        let elapsed = now.saturating_duration_since(last).as_secs_f64().min(0.25);
        self.current_time + elapsed * self.playback_rate
    }

    /// Where playback ends, once the media source has declared an end.
    fn end_of_stream_secs(&self) -> Option<f64> {
        if !self.media_source_ended {
            return None;
        }
        if self.duration.is_finite() && self.duration > 0.0 {
            return Some(self.duration);
        }
        let (_, highest_end) = self.highest_buffered_bounds();
        (highest_end > 0.0).then_some(highest_end)
    }
}
