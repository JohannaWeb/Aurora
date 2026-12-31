//! Streaming Media Source Extensions (MSE) player, spec-compliant
//! `SourceBufferProcessor` host, and synchronized A/V presentation engine.
//!
//! Architecture (W3C MSE + Ladybird-adapted LibMedia pipeline):
//! ```text
//! JS SourceBuffer.appendBuffer(bytes)
//!   -> SourceBufferProcessor (W3C MSE §3.5 Segment Parser Loop + Coded Frame Processing)
//!     -> ByteStreamParser (strict ISO BMFF / WebM validator & elementary demuxer)
//!     -> TrackBuffer / TrackBufferDemuxer (DTS-ordered compressed CodedFrames)
//!       -> VideoProducer (direct AVCodecContext, bounded 6-frame queue) -> DisplayingVideoSink
//!       -> AudioProducer (direct AVCodecContext, 0.75s prebuffer)       -> AudioSink (master clock)
//! ```

mod direct;
mod playback;
mod readiness;
#[cfg(all(test, feature = "media-ffmpeg"))]
mod readiness_tests;
#[cfg(test)]
mod tests;
mod wakeups;

use super::audio::AudioSink;
use super::coded_frame::{TrackInfo, TrackType, secs_to_us, us_to_secs};
use super::decoder_producers::{AudioProducer, AudioSeek, DisplayingVideoSink, VideoProducer};
use super::source_buffer_processor::{AppendMode, AppendResult, SourceBufferProcessor};
use super::track_buffer::TrackBufferDemuxer;
pub(crate) use super::video_frame::{DecodedVideoFrame, VideoFramePixels, YuvColorSpace};
use crate::media::direct::DirectSource;
pub(crate) use direct::LoadUpdate;
use readiness::Hold;
pub(crate) use readiness::ReadyState;
use std::collections::BTreeMap;
use std::time::Instant;

/// One decoded stereo f32 PCM audio chunk (interleaved stereo @ 48 kHz).
#[derive(Clone)]
pub(crate) struct DecodedAudioChunk {
    pub(crate) pts_secs: f64,
    pub(crate) sample_rate: u32,
    pub(crate) channels: u16,
    pub(crate) samples: Vec<f32>,
}

/// Summary of what changed during [`MseMediaPlayer::advance`].
pub(crate) struct MediaTickUpdate {
    /// New video frame to upload into Blitz (only set when the presented frame changed).
    pub(crate) frame: Option<DecodedVideoFrame>,
    pub(crate) current_time: f64,
    pub(crate) video_width: u32,
    pub(crate) video_height: u32,
    pub(crate) dimensions_changed: bool,
    pub(crate) timeupdate_due: bool,
    pub(crate) newly_ended: bool,
    /// The element's new `readyState`, when it changed.
    pub(crate) ready_state: Option<ReadyState>,
    /// A seek reached its target: every track has decoded media for it.
    pub(crate) seek_completed: bool,
    /// The position is the end of the media.
    pub(crate) at_end: bool,
    /// Whether data is still coming in, unless a `MediaSource` provides it.
    pub(crate) loading: Option<bool>,
    pub(crate) load: LoadUpdate,
}

/// The decoder of the track that plays, bound to the `SourceBuffer` that owns
/// the track: neither outlives the other's removal.
struct ActiveTrack<P> {
    sb_id: u32,
    demuxer: TrackBufferDemuxer,
    producer: P,
}

/// Per-`<video>` / `<audio>` MSE playback engine and presentation clock.
pub(crate) struct MseMediaPlayer {
    source_buffers: BTreeMap<u32, SourceBufferProcessor>,
    video: Option<ActiveTrack<VideoProducer>>,
    video_sink: DisplayingVideoSink,
    audio: Option<ActiveTrack<AudioProducer>>,
    audio_sink: AudioSink,
    /// Frames decoded by video tracks that have since been removed.
    retired_video_frames: u64,

    /// A `MediaSource` feeds this element; without one the clock runs freely.
    has_media_source: bool,
    playing: bool,
    ended: bool,
    media_source_ended: bool,
    hold: Hold,
    seeking: bool,
    ready_state: ReadyState,
    reported_ready_state: ReadyState,
    /// The URL being played, if it is not a `MediaSource`.
    direct: Option<DirectSource>,
    /// Buffered media changed since the last [`MseMediaPlayer::advance`].
    media_changed: bool,
    /// Since when the displayed frame has been far behind the clock.
    video_late_since: Option<Instant>,
    current_time: f64,
    duration: f64,
    playback_rate: f64,
    volume: f64,
    muted: bool,

