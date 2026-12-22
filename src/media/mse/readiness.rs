//! What the pipeline can present at the playback position, and the
//! `HTMLMediaElement.readyState` that follows from it.
//!
//! Buffered ranges alone do not decide this. A position counts as reached once
//! every active track has decoded media for it, and the clock is held until
//! then (<https://w3c.github.io/media-source/#buffer-monitoring>).

use super::MseMediaPlayer;
use crate::media::coded_frame::{secs_to_us, us_to_secs};
use std::time::{Duration, Instant};

/// Media that must be playable before a held clock starts.
const MIN_START_SECS: f64 = 0.05;
/// Media that counts as enough to play through (as in Ladybird).
const ENOUGH_SECS: f64 = 5.0;
/// Frames further behind than this for longer than the grace period mean that
/// the decoder cannot keep up. Dropping frames makes up for anything less.
const MAX_VIDEO_LAG_SECS: f64 = 0.5;
const VIDEO_LAG_GRACE: Duration = Duration::from_secs(1);

/// `HTMLMediaElement.readyState`, with its numeric values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ReadyState {
    Nothing = 0,
    Metadata = 1,
    CurrentData = 2,
    FutureData = 3,
    EnoughData = 4,
}

/// Why the playback clock does not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hold {
    None,
    /// Nothing has been presented yet since loading, seeking or a new track.
    Preroll,
    /// Playback ran out of media.
    Rebuffer,
}

impl MseMediaPlayer {
    pub(super) fn hold_clock(&mut self, hold: Hold) {
        self.hold = hold;
        self.video_late_since = None;
        self.audio_sink.set_playing(false);
    }

    /// Seconds that play without a break from the current position, infinite up
    /// to the end of the stream. `None` when the position is not buffered.
    pub(super) fn playable_secs(&self) -> Option<f64> {
        if !self.has_media_source {
            return Some(f64::INFINITY);
        }
        let demuxers = [
            self.video.as_ref().map(|track| &track.demuxer),
            self.audio.as_ref().map(|track| &track.demuxer),
        ];
        let position_us = secs_to_us(self.current_time);
        let mut end_us = None;
        for demuxer in demuxers.into_iter().flatten() {
            let track_end = demuxer.playable_end_us(position_us)?;
            end_us = Some(end_us.map_or(track_end, |end: i64| end.min(track_end)));
        }
        match end_us {
            Some(i64::MAX) => Some(f64::INFINITY),
            Some(end) => Some((us_to_secs(end) - self.current_time).max(0.0)),
            None => self.media_source_ended.then_some(f64::INFINITY),
        }
    }

    /// Whether the media's tracks are known. A source buffer added later does
    /// not undo that.
    fn has_metadata(&self) -> bool {
        self.ready_state != ReadyState::Nothing
            || self.direct.as_ref().is_some_and(|d| !d.tracks.is_empty())
            || (!self.source_buffers.is_empty()
                && self
                    .source_buffers
                    .values()
                    .all(|sb| sb.first_init_received()))
    }

    /// Decide whether a held clock may start, whether a seek has arrived, and
    /// the resulting ready state. Returns whether a seek completed.
    pub(super) fn settle(&mut self, now: Instant) -> bool {
        if !self.has_media_source || !self.has_metadata() {
            return false;
        }
        let playable = self.playable_secs();
        let has_current = playable.is_some() && self.position_is_decoded();
        let playable = playable.unwrap_or(0.0);
        if self.hold != Hold::None
            && has_current
            && playable > MIN_START_SECS
            && self.decoders_keep_up()
        {
            self.hold = Hold::None;
            self.last_tick = self.playing.then_some(now);
            self.audio_sink.set_playing(self.playing);
        }
        let seek_completed = self.seeking && has_current;
        self.seeking &= !seek_completed;

        let to_end = self.current_time + playable + 1e-3 >= self.duration;
        self.ready_state = if !has_current {
            ReadyState::Metadata
        } else if self.hold != Hold::None || playable <= 0.0 {
            ReadyState::CurrentData
        } else if playable >= ENOUGH_SECS || to_end {
            ReadyState::EnoughData
        } else {
            ReadyState::FutureData
        };
        seek_completed
    }

    /// Whether every active track has decoded media for the current position.
    fn position_is_decoded(&self) -> bool {
        let video = self.video.as_ref().is_none_or(|track| {
            self.video_sink.current_frame().is_some() || track.producer.has_failed()
        });
        video && (self.hold != Hold::Preroll || self.audio_reaches(self.current_time))
    }

    /// Whether decoded media extends past the position, so playback can start.
    fn decoders_keep_up(&self) -> bool {
        let video = self.video.as_ref().is_none_or(|track| {
            self.video_sink.lag_secs(self.current_time) < 0.1
                || track.producer.has_failed()
                || track.producer.is_exhausted()
        });
        video && self.audio_reaches(self.current_time + MIN_START_SECS)
    }

    /// Whether audio is decoded past `position`, or there is none to wait for.
    pub(super) fn audio_reaches(&self, position: f64) -> bool {
        self.audio.as_ref().is_none_or(|track| {
            // Exhaustion first: by then everything decoded is in the queue.
            track.producer.is_exhausted()
                || track.producer.has_failed()
                || self
                    .audio_sink
                    .decoded_end_secs()
                    .is_some_and(|end| end > position)
        })
    }

    /// Whether video has been far behind the clock for too long to catch up.
    pub(super) fn video_cannot_keep_up(&mut self, now: Instant) -> bool {
        let is_late = self.video_sink.lag_secs(self.current_time) > MAX_VIDEO_LAG_SECS
            && self
                .video
                .as_ref()
                .is_some_and(|track| !track.producer.is_exhausted());
        if !is_late {
            self.video_late_since = None;
            return false;
        }
        let since = *self.video_late_since.get_or_insert(now);
        now.saturating_duration_since(since) > VIDEO_LAG_GRACE
    }

    /// Whether decoders are working towards the current position, so that
    /// advancing the player again soon gets it further.
    pub(crate) fn has_pending_decode(&self) -> bool {
        if self.ready_state < ReadyState::CurrentData
            && self.direct.as_ref().is_some_and(|direct| direct.is_busy())
        {
            return true;
        }
        let playable = match self.playable_secs() {
            Some(secs) if self.has_media_source && self.has_metadata() => secs,
            _ => return false,
        };
        let waiting = self.seeking || (self.hold != Hold::None && playable > MIN_START_SECS);
        waiting
            && self.video.as_ref().is_none_or(|track| {
                self.video_sink.current_frame().is_some()
                    || track.producer.has_failed()
                    || !track.producer.is_exhausted()
            })
    }
}
