//! Playing, pausing, seeking and reaching the end.

use super::{
    Effect, ErrorCode, MediaElement, NOT_SUPPORTED_ERROR, NetworkState, PlayerCommand, Task,
};
use crate::media::mse::{MediaTickUpdate, ReadyState};

impl<P> MediaElement<P> {
    /// `play()`, which returned `promise`.
    pub(crate) fn play(&mut self, promise: P) {
        let is_unsupported =
            |error: &super::MediaError| matches!(error.code, ErrorCode::SrcNotSupported);
        if self.error.as_ref().is_some_and(is_unsupported) {
            return self.settle(vec![promise], Some(NOT_SUPPORTED_ERROR));
        }
        self.pending_plays.push(promise);
        if self.network_state == NetworkState::Empty {
            self.select_resource();
        }
        self.resume_deferred_fetch();
        if self.ended {
            self.seek(0.0);
        }
        if self.paused {
            self.paused = false;
            self.fire("play");
            if self.ready_state <= ReadyState::CurrentData {
                self.fire("waiting");
            } else {
                self.notify_about_playing();
            }
        } else if self.ready_state >= ReadyState::FutureData {
            let plays = std::mem::take(&mut self.pending_plays);
            self.queue(Task::Resolve(plays));
        }
        self.can_autoplay = false;
        self.command(PlayerCommand::Play);
    }

    /// `pause()`.
    pub(crate) fn pause(&mut self) {
        if self.network_state == NetworkState::Empty {
            self.select_resource();
        }
        self.stop();
    }

    /// The internal pause steps, which leaving the document also runs.
    pub(crate) fn stop(&mut self) {
        self.can_autoplay = false;
        if !self.paused {
            self.paused = true;
            let plays = std::mem::take(&mut self.pending_plays);
            self.queue(Task::Paused(plays));
            self.command(PlayerCommand::Pause);
        }
    }

    /// Like other browsers, do not start sound unasked.
    pub(super) fn may_autoplay(&self) -> bool {
        self.can_autoplay && self.paused && (self.muted || self.volume == 0.0)
    }

    pub(crate) fn autoplay(&mut self) {
        if self.may_autoplay() {
            self.paused = false;
            self.fire("play");
            self.notify_about_playing();
            self.command(PlayerCommand::Play);
        }
    }

    fn notify_about_playing(&mut self) {
        let plays = std::mem::take(&mut self.pending_plays);
        self.queue(Task::Playing(plays));
    }

    /// Setting `currentTime`.
    pub(crate) fn set_current_time(&mut self, time: f64) {
        if self.ready_state == ReadyState::Nothing {
            self.default_start = time;
        } else {
            self.seek(time);
        }
    }

    pub(super) fn seek(&mut self, time: f64) {
        if self.ready_state == ReadyState::Nothing {
            return;
        }
        let end = if self.duration.is_nan() {
            f64::INFINITY
        } else {
            self.duration
        };
        self.position = time.min(end).max(0.0);
        self.ended = false;
        self.seeking = true;
        self.fire("seeking");
        self.command(PlayerCommand::Seek(self.position));
        // The player reports when it has decoded the new position.
        self.set_ready_state(self.ready_state.min(ReadyState::Metadata));
    }

    /// <https://html.spec.whatwg.org/multipage/media.html#ready-states>
    pub(crate) fn set_ready_state(&mut self, next: ReadyState) {
        let previous = self.ready_state;
        if previous == next {
            return;
        }
        let was_playing = !self.paused
            && !self.ended
            && self.error.is_none()
            && previous >= ReadyState::FutureData;
        self.ready_state = next;

        if previous == ReadyState::Nothing {
            self.from_source = false;
            self.fire("loadedmetadata");
            let start = std::mem::take(&mut self.default_start);
            if start > 0.0 {
                self.ready_state = ReadyState::Metadata;
                return self.seek(start);
            }
        }
        if next >= ReadyState::CurrentData && !self.loaded_data_fired {
            self.loaded_data_fired = true;
            self.fire("loadeddata");
        }
        if previous >= ReadyState::FutureData && next <= ReadyState::CurrentData && was_playing {
            self.fire("timeupdate");
            self.fire("waiting");
        }
        if previous <= ReadyState::CurrentData && next >= ReadyState::FutureData {
            self.fire("canplay");
            if !self.paused {
                self.notify_about_playing();
            }
        }
        if next == ReadyState::EnoughData {
            self.fire("canplaythrough");
            self.effects.push(Effect::Autoplay);
        }
    }

    /// Follow what the player reports. `looping` if the element has a `loop`
    /// attribute.
    pub(crate) fn follow(&mut self, update: &MediaTickUpdate, looping: bool) {
        if !self.seeking {
            self.position = update.current_time;
        }
        if let Some(duration) = update.load.duration {
            self.set_duration(duration);
        }
        if update.load.failed {
            return self.load_failed("The media could not be loaded");
        }
        if update.dimensions_changed {
            self.set_size((update.video_width, update.video_height));
        }
        if update.seek_completed && std::mem::take(&mut self.seeking) {
            // A seek completes once there is data at the new position.
            if update.ready_state >= Some(ReadyState::CurrentData) {
                self.set_ready_state(ReadyState::CurrentData);
            }
            self.fire("timeupdate");
            self.fire("seeked");
            if update.at_end {
                self.reach_end(looping);
            }
        }
        if let Some(ready_state) = update.ready_state {
            self.set_ready_state(ready_state);
        }
        if update.newly_ended {
            self.reach_end(looping);
        } else if update.timeupdate_due {
            self.fire("timeupdate");
        }
        if let Some(loading) = update.loading {
            self.set_loading(loading);
        }
    }

    /// <https://html.spec.whatwg.org/multipage/media.html#reaches-the-end>
    fn reach_end(&mut self, looping: bool) {
        if self.ended {
            return;
        }
        if looping {
            self.seek(0.0);
            if !self.paused {
                self.command(PlayerCommand::Play);
            }
            return;
        }
        self.ended = true;
        self.fire("timeupdate");
        self.queue(Task::PauseAtEnd);
        self.fire("ended");
    }

    /// [`Task::PauseAtEnd`]: unless playback went on in the meantime, pause,
    /// and return the promises to reject after firing `pause`.
    pub(crate) fn pause_at_end(&mut self) -> Option<Vec<P>> {
        if !self.ended || self.paused {
            return None;
        }
        self.paused = true;
        self.command(PlayerCommand::Pause);
        Some(std::mem::take(&mut self.pending_plays))
    }
}
