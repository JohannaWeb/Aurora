//! The thread that fills a [`DirectSource`](super::DirectSource)'s track
//! buffers.

use super::reader::{MediaAccess, MediaResource};
use super::{LoadEvent, Shared};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;

#[cfg(not(feature = "media-ffmpeg"))]
pub(super) fn run(
    _resource: &MediaResource,
    _access: &MediaAccess,
    shared: &Arc<Shared>,
    events: &Sender<LoadEvent>,
) {
    let _ = events.send(LoadEvent::Failed(
        "built without the media-ffmpeg feature".into(),
    ));
    shared.changed.store(true, Ordering::Release);
    shared.busy.store(false, Ordering::Release);
}

#[cfg(feature = "media-ffmpeg")]
pub(super) fn run(
    resource: &MediaResource,
    access: &MediaAccess,
    shared: &Arc<Shared>,
    events: &Sender<LoadEvent>,
) {
    if let Err(error) = load(resource, access, shared, events) {
        let _ = events.send(LoadEvent::Failed(error));
    }
    shared.changed.store(true, Ordering::Release);
    shared.busy.store(false, Ordering::Release);
}

#[cfg(feature = "media-ffmpeg")]
use buffering::load;

#[cfg(feature = "media-ffmpeg")]
mod buffering {
    use super::super::container::Container;
    use super::super::reader::ResourceReader;
    use super::super::{Playhead, Shared};
    use super::{LoadEvent, MediaAccess, MediaResource};
    use crate::media::coded_frame::US_PER_SEC;
    use crate::media::track_buffer::TrackBufferDemuxer;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::Sender;

    /// How far to buffer ahead: enough for `HAVE_ENOUGH_DATA` until playback
    /// starts, then enough to ride out a slow network.
    const PAUSED_AHEAD_US: i64 = 6 * US_PER_SEC;
    const PLAYING_AHEAD_US: i64 = 30 * US_PER_SEC;
    /// Played media to keep for seeking back.
    const BEHIND_US: i64 = 30 * US_PER_SEC;
    /// Upper bound for one file's buffers, whatever its bit rate.
    const MAX_BYTES: usize = 128 * 1024 * 1024;
    /// How much further back to go when a seek finds nothing.
    const SEEK_BACK_US: i64 = 5 * US_PER_SEC;

    enum Step {
        Read,
        Seek(i64),
        Stop,
    }

    pub(in super::super) fn load(
        resource: &MediaResource,
        access: &MediaAccess,
        shared: &Arc<Shared>,
        events: &Sender<LoadEvent>,
    ) -> Result<(), String> {
        let mut container =
            ResourceReader::open(resource, access, shared).and_then(Container::open)?;
        let tracks: Vec<_> = container
            .tracks()
            .map(|info| (info.clone(), TrackBufferDemuxer::new(info)))
            .collect();
        let buffers: Vec<_> = tracks.iter().map(|(_, buffer)| buffer.clone()).collect();
        let _ = events.send(LoadEvent::Metadata {
            tracks,
            duration_us: container.duration_us(),
        });
        shared.changed.store(true, Ordering::Release);

        let mut at_end = false;
        let mut sought_us = 0;
        loop {
            match shared.next_step(&buffers, at_end) {
                Step::Stop => return Ok(()),
                Step::Seek(target_us) => {
                    if buffers
                        .iter()
                        .all(|b| b.playable_end_us(target_us).is_some())
                    {
                        continue;
                    }
                    for buffer in &buffers {
                        buffer.clear_reached_end_of_stream();
                        buffer.remove_coded_frames_and_dependants_in_range(i64::MIN, i64::MAX);
                    }
                    container.seek(target_us)?;
                    sought_us = target_us;
                    at_end = false;
                }
                Step::Read => match container.next_frame()? {
                    Some((track, frame)) => buffers[track].add_coded_frame(frame),
                    // The times in the last page of an Ogg file count from the
                    // page before it, so on its own it gives no frames.
                    None if sought_us > 0
                        && buffers.iter().all(|b| b.highest_frame_end_us().is_none()) =>
                    {
                        sought_us = (sought_us - SEEK_BACK_US).max(0);
                        container.seek(sought_us)?;
                    }
                    None => {
                        at_end = true;
                        for buffer in &buffers {
                            buffer.set_reached_end_of_stream();
                        }
                        let ends = buffers.iter().filter_map(|b| b.highest_frame_end_us());
                        if let Some(end_us) = ends.max() {
                            let _ = events.send(LoadEvent::Complete { end_us });
                        }
                    }
                },
            }
            shared.changed.store(true, Ordering::Release);
        }
    }

    impl Shared {
        /// What to do next, once there is something to do.
        fn next_step(&self, buffers: &[TrackBufferDemuxer], at_end: bool) -> Step {
            let mut playhead = self.playhead.lock().unwrap();
            loop {
                if self.is_cancelled() {
                    return Step::Stop;
                }
                if let Some(target_us) = playhead.seek_us.take() {
                    self.busy.store(true, Ordering::Release);
                    return Step::Seek(target_us);
                }
                if !at_end && !is_far_enough_ahead(buffers, &playhead) {
                    self.busy.store(true, Ordering::Release);
                    return Step::Read;
                }
                self.busy.store(false, Ordering::Release);
                playhead = self.wake.wait(playhead).unwrap();
            }
        }
    }

    fn is_far_enough_ahead(buffers: &[TrackBufferDemuxer], playhead: &Playhead) -> bool {
        let position_us = playhead.position_us;
        let ahead_us = if playhead.playing {
            PLAYING_AHEAD_US
        } else {
            PAUSED_AHEAD_US
        };
        if buffers.iter().all(|buffer| {
            buffer
                .playable_end_us(position_us)
                .is_some_and(|end| end.saturating_sub(position_us) >= ahead_us)
        }) {
            return true;
        }
        for buffer in buffers {
            buffer.evict_groups_before(position_us - BEHIND_US);
        }
        buffers.iter().map(|b| b.total_bytes()).sum::<usize>() >= MAX_BYTES
    }
}
