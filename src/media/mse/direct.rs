//! Playback of a URL or `Blob`, which [`crate::media::direct`] loads.

use super::MseMediaPlayer;
use crate::media::coded_frame::{TrackType, us_to_secs};
use crate::media::direct::{DirectSource, LoadEvent, MediaAccess, MediaResource};

/// What loading a URL changed for the media element.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct LoadUpdate {
    /// The chosen resource, once its metadata is known.
    pub(crate) url: Option<String>,
    pub(crate) duration: Option<f64>,
    pub(crate) failed: bool,
}

impl LoadUpdate {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

impl MseMediaPlayer {
    /// Load the first of `candidates` that can be played, dropping whatever
    /// was loaded before.
    pub(crate) fn load(
        &mut self,
        candidates: Vec<MediaResource>,
        access: MediaAccess,
        playing: bool,
    ) {
        self.attach_media_source(playing);
        self.direct = Some(DirectSource::open(candidates, access));
    }

    /// `HTMLMediaElement.buffered` for a loaded URL.
    pub(crate) fn direct_buffered(&self) -> Vec<(f64, f64)> {
        self.direct
            .as_ref()
            .map(|direct| direct.buffered().to_seconds_vec())
            .unwrap_or_default()
    }

    /// Take in what the loader found out since the last tick.
    pub(super) fn poll_direct(&mut self) -> LoadUpdate {
        let mut update = LoadUpdate::default();
        while let Some(event) = self.direct.as_mut().and_then(DirectSource::poll) {
            match event {
                LoadEvent::Metadata {
                    url,
                    tracks,
                    duration_us,
                } => {
                    update.url = url;
                    for (info, demuxer) in &tracks {
                        if info.track_type == TrackType::Video {
                            self.video_width = info.codec_config.width;
                            self.video_height = info.codec_config.height;
                        }
                        if let Err(error) = self.activate_track(0, info.track_type, demuxer) {
                            log::error!(target: "aurora::media", "[MEDIA] {error}");
                            update.failed = true;
                        }
                    }
                    if let Some(direct) = self.direct.as_mut() {
                        direct.tracks = tracks.into_iter().map(|(_, demuxer)| demuxer).collect();
                    }
                    let duration = duration_us.map_or(f64::INFINITY, us_to_secs);
                    self.duration = duration;
                    update.duration = Some(duration);
                }
                LoadEvent::Complete { end_us } => {
                    self.media_source_ended = true;
                    let end = us_to_secs(end_us);
                    // Containers round their duration.
                    if (self.duration - end).abs() > 1e-3 {
                        self.duration = end;
                        update.duration = Some(end);
                    }
                }
                LoadEvent::Failed(error) => {
                    log::warn!(target: "aurora::media", "[MEDIA] loading failed: {error}");
                    update.failed = true;
                }
            }
        }
        update
    }
}
