//! When a player has to be advanced next, so that the event loop can sleep.

use super::MseMediaPlayer;
use super::readiness::Hold;
use crate::media::direct::DirectSource;
use std::time::{Duration, Instant};

/// How often to look for something a decoder or a loader is working on. They
/// have no way to wake the event loop.
const WORK_POLL: Duration = Duration::from_millis(4);
/// How often to look at the clock when no frame is due, for `timeupdate`, the
/// end, and media running out.
const CLOCK_POLL: Duration = Duration::from_millis(16);
/// A frame due this soon is waited for. The sink shows frames a few
/// milliseconds early, so looking just before would make them uneven.
const FRAME_WAIT_SECS: f64 = 0.021;
/// The clock can be behind where it was expected to be. Trying again at once
/// would keep a processor busy.
const MIN_WAIT: Duration = Duration::from_millis(1);

impl MseMediaPlayer {
    /// When [`Self::advance`] has something to do, unless something changes
    /// before that. `None` while it has nothing to do.
    pub(crate) fn next_advance(&self, now: Instant) -> Option<Instant> {
        if !self.is_active() {
            return None;
        }
        if self.media_changed || self.direct.as_ref().is_some_and(DirectSource::has_news) {
            return Some(now);
        }
        if self.hold != Hold::None || !self.playing || self.has_pending_decode() {
            return Some(now + WORK_POLL);
        }
        let Some(track) = self.video.as_ref() else {
            return Some(now + CLOCK_POLL);
        };
        let Some(frame_secs) = self.video_sink.next_frame_secs() else {
            let is_done = track.producer.is_exhausted() || track.producer.has_failed();
            return Some(now + if is_done { CLOCK_POLL } else { WORK_POLL });
        };
        let ahead = (frame_secs - self.current_time).max(0.0) / self.playback_rate;
        let wait = if ahead <= FRAME_WAIT_SECS {
            Duration::from_secs_f64(ahead)
        } else {
            CLOCK_POLL
        };
        let due = self.last_tick.unwrap_or(now) + wait;
        Some(due.max(now + MIN_WAIT))
    }
}
