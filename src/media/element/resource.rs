//! Choosing, loading and failing to load a media resource.

use super::{
    ABORT_ERROR, Effect, ErrorCode, MediaElement, MediaError, NOT_SUPPORTED_ERROR, NetworkState,
    Task,
};
use crate::media::mse::ReadyState;

impl<P> MediaElement<P> {
    /// The media element load algorithm. `explicit` if script called `load()`.
    pub(crate) fn load(&mut self, explicit: bool) {
        for task in std::mem::take(&mut self.tasks).into_values() {
            match task {
                Task::Playing(plays) | Task::Resolve(plays) => self.settle(plays, None),
                Task::Paused(plays) => self.settle(plays, Some(ABORT_ERROR)),
                Task::NotSupported { plays, .. } => self.settle(plays, Some(NOT_SUPPORTED_ERROR)),
                Task::Fire(_) | Task::PauseAtEnd | Task::Attach | Task::SourceFailed => {}
            }
        }
        if matches!(
            self.network_state,
            NetworkState::Loading | NetworkState::Idle
        ) {
            self.fire("abort");
        }
        if self.network_state != NetworkState::Empty {
            self.fire("emptied");
            self.effects.push(Effect::Detach);
            self.ready_state = ReadyState::Nothing;
            if !self.paused {
                self.paused = true;
                let plays = std::mem::take(&mut self.pending_plays);
                self.settle(plays, Some(ABORT_ERROR));
            }
            self.seeking = false;
            self.ended = false;
            self.size = (0, 0);
            if self.position != 0.0 {
                self.position = 0.0;
                self.fire("timeupdate");
            }
            self.duration = f64::NAN;
        }
        self.set_rate(self.default_rate);
        self.error = None;
        self.can_autoplay = true;
        self.loaded_data_fired = false;
        self.explicit_load = explicit;
        self.select_resource();
    }

    /// The resource selection algorithm, up to where it waits for the running
    /// script to finish.
    pub(crate) fn select_resource(&mut self) {
        self.network_state = NetworkState::NoSource;
        self.deferred = false;
        self.from_source = false;
        self.awaits_source = false;
        self.selection += 1;
        self.effects.push(Effect::SelectResource(self.selection));
    }

    /// Whether this is still the latest run of the selection algorithm.
    pub(crate) fn is_selecting(&self, selection: u64) -> bool {
        self.selection == selection
    }

    pub(crate) fn selection(&self) -> u64 {
        self.selection
    }

    /// The element names nothing to load.
    pub(crate) fn no_resource(&mut self) {
        self.network_state = NetworkState::Empty;
    }

    /// The element names something to load: `<source>` children, or else a
    /// `src` or `srcObject`.
    pub(crate) fn resource_selected(&mut self, from_source: bool) {
        self.network_state = NetworkState::Loading;
        self.from_source = from_source;
        self.fire("loadstart");
    }

    /// Fetch the resource, or with `preload="none"`, wait for `play()` first.
    pub(crate) fn fetch(&mut self, preload_none: bool, autoplay: bool) {
        let will_play = !self.paused || (autoplay && self.may_autoplay());
        if preload_none && !self.explicit_load && !will_play {
            self.deferred = true;
            self.network_state = NetworkState::Idle;
            self.fire("suspend");
        } else {
            self.effects.push(Effect::Fetch);
        }
    }

    pub(super) fn resume_deferred_fetch(&mut self) {
        if std::mem::take(&mut self.deferred) {
            self.network_state = NetworkState::Loading;
            self.effects.push(Effect::Fetch);
        }
    }

    /// Whether data is still coming in, for a resource that is not a
    /// `MediaSource`.
    pub(super) fn set_loading(&mut self, loading: bool) {
        match (self.network_state, loading) {
            (NetworkState::Idle, true) => self.network_state = NetworkState::Loading,
            (NetworkState::Loading, false) => {
                self.network_state = NetworkState::Idle;
                self.fire("suspend");
            }
            _ => {}
        }
    }

    /// `endOfStream()` was called on the `MediaSource`.
    pub(crate) fn media_source_ended(&mut self) {
        if self.network_state == NetworkState::Loading {
            self.network_state = NetworkState::Idle;
        }
    }

    /// The resource could not be loaded, at all or any further.
    pub(crate) fn load_failed(&mut self, message: &str) {
        if self.ready_state > ReadyState::Nothing {
            self.fail(ErrorCode::Network, message);
        } else if self.from_source {
            self.queue(Task::SourceFailed);
        } else {
            let plays = std::mem::take(&mut self.pending_plays);
            let message = message.to_string();
            self.queue(Task::NotSupported { plays, message });
        }
    }

    /// The loaded media turned out to be broken.
    pub(crate) fn decode_failed(&mut self, message: &str) {
        if self.ready_state > ReadyState::Nothing {
            self.fail(ErrorCode::Decode, message);
        } else {
            self.load_failed(message);
        }
    }

    fn fail(&mut self, code: ErrorCode, message: &str) {
        self.error = Some(MediaError {
            code,
            message: message.to_string(),
        });
        self.network_state = NetworkState::Idle;
        self.fire("error");
    }

    /// [`Task::NotSupported`], up to firing `error`.
    pub(crate) fn not_supported(&mut self, message: String) {
        self.error = Some(MediaError {
            code: ErrorCode::SrcNotSupported,
            message,
        });
        self.effects.push(Effect::Detach);
        self.network_state = NetworkState::NoSource;
    }

    /// There is no further `<source>` to try.
    pub(crate) fn await_source(&mut self) {
        self.network_state = NetworkState::NoSource;
        self.awaits_source = true;
    }

    /// A `<source>` was added. Returns whether to go on trying them.
    pub(crate) fn source_added(&mut self) -> bool {
        let resume = std::mem::take(&mut self.awaits_source);
        if resume {
            self.network_state = NetworkState::Loading;
        }
        resume
    }
}