    last_tick: Option<Instant>,
    last_timeupdate: Option<Instant>,
    video_width: u32,
    video_height: u32,
}

impl Default for MseMediaPlayer {
    fn default() -> Self {
        Self {
            source_buffers: BTreeMap::new(),
            video: None,
            video_sink: DisplayingVideoSink::default(),
            audio: None,
            audio_sink: AudioSink::default(),
            retired_video_frames: 0,
            has_media_source: false,
            playing: false,
            ended: false,
            media_source_ended: false,
            hold: Hold::None,
            seeking: false,
            ready_state: ReadyState::Nothing,
            reported_ready_state: ReadyState::Nothing,
            direct: None,
            media_changed: false,
            video_late_since: None,
            current_time: 0.0,
            duration: f64::NAN,
            playback_rate: 1.0,
            volume: 1.0,
            muted: false,
            last_tick: None,
            last_timeupdate: None,
            video_width: 0,
            video_height: 0,
        }
    }
}

impl MseMediaPlayer {
    /// Register a new W3C MSE `SourceBufferProcessor` for JS `SourceBuffer` `sb_id`.
    pub(crate) fn add_source_buffer(&mut self, sb_id: u32, mime: &str) -> Result<(), String> {
        let processor = SourceBufferProcessor::new(mime)?;
        if !self.has_media_source {
            self.has_media_source = true;
            self.hold_clock(Hold::Preroll);
        }
        self.source_buffers.insert(sb_id, processor);
        Ok(())
    }

    /// Remove a `SourceBufferProcessor` when `MediaSource.removeSourceBuffer` is
    /// called, along with the decoders of its tracks and what they produced.
    pub(crate) fn remove_source_buffer(&mut self, sb_id: u32) {
        self.source_buffers.remove(&sb_id);
        if let Some(track) = self.video.take_if(|track| track.sb_id == sb_id) {
            self.retired_video_frames += track.producer.total_decoded();
            drop(track);
            self.video_sink.clear_for_seek();
        }
        if let Some(track) = self.audio.take_if(|track| track.sb_id == sb_id) {
            drop(track);
            self.audio_sink.clear();
        }
        self.media_changed = true;
    }

    /// Decode a newly found track from the current position, if it is the
    /// first of its type. Playback waits for it.
    fn activate_track(
        &mut self,
        sb_id: u32,
        track_type: TrackType,
        demuxer: &TrackBufferDemuxer,
    ) -> Result<(), String> {
        let target_us = secs_to_us(self.current_time);
        match track_type {
            TrackType::Video if self.video.is_none() => {
                let producer = VideoProducer::spawn(demuxer.clone(), target_us)
                    .map_err(|err| format!("failed to start video decoder: {err}"))?;
                self.video_sink.clear_for_seek();
                self.video = Some(ActiveTrack {
                    sb_id,
                    demuxer: demuxer.clone(),
                    producer,
                });
            }
            TrackType::Audio if self.audio.is_none() => {
                self.audio_sink.ensure_hardware_stream();
                let start = AudioSeek {
                    target_us,
                    epoch: self.audio_sink.seek(self.current_time),
                };
                let queue = self.audio_sink.queue_handle();
                let producer = AudioProducer::spawn(demuxer.clone(), queue, start)
                    .map_err(|err| format!("failed to start audio decoder: {err}"))?;
                self.audio = Some(ActiveTrack {
                    sb_id,
                    demuxer: demuxer.clone(),
                    producer,
                });
            }
            _ => return Ok(()),
        }
        self.hold_clock(Hold::Preroll);
        Ok(())
    }

    /// W3C MSE §3.5.4 Prepare Append + §3.5.12 Coded Frame Eviction.
    /// Returns `Err(())` when `QuotaExceededError` must be thrown.
    pub(crate) fn prepare_append(&mut self, sb_id: u32, new_data_size: usize) -> Result<(), ()> {
        let Some(sb) = self.source_buffers.get_mut(&sb_id) else {
            return Ok(());
        };
        sb.prepare_append(new_data_size, self.current_time)
    }

