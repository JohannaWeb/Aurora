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

use super::audio::AudioSink;
use super::coded_frame::{TrackType, secs_to_us, us_to_secs};
use super::decoder_producers::{AudioProducer, DisplayingVideoSink, VideoProducer};
use super::source_buffer_processor::{AppendMode, AppendResult, SourceBufferProcessor};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Minimum interval between JS `timeupdate` events (HTML spec allows 15–250ms).
const TIMEUPDATE_INTERVAL: Duration = Duration::from_millis(250);

/// YUV color matrix signaled by the video decoder.
#[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum YuvColorSpace {
    Bt601 = 0,
    Bt709 = 1,
    Bt2020 = 2,
}

/// Decoded video pixel storage.
///
/// Standard 8-bit `Yuv420p` frames bypass CPU `swscale` entirely and upload
/// directly to GPU `R8Unorm` textures for WGSL YUV->RGBA conversion.
#[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
#[derive(Clone)]
pub(crate) enum VideoFramePixels {
    Yuv420p {
        y: Arc<[u8]>,
        u: Arc<[u8]>,
        v: Arc<[u8]>,
        color_space: YuvColorSpace,
        full_range: bool,
    },
    Rgba8(peniko::Blob<u8>),
}

impl VideoFramePixels {
    /// Convert to tightly packed RGBA8 on CPU (used for headless screenshots and tests).
    pub(crate) fn to_rgba8_blob(&self, width: u32, height: u32) -> peniko::Blob<u8> {
        match self {
            Self::Rgba8(blob) => blob.clone(),
            Self::Yuv420p {
                y,
                u,
                v,
                color_space,
                full_range,
            } => {
                let w = width as usize;
                let h = height as usize;
                let cw = w.div_ceil(2);
                let (kr, kb) = match color_space {
                    YuvColorSpace::Bt601 => (0.299f32, 0.114f32),
                    YuvColorSpace::Bt709 => (0.2126f32, 0.0722f32),
                    YuvColorSpace::Bt2020 => (0.2627f32, 0.0593f32),
                };
                let kg = 1.0 - kr - kb;
                let r_v = 2.0 * (1.0 - kr);
                let b_u = 2.0 * (1.0 - kb);
                let g_u = -2.0 * kb * (1.0 - kb) / kg;
                let g_v = -2.0 * kr * (1.0 - kr) / kg;

                let mut rgba = vec![255u8; w * h * 4];
                for py in 0..h {
                    let cy = py / 2;
                    let y_row = py * w;
                    let uv_row = cy * cw;
                    let out_row = py * w * 4;
                    for px in 0..w {
                        let y_raw = y.get(y_row + px).copied().unwrap_or(0) as f32 / 255.0;
                        let u_raw = u.get(uv_row + (px / 2)).copied().unwrap_or(128) as f32 / 255.0;
                        let v_raw = v.get(uv_row + (px / 2)).copied().unwrap_or(128) as f32 / 255.0;

                        let (yv, cb, cr) = if *full_range {
                            (y_raw, u_raw - 0.5, v_raw - 0.5)
                        } else {
                            (
                                ((y_raw - 16.0 / 255.0) * (255.0 / 219.0)).clamp(0.0, 1.0),
                                (u_raw - 128.0 / 255.0) * (255.0 / 224.0),
                                (v_raw - 128.0 / 255.0) * (255.0 / 224.0),
                            )
                        };
                        let r = (yv + r_v * cr).clamp(0.0, 1.0);
                        let g = (yv + g_u * cb + g_v * cr).clamp(0.0, 1.0);
                        let b = (yv + b_u * cb).clamp(0.0, 1.0);
                        let idx = out_row + px * 4;
                        rgba[idx] = (r * 255.0 + 0.5) as u8;
                        rgba[idx + 1] = (g * 255.0 + 0.5) as u8;
                        rgba[idx + 2] = (b * 255.0 + 0.5) as u8;
                    }
                }
                peniko::Blob::from(rgba)
            }
        }
    }
}

/// One decoded video frame ready for GPU YUV upload or CPU screenshot rasterization.
#[derive(Clone)]
pub(crate) struct DecodedVideoFrame {
    pub(crate) pts_secs: f64,
    pub(crate) duration_secs: f64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: VideoFramePixels,
}

