//! Media elements that play a URL or a `Blob` rather than a `MediaSource`.
//!
//! A loader thread demuxes the file into track buffers, the same that MSE
//! appends fill, and keeps them filled for some time ahead of the playback
//! position. Everything after that is shared with MSE: decoding, clock,
//! readiness and seeking.

#[cfg(feature = "media-ffmpeg")]
mod container;
mod loader;
mod reader;

pub(crate) use reader::{MediaAccess, MediaResource};

use crate::media::coded_frame::{TimeRanges, TrackInfo};
use crate::media::track_buffer::TrackBufferDemuxer;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Condvar, Mutex};

/// What the loader found out, in order.
pub(crate) enum LoadEvent {
    Metadata {
        tracks: Vec<(TrackInfo, TrackBufferDemuxer)>,
        duration_us: Option<i64>,
    },
    /// The file was read to its end, which is at `end_us`.
    Complete { end_us: i64 },
    /// Loading stopped for good.
    Failed(String),
}

/// A file being loaded. Dropping it stops the loader.
pub(crate) struct DirectSource {
    shared: Arc<Shared>,
    events: Receiver<LoadEvent>,
    pub(crate) tracks: Vec<TrackBufferDemuxer>,
}

/// State shared with the loader thread.
#[derive(Default)]
struct Shared {
    playhead: Mutex<Playhead>,
    wake: Condvar,
    cancelled: AtomicBool,
    /// The loader is fetching or demuxing, rather than far enough ahead.
    busy: AtomicBool,
    /// There are new frames or events since the player last looked.
    changed: AtomicBool,
}

#[derive(Default)]
struct Playhead {
    position_us: i64,
    playing: bool,
    seek_us: Option<i64>,
}

impl Shared {
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

impl DirectSource {
    pub(crate) fn open(resource: MediaResource, access: MediaAccess) -> Self {
        let shared = Arc::new(Shared {
            busy: AtomicBool::new(true),
            ..Shared::default()
        });
        let (sender, events) = channel();
        let loader_shared = Arc::clone(&shared);
        let loader_sender = sender.clone();
        let spawned = std::thread::Builder::new()
            .name("aurora-media-loader".into())
            .spawn(move || loader::run(&resource, &access, &loader_shared, &loader_sender));
        if let Err(error) = spawned {
            let _ = sender.send(LoadEvent::Failed(error.to_string()));
            shared.busy.store(false, Ordering::Release);
        }
        Self {
            shared,
            events,
            tracks: Vec::new(),
        }
    }

    /// The next thing the loader found out, if any.
    pub(crate) fn poll(&mut self) -> Option<LoadEvent> {
        self.shared.changed.store(false, Ordering::Release);
        self.events.try_recv().ok()
    }

    /// Whether there is, or soon will be, something for the player to act on.
    pub(crate) fn is_active(&self) -> bool {
        self.is_busy() || self.has_news()
    }

    /// Whether there are new frames or events since the player last looked.
    pub(crate) fn has_news(&self) -> bool {
        self.shared.changed.load(Ordering::Acquire)
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.shared.busy.load(Ordering::Acquire)
    }

    /// Tell the loader where playback is, so it stays ahead of that.
    pub(crate) fn set_position(&self, position_us: i64, playing: bool) {
        let mut playhead = self.shared.playhead.lock().unwrap();
        if playhead.playing != playing || playhead.position_us.abs_diff(position_us) > 250_000 {
            playhead.position_us = position_us;
            playhead.playing = playing;
            self.shared.wake.notify_all();
        }
    }

    pub(crate) fn seek(&self, target_us: i64) {
        let mut playhead = self.shared.playhead.lock().unwrap();
        playhead.position_us = target_us;
        playhead.seek_us = Some(target_us);
        // Until the loader has looked at this, there may be more to come.
        self.shared.busy.store(true, Ordering::Release);
        self.shared.wake.notify_all();
    }

    /// The times at which every track has media.
    pub(crate) fn buffered(&self) -> TimeRanges {
        let mut ranges = self.tracks.iter().map(|track| track.track_buffer_ranges());
        let first = ranges.next().unwrap_or_else(TimeRanges::new);
        ranges.fold(first, |common, ranges| common.intersection(&ranges))
    }
}

/// The time in `ranges` (in seconds) that is closest to `time`.
pub(crate) fn nearest_time(ranges: &[(f64, f64)], time: f64) -> Option<f64> {
    let distance = |it: &f64| (it - time).abs();
    ranges
        .iter()
        .map(|&(start, end)| time.clamp(start, end))
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
}

impl Drop for DirectSource {
    fn drop(&mut self) {
        let _playhead = self.shared.playhead.lock();
        self.shared.cancelled.store(true, Ordering::Release);
        self.shared.wake.notify_all();
    }
}
