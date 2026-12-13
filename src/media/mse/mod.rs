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

mod playback;
#[cfg(test)]
mod tests;

use super::audio::AudioSink;
use super::coded_frame::{TrackType, us_to_secs};
use super::decoder_producers::{AudioProducer, DisplayingVideoSink, VideoProducer};
use super::source_buffer_processor::{AppendMode, AppendResult, SourceBufferProcessor};
pub(crate) use super::video_frame::{DecodedVideoFrame, VideoFramePixels, YuvColorSpace};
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
    pub(crate) newly_waiting: bool,
    pub(crate) newly_resumed: bool,
}

/// Per-`<video>` / `<audio>` MSE playback engine and presentation clock.
pub(crate) struct MseMediaPlayer {
    source_buffers: BTreeMap<u32, SourceBufferProcessor>,
    video_producer: Option<VideoProducer>,
    video_sink: DisplayingVideoSink,
    audio_producer: Option<AudioProducer>,
    audio_sink: AudioSink,

    playing: bool,
    ended: bool,
    media_source_ended: bool,
    stalled_for_buffer: bool,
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
            video_producer: None,
            video_sink: DisplayingVideoSink::default(),
            audio_producer: None,
            audio_sink: AudioSink::default(),
            playing: false,
            ended: false,
            media_source_ended: false,
            stalled_for_buffer: false,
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
        self.source_buffers.insert(sb_id, processor);
        Ok(())
    }

    /// Remove a `SourceBufferProcessor` when `MediaSource.removeSourceBuffer` is called.
    pub(crate) fn remove_source_buffer(&mut self, sb_id: u32) {
        if let Some(sb) = self.source_buffers.remove(&sb_id) {
            sb.set_reached_end_of_stream();
        }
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

        if result.append_error.is_none() {
            for (info, demuxer) in &result.new_tracks {
                match info.track_type {
                    TrackType::Video => {
                        if self.video_producer.is_none() {
                            match VideoProducer::spawn(demuxer.clone()) {
                                Ok(producer) => self.video_producer = Some(producer),
                                Err(err) => {
                                    log::error!(
                                        target: "aurora::media",
                                        "[MEDIA] failed to spawn video decoder thread: {err}"
                                    );
                                    result.append_error =
                                        Some(format!("failed to start video decoder: {err}"));
                                }
                            }
                        }
                    }
                    TrackType::Audio => {
                        if self.audio_producer.is_none() {
                            self.audio_sink.ensure_hardware_stream();
                            let q = self.audio_sink.queue_handle();
                            match AudioProducer::spawn(demuxer.clone(), q) {
                                Ok(producer) => self.audio_producer = Some(producer),
                                Err(err) => {
                                    log::error!(
                                        target: "aurora::media",
                                        "[MEDIA] failed to spawn audio decoder thread: {err}"
                                    );
                                    result.append_error =
                                        Some(format!("failed to start audio decoder: {err}"));
                                }
                            }
                        }
                    }
                    TrackType::Text => {}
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
            if has_audio {
                self.audio_sink.remove_range(start, end);
            }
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