impl DecodedVideoFrame {
    pub(crate) fn to_rgba8_blob(&self) -> peniko::Blob<u8> {
        self.pixels.to_rgba8_blob(self.width, self.height)
    }
}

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

    pub(crate) fn play(&mut self, now: Instant) {
        if self.ended && self.duration.is_finite() && self.duration > 0.0 {
            self.seek(0.0, now);
        }
        self.playing = true;
        self.ended = false;
        self.stalled_for_buffer = false;
        self.last_tick = Some(now);
        self.audio_sink.set_playing(true);
    }

    pub(crate) fn pause(&mut self, now: Instant) {
        self.advance_clock_only(now);
        self.playing = false;
        self.stalled_for_buffer = false;
        self.last_tick = None;
        self.audio_sink.set_playing(false);
    }

    pub(crate) fn seek(&mut self, target_secs: f64, now: Instant) {
        let mut t = if target_secs.is_finite() {
            target_secs.max(0.0)
        } else {
            0.0
        };
        if self.duration.is_finite() && self.duration > 0.0 {
            t = t.min(self.duration);
        }
        self.current_time = t;
        self.ended = false;
        self.stalled_for_buffer = false;
        self.last_tick = self.playing.then_some(now);
        self.audio_sink.seek(t);
        self.video_sink.clear_for_seek();

        let target_us = secs_to_us(t);
        if let Some(vp) = self.video_producer.as_ref() {
            vp.seek(target_us);
        }
        if let Some(ap) = self.audio_producer.as_ref() {
            ap.seek(target_us);
        }
    }

    pub(crate) fn set_playback_rate(&mut self, rate: f64, now: Instant) {
        self.advance_clock_only(now);
        if rate.is_finite() && rate > 0.0 {
            self.playback_rate = rate;
            self.audio_sink.set_playback_rate(rate);
        }
    }

    pub(crate) fn set_volume(&mut self, volume: f64) {
        if volume.is_finite() {
            self.volume = volume.clamp(0.0, 1.0);
            self.audio_sink.set_volume(self.volume);
        }
    }

    pub(crate) fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        self.audio_sink.set_muted(muted);
    }

    pub(crate) fn set_duration(&mut self, duration: f64) {
        if duration >= 0.0 {
            self.duration = duration;
        }
    }

    pub(crate) fn set_media_source_ended(&mut self, ended: bool) {
        self.media_source_ended = ended;
        if ended && self.stalled_for_buffer && self.playing && !self.ended {
            self.stalled_for_buffer = false;
            self.audio_sink.set_playing(true);
        }
        for sb in self.source_buffers.values() {
            if ended {
                sb.set_reached_end_of_stream();
            } else {
                sb.clear_reached_end_of_stream();
            }
        }
    }

    pub(crate) fn reset(&mut self) {
        // Drop producers first so decoder threads wake and terminate cleanly.
        self.video_producer = None;
        self.audio_producer = None;
        self.video_sink.clear_for_seek();
        self.source_buffers.clear();
        self.audio_sink.set_playing(false);
        self.audio_sink.clear();
        self.playing = false;
        self.ended = false;
        self.media_source_ended = false;
        self.stalled_for_buffer = false;
        self.current_time = 0.0;
        self.duration = f64::NAN;
        self.last_tick = None;
        self.last_timeupdate = None;
        self.video_width = 0;
        self.video_height = 0;
    }

    /// True while video is playing or the video producer is decoding the first frame.
    pub(crate) fn is_active(&self) -> bool {
        (self.playing && !self.ended) || self.has_pending_decode()
    }

    /// True while the video decoder producer has frames buffered in its demuxer
    /// and has not yet emitted & presented its first decoded frame.
    pub(crate) fn has_pending_decode(&self) -> bool {
        self.video_sink.current_frame().is_none()
            && self
                .video_producer
                .as_ref()
                .is_some_and(|p| p.awaiting_first_frame() || p.has_queued_frames())
    }

    pub(crate) fn quality_counts(&self) -> (u64, u64) {
        let total = self
            .video_producer
            .as_ref()
            .map(|p| p.total_decoded())
            .unwrap_or(0);
        let dropped = self.video_sink.dropped_frames();
        (total, dropped)
    }

    /// Returns the currently selected decoded video frame, if any.
    pub(crate) fn current_frame(&self) -> Option<DecodedVideoFrame> {
        self.video_sink.current_frame()
    }

    /// Advance the playback clock, pull from `DisplayingVideoSink`, and report
    /// any newly presented frame or media element events.
    pub(crate) fn advance(&mut self, now: Instant) -> MediaTickUpdate {
        let prev_time = self.current_time;
        let prev_ended = self.ended;
        let prev_stalled = self.stalled_for_buffer;
        self.advance_clock_only(now);

        let cur_us = secs_to_us(self.current_time);
        if let Some(ref vp) = self.video_producer {
            vp.notify_playback_position(cur_us);
        }
        if let Some(ref ap) = self.audio_producer {
            ap.notify_playback_position(cur_us);
        }

        let mut frame_to_present: Option<DecodedVideoFrame> = None;
        let mut dimensions_changed = false;

        if let Some(ref producer) = self.video_producer
            && let Some(frame) = self.video_sink.update(producer, self.current_time)
        {
            if frame.width != self.video_width || frame.height != self.video_height {
                self.video_width = frame.width;
                self.video_height = frame.height;
                dimensions_changed = true;
            }
            frame_to_present = Some(frame);
        }

        let newly_ended = !prev_ended && self.ended;
        let newly_waiting = !prev_stalled && self.stalled_for_buffer && !self.ended;
        let newly_resumed = prev_stalled && !self.stalled_for_buffer && self.playing && !self.ended;
        let time_moved = (self.current_time - prev_time).abs() > 1e-4;
        let timeupdate_due = newly_ended
            || (time_moved
                && self
                    .last_timeupdate
                    .is_none_or(|t| now.saturating_duration_since(t) >= TIMEUPDATE_INTERVAL));
        if timeupdate_due {
            self.last_timeupdate = Some(now);
        }

        MediaTickUpdate {
            frame: frame_to_present,
            current_time: self.current_time,
            video_width: self.video_width,
            video_height: self.video_height,
            dimensions_changed,
            timeupdate_due,
            newly_ended,
            newly_waiting,
            newly_resumed,
        }
    }

    fn advance_clock_only(&mut self, now: Instant) {
        if !self.playing || self.ended {
            return;
        }
        let max_playable = self.max_playable_time();
        if self.stalled_for_buffer {
            // Resume automatically once new media data extends past the stall point (or EOS).
            if self.media_source_ended
                || max_playable.is_none_or(|m| m > self.current_time + 0.05)
            {
                self.stalled_for_buffer = false;
                self.audio_sink.set_playing(true);
                self.last_tick = Some(now);
            } else {
                self.last_tick = Some(now);
                return;
            }
        }

        let mut next = if let Some(audio_clock) = self.audio_sink.master_clock(now) {
            self.last_tick = Some(now);
            audio_clock
        } else {
            let Some(last) = self.last_tick else {
                self.last_tick = Some(now);
                return;
            };
            let dt = now.saturating_duration_since(last).as_secs_f64();
            self.last_tick = Some(now);
            if dt <= 0.0 {
                return;
            }
            // Clamp huge single-tick jumps (e.g. window dragged or paused by OS).
            self.current_time + dt.min(0.25) * self.playback_rate
        };

        if let Some(max_end) = max_playable
            && next >= max_end
        {
            next = max_end;
            if self.media_source_ended
                && (!self.duration.is_finite() || next + 0.05 >= self.duration)
            {
                if self.duration.is_finite() && self.duration > 0.0 {
                    next = self.duration;
                }
                self.ended = true;
                self.playing = false;
                self.audio_sink.set_playing(false);
            } else if !self.media_source_ended && max_end > 0.0 {
                // Reached the end of buffered data while stream is still open:
                // pause audio output and signal `waiting` until more media arrives.
                self.stalled_for_buffer = true;
                self.audio_sink.set_playing(false);
            }
        }
        self.current_time = next;
    }

    fn max_playable_time(&self) -> Option<f64> {
        // When open, playback cannot advance past the shortest buffered track
        // (matching `HTMLMediaElement.buffered` intersection); once ended, tracks
        // extend to the highest buffered end per W3C MSE §2.4.7.
        let mut bound_us: Option<i64> = None;
        for sb in self.source_buffers.values() {
            let end_us = sb.buffered_ranges(self.media_source_ended).highest_end_us();
            if end_us <= 0 {
                continue;
            }
            bound_us = Some(match bound_us {
                None => end_us,
                Some(prev) if self.media_source_ended => prev.max(end_us),
                Some(prev) => prev.min(end_us),
            });
        }
        let mut max_t = bound_us.map(us_to_secs);
        if self.duration.is_finite() && self.duration > 0.0 {
            max_t = Some(max_t.map_or(self.duration, |m| m.min(self.duration)));
        }
        max_t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mse_player_clock_advances_and_reaches_ended() {
        let mut player = MseMediaPlayer::default();
        player.set_duration(2.0);
        player.set_media_source_ended(true);

        let t0 = Instant::now();
        player.play(t0);
        assert!(player.is_active());

        let u1 = player.advance(t0 + Duration::from_millis(200));
        assert!((u1.current_time - 0.2).abs() < 1e-3);
        assert!(!u1.newly_ended);

        // Advance in 200ms steps up to 2.0s.
        let mut t = t0 + Duration::from_millis(200);
        let mut ended = false;
        for _ in 0..12 {
            t += Duration::from_millis(200);
            let u = player.advance(t);
            if u.newly_ended {
                ended = true;
                assert!((u.current_time - 2.0).abs() < 1e-3);
                break;
            }
        }
        assert!(ended, "player should fire ended when reaching duration");
        assert!(!player.is_active());
    }

    #[cfg(feature = "media-ffmpeg")]
    #[test]
    fn mse_player_decodes_real_webm_via_direct_packet_pipeline() {
        let webm = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/media/two-frames.webm"
        ))
        .expect("read two-frames.webm");

        let mut player = MseMediaPlayer::default();
        player
            .add_source_buffer(1, r#"video/webm; codecs="vp8""#)
            .expect("addSourceBuffer");
        let res = player.append_and_parse(1, &webm);
        assert!(
            res.append_error.is_none(),
            "unexpected append error: {:?}",
            res.append_error
        );
        assert!(res.init_segment_received);
        assert!(res.has_buffered_frames);
        let ranges = player.buffered_ranges(1);
        assert_eq!(ranges.len(), 1);
        assert!(ranges[0].1 > ranges[0].0);

        // Wait up to 2 seconds for the background VideoProducer to decode the first VP8 frame.
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut got_frame = None;
        while Instant::now() < deadline {
            let u = player.advance(Instant::now());
            if let Some(frame) = u.frame {
                got_frame = Some(frame);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let frame = got_frame.expect("VideoProducer should decode VP8 frame from TrackBuffer");
        assert!(frame.width > 0 && frame.height > 0);
        assert!(
            matches!(frame.pixels, VideoFramePixels::Yuv420p { .. }),
            "VP8 frame should bypass CPU swscale and stay planar YUV420P"
        );
        let rgba = frame.to_rgba8_blob();
        assert_eq!(
            rgba.as_ref().len(),
            (frame.width as usize) * (frame.height as usize) * 4
        );
    }

    #[test]
    fn yuv420p_to_rgba8_converts_limited_and_full_range_accurately() {
        // 2x2 limited-range BT.709 neutral white (Y=235, U=128, V=128) -> (255, 255, 255, 255)
        let white = VideoFramePixels::Yuv420p {
            y: vec![235u8; 4].into(),
            u: vec![128u8; 1].into(),
            v: vec![128u8; 1].into(),
            color_space: YuvColorSpace::Bt709,
            full_range: false,
        };
        let rgba = white.to_rgba8_blob(2, 2);
        assert_eq!(rgba.as_ref().len(), 16);
        for px in rgba.as_ref().as_chunks::<4>().0 {
            assert!(px[0] >= 253 && px[1] >= 253 && px[2] >= 253 && px[3] == 255, "got {px:?}");
        }

        // 2x2 full-range BT.601 black (Y=0, U=128, V=128) -> (0, 0, 0, 255)
        let black = VideoFramePixels::Yuv420p {
            y: vec![0u8; 4].into(),
            u: vec![128u8; 1].into(),
            v: vec![128u8; 1].into(),
            color_space: YuvColorSpace::Bt601,
            full_range: true,
        };
        let rgba_b = black.to_rgba8_blob(2, 2);
        for px in rgba_b.as_ref().as_chunks::<4>().0 {
            assert!(px[0] <= 2 && px[1] <= 2 && px[2] <= 2 && px[3] == 255, "got {px:?}");
        }
    }

    #[test]
    fn mse_player_signals_waiting_on_buffer_starvation_and_resumes_when_refilled() {
        let mut player = MseMediaPlayer::default();
        player.set_duration(10.0);
        player.add_source_buffer(1, r#"video/webm; codecs="vp8""#).unwrap();
        let webm = include_bytes!("../../tests/media/two-frames.webm");
        let res = player.append_and_parse(1, webm);
        assert!(res.append_error.is_none());

        let t0 = Instant::now();
        player.play(t0);
        // Advance past the 2-second buffered range while MediaSource is still open.
        let mut saw_waiting = false;
        let mut t = t0;
        for _ in 0..25 {
            t += Duration::from_millis(100);
            let u = player.advance(t);
            if u.newly_waiting {
                saw_waiting = true;
                assert!(!u.newly_ended);
                break;
            }
        }
        assert!(saw_waiting, "expected newly_waiting when hitting end of open buffer");

        // Appending more data at timestampOffset=2.0 must clear the stall and emit newly_resumed.
        player.set_sb_timestamp_offset(1, 2.0);
        let res2 = player.append_and_parse(1, webm);
        assert!(res2.append_error.is_none());
        t += Duration::from_millis(50);
        let u_res = player.advance(t);
        assert!(u_res.newly_resumed, "expected newly_resumed once buffer extends past stall");

        // Ending the stream and advancing to end must finish cleanly.
        player.set_media_source_ended(true);
        player.set_duration(player.current_time);
        let u_end = player.advance(t + Duration::from_millis(50));
        assert!(u_end.newly_ended);
    }
}