    /// Run W3C MSE §3.5.1 Segment Parser Loop on `sb_id` and attach newly
    /// discovered video/audio track demuxers to on-demand decoder producers.
    pub(crate) fn append_and_parse(&mut self, sb_id: u32, bytes: &[u8]) -> AppendResult {
        let Some(sb) = self.source_buffers.get_mut(&sb_id) else {
            return AppendResult {
                append_error: Some("SourceBuffer not registered".into()),
                init_segment_received: false,
                init_duration_secs: None,
                highest_end_secs: None,
                new_tracks: Vec::new(),
                timestamp_offset_secs: 0.0,
                timestamp_offset_updated: false,
                has_buffered_frames: false,
            };
        };

        let mut result = sb.append_and_parse(bytes);
        self.media_changed = true;

        if result.append_error.is_none() {
            let new_tracks: &[(TrackInfo, TrackBufferDemuxer)] = &result.new_tracks;
            for (info, demuxer) in new_tracks {
                if let Err(err) = self.activate_track(sb_id, info.track_type, demuxer) {
                    log::error!(target: "aurora::media", "[MEDIA] {err}");
                    result.append_error = Some(err);
                    break;
                }
            }
        }

        result
    }

    /// Query `SourceBuffer.buffered` directly from `sb_id`'s `TrackBuffer`s.
    pub(crate) fn buffered_ranges(&self, sb_id: u32) -> Vec<(f64, f64)> {
        self.source_buffers
            .get(&sb_id)
            .map(|sb| sb.buffered_ranges(self.media_source_ended).to_seconds_vec())
            .unwrap_or_default()
    }

    /// Highest starting and ending presentation timestamps of any buffered coded
    /// frame across all `SourceBuffer`s (used by W3C MSE §2.4.6 Duration Change).
    pub(crate) fn highest_buffered_bounds(&self) -> (f64, f64) {
        let max_start = self
            .source_buffers
            .values()
            .filter_map(|sb| sb.highest_buffered_frame_start_us())
            .max()
            .map(us_to_secs)
            .unwrap_or(0.0);
        let max_end = self
            .source_buffers
            .values()
            .filter_map(|sb| sb.highest_buffered_frame_end_us())
            .max()
            .map(us_to_secs)
            .unwrap_or(0.0);
        (max_start, max_end)
    }

    /// W3C MSE §3.5.9 Coded Frame Removal (`SourceBuffer.remove(start, end)`).
    pub(crate) fn remove_range(&mut self, sb_id: u32, start: f64, end: f64) {
        if let Some(sb) = self.source_buffers.get_mut(&sb_id) {
            let has_audio = sb
                .track_demuxers()
                .iter()
                .any(|d| d.track_type() == TrackType::Audio);
            sb.remove(start, end);
            if has_audio && self.audio.as_ref().is_some_and(|t| t.sb_id == sb_id) {
                self.audio_sink.remove_range(start, end);
            }
            self.media_changed = true;
        }
    }

    /// W3C MSE §3.5.2 Reset Parser State (`SourceBuffer.abort()`).
    pub(crate) fn abort_source_buffer(&mut self, sb_id: u32) {
        if let Some(sb) = self.source_buffers.get_mut(&sb_id) {
            sb.reset_parser_state();
        }
    }

    /// W3C MSE §3.5.6 `SourceBuffer.changeType(mime)`.
    pub(crate) fn change_type(&mut self, sb_id: u32, mime: &str) -> Result<(), String> {
        let Some(sb) = self.source_buffers.get_mut(&sb_id) else {
            return Err("SourceBuffer not registered".into());
        };
        sb.change_type(mime)
    }

    pub(crate) fn is_sb_parsing_media_segment(&self, sb_id: u32) -> bool {
        self.source_buffers
            .get(&sb_id)
            .is_some_and(|sb| sb.is_parsing_media_segment())
    }

    pub(crate) fn set_sb_mode(&mut self, sb_id: u32, mode: AppendMode) {
        if let Some(sb) = self.source_buffers.get_mut(&sb_id) {
            sb.set_mode(mode);
        }
    }

    pub(crate) fn set_sb_timestamp_offset(&mut self, sb_id: u32, offset_secs: f64) {
        if let Some(sb) = self.source_buffers.get_mut(&sb_id) {
            sb.set_timestamp_offset_secs(offset_secs);
        }
    }

    pub(crate) fn set_sb_append_window_start(&mut self, sb_id: u32, start_secs: f64) {
        if let Some(sb) = self.source_buffers.get_mut(&sb_id) {
            sb.set_append_window_start_secs(start_secs);
        }
    }

    pub(crate) fn set_sb_append_window_end(&mut self, sb_id: u32, end_secs: f64) {
        if let Some(sb) = self.source_buffers.get_mut(&sb_id) {
            sb.set_append_window_end_secs(end_secs);
        }
    }
}
