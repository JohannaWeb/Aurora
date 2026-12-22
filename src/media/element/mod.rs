//! The state of a media element, and the steps of the HTML spec that change
//! it: <https://html.spec.whatwg.org/multipage/media.html>.
//!
//! Nothing here touches the DOM, script or a decoder. Steps change the state
//! at once and leave the rest to their caller: [`Effect`]s to carry out, and
//! [`Task`]s that run later, from the element's task source. `P` stands for a
//! promise that `play()` returned.

mod playback;
mod resource;
#[cfg(test)]
mod tests;

use super::mse::ReadyState;
use std::collections::BTreeMap;

/// Names of the `DOMException`s that `play()` rejects with.
pub(crate) const ABORT_ERROR: &str = "AbortError";
pub(crate) const NOT_SUPPORTED_ERROR: &str = "NotSupportedError";

/// `HTMLMediaElement.networkState`, with its numeric values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NetworkState {
    Empty = 0,
    Idle = 1,
    Loading = 2,
    NoSource = 3,
}

/// `MediaError.code`, with its numeric values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorCode {
    Network = 2,
    Decode = 3,
    SrcNotSupported = 4,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MediaError {
    pub(crate) code: ErrorCode,
    pub(crate) message: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum PlayerCommand {
    Play,
    Pause,
    Seek(f64),
    Rate(f64),
    Volume(f64),
    Muted(bool),
}

/// Something for the caller to do right after a step, in order.
#[derive(Debug, PartialEq)]
pub(crate) enum Effect<P> {
    /// Run the task with this id from the event loop.
    Schedule(u64),
    /// Resolve the promises, or reject them with the named exception.
    Settle(Vec<P>, Option<&'static str>),
    /// Once the running script is done, choose what to load, unless another
    /// selection has begun by then.
    SelectResource(u64),
    /// Load the chosen resource.
    Fetch,
    /// Stop loading and playing, and let go of the `MediaSource`.
    Detach,
    /// Start playing if the element has an `autoplay` attribute.
    Autoplay,
    Player(PlayerCommand),
}

/// A media element event task. Loading something else cancels it.
#[derive(Debug, PartialEq)]
pub(crate) enum Task<P> {
    Fire(&'static str),
    /// Fire `playing`, and resolve the promises.
    Playing(Vec<P>),
    Resolve(Vec<P>),
    /// Fire `timeupdate` and `pause`, and reject the promises.
    Paused(Vec<P>),
    /// See [`MediaElement::pause_at_end`].
    PauseAtEnd,
    /// Attach the chosen `MediaSource`.
    Attach,
    /// The dedicated media source failure steps:
    /// see [`MediaElement::not_supported`].
    NotSupported {
        plays: Vec<P>,
        message: String,
    },
    /// Fire `error` at the `<source>` that failed, and try the next one.
    SourceFailed,
}

/// Only the steps in this module change the fields.
pub(crate) struct MediaElement<P> {
    pub(crate) network_state: NetworkState,
    pub(crate) ready_state: ReadyState,
    pub(crate) error: Option<MediaError>,
    pub(crate) current_src: String,
    pub(crate) paused: bool,
    pub(crate) ended: bool,
    pub(crate) seeking: bool,
    pub(crate) duration: f64,
    pub(crate) volume: f64,
    pub(crate) muted: bool,
    pub(crate) rate: f64,
    pub(crate) default_rate: f64,
    pub(crate) size: (u32, u32),
    /// The official playback position.
    position: f64,
    /// Where playback is to start, set before there is anything to seek in.
    default_start: f64,
    /// Neither played nor paused since loading, so `autoplay` applies.
    can_autoplay: bool,
    loaded_data_fired: bool,
    /// `preload="none"`: loading waits for `play()`.
    deferred: bool,
    /// Script asked for this load, so `preload="none"` does not defer it.
    explicit_load: bool,
    /// The resource comes from a `<source>`, so others may follow it.
    from_source: bool,
    /// Every `<source>` failed; the next one added is tried.
    awaits_source: bool,
    /// Counts runs of the resource selection algorithm.
    selection: u64,
    pending_plays: Vec<P>,
    tasks: BTreeMap<u64, Task<P>>,
    next_task: u64,
    effects: Vec<Effect<P>>,
}

impl<P> MediaElement<P> {
    pub(crate) fn new(muted: bool) -> Self {
        Self {
            network_state: NetworkState::Empty,
            ready_state: ReadyState::Nothing,
            error: None,
            current_src: String::new(),
            paused: true,
            ended: false,
            seeking: false,
            duration: f64::NAN,
            volume: 1.0,
            muted,
            rate: 1.0,
            default_rate: 1.0,
            size: (0, 0),
            position: 0.0,
            default_start: 0.0,
            can_autoplay: true,
            loaded_data_fired: false,
            deferred: false,
            explicit_load: false,
            from_source: false,
            awaits_source: false,
            selection: 0,
            pending_plays: Vec::new(),
            tasks: BTreeMap::new(),
            next_task: 0,
            effects: Vec::new(),
        }
    }

    /// What the steps since the last call left to do.
    #[must_use]
    pub(crate) fn take_effects(&mut self) -> Vec<Effect<P>> {
        std::mem::take(&mut self.effects)
    }

    /// The task with this id, unless it was cancelled.
    pub(crate) fn take_task(&mut self, id: u64) -> Option<Task<P>> {
        self.tasks.remove(&id)
    }

    pub(crate) fn queue(&mut self, task: Task<P>) {
        self.next_task += 1;
        self.tasks.insert(self.next_task, task);
        self.effects.push(Effect::Schedule(self.next_task));
    }

    fn fire(&mut self, event: &'static str) {
        self.queue(Task::Fire(event));
    }

    fn settle(&mut self, plays: Vec<P>, error: Option<&'static str>) {
        if !plays.is_empty() {
            self.effects.push(Effect::Settle(plays, error));
        }
    }

    fn command(&mut self, command: PlayerCommand) {
        self.effects.push(Effect::Player(command));
    }

    /// `currentTime`.
    pub(crate) fn current_time(&self) -> f64 {
        if self.default_start > 0.0 {
            self.default_start
        } else {
            self.position
        }
    }

    pub(crate) fn set_volume(&mut self, volume: f64) {
        if self.volume != volume {
            self.volume = volume;
            self.command(PlayerCommand::Volume(volume));
            self.fire("volumechange");
        }
    }

    pub(crate) fn set_muted(&mut self, muted: bool) {
        if self.muted != muted {
            self.muted = muted;
            self.command(PlayerCommand::Muted(muted));
            self.fire("volumechange");
        }
    }

    pub(crate) fn set_rate(&mut self, rate: f64) {
        if self.rate != rate {
            self.rate = rate;
            self.command(PlayerCommand::Rate(rate));
            self.fire("ratechange");
        }
    }

    pub(crate) fn set_default_rate(&mut self, rate: f64) {
        if self.default_rate != rate {
            self.default_rate = rate;
            self.fire("ratechange");
        }
    }

    pub(crate) fn set_size(&mut self, size: (u32, u32)) {
        if size.0 > 0 && size.1 > 0 && self.size != size {
            self.size = size;
            self.fire("resize");
        }
    }

    pub(crate) fn set_duration(&mut self, duration: f64) {
        if self.duration == duration || (self.duration.is_nan() && duration.is_nan()) {
            return;
        }
        self.duration = duration;
        self.fire("durationchange");
        if self.position > duration {
            self.seek(duration);
        }
    }
}
