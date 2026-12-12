//! Real-time audio output sink (`cpal`) and master A/V sync clock for MSE playback.
//!
//! Decoded audio arrives as interleaved stereo `f32` PCM chunks at 48 kHz (see
//! [`DecodedAudioChunk`]). In interactive runs with `media-ffmpeg` enabled,
//! [`AudioSink`] opens the host's default audio output device lazily on first
//! audio data, mixes/resamples into the device's native sample rate and channel
//! count inside the real-time callback without allocating, and publishes the
//! consumed audio timestamp as the master clock for video synchronization.
//!
//! Automated runs (`AURORA_SCREENSHOT`, `AURORA_HEADLESS`, `AURORA_REPLAY`,
//! `AURORA_RECORD`, and unit tests) never open a hardware audio device.

use super::mse::DecodedAudioChunk;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Maximum buffered decoded PCM samples (~16 MiB, ~43s of 48 kHz stereo f32).
const MAX_QUEUED_SAMPLES: usize = 4 * 1024 * 1024;

/// Shared queue + real-time sample mixer read by the `cpal` audio callback.
pub(crate) struct AudioQueue {
    chunks: VecDeque<DecodedAudioChunk>,
    queued_samples: usize,
    /// Fractional stereo-frame cursor within `chunks[0]`.
    frame_cursor: f64,
    playing: bool,
    volume: f32,
    muted: bool,
    playback_rate: f64,
    /// Presentation timestamp (seconds) of the most recently rendered audio frame.
    clock_secs: Option<f64>,
    clock_updated_at: Option<Instant>,
}

impl Default for AudioQueue {
    fn default() -> Self {
        Self {
            chunks: VecDeque::new(),
            queued_samples: 0,
            frame_cursor: 0.0,
            playing: false,
            volume: 1.0,
            muted: false,
            playback_rate: 1.0,
            clock_secs: None,
            clock_updated_at: None,
        }
    }
}

impl AudioQueue {
    pub(crate) fn push_chunks(&mut self, incoming: Vec<DecodedAudioChunk>) {
        if incoming.is_empty() {
            return;
        }
        // O(1) fast path for monotonic streaming appends (AudioProducer feeding 20ms chunks).
        let is_monotonic = incoming.windows(2).all(|w| w[1].pts_secs > w[0].pts_secs + 1e-4)
            && self.chunks.back().is_none_or(|back| {
                incoming[0].pts_secs > back.pts_secs + 1e-4
                    && chunk_end_secs(&incoming[0]) > chunk_end_secs(back) - 0.005
            });
        if is_monotonic {
            for chunk in incoming {
                if chunk.samples.is_empty() || chunk.sample_rate == 0 || chunk.channels == 0 {
                    continue;
                }
                self.queued_samples += chunk.samples.len();
                self.chunks.push_back(chunk);
            }
            while self.queued_samples > MAX_QUEUED_SAMPLES && self.chunks.len() > 2 {
                if let Some(dropped) = self.chunks.pop_back() {
                    self.queued_samples = self.queued_samples.saturating_sub(dropped.samples.len());
                }
            }
            return;
        }

        // Preserve the currently playing head chunk if we are mid-chunk.
        let active_head = if self.frame_cursor > 0.0 {
            self.chunks.pop_front()
        } else {
            None
        };
        let min_pts = active_head.as_ref().map(|c| chunk_end_secs(c) - 0.005);

        let mut all: Vec<DecodedAudioChunk> = self.chunks.drain(..).collect();
        for chunk in incoming {
            if chunk.samples.is_empty() || chunk.sample_rate == 0 || chunk.channels == 0 {
                continue;
            }
            if let Some(floor) = min_pts
                && chunk_end_secs(&chunk) <= floor
            {
                continue;
            }
            all.push(chunk);
        }
        all.sort_by(|a, b| a.pts_secs.total_cmp(&b.pts_secs));
        all.dedup_by(|a, b| (a.pts_secs - b.pts_secs).abs() < 1e-4);

        self.chunks.clear();
        if let Some(head) = active_head {
            self.chunks.push_back(head);
        }
        for c in all {
            self.chunks.push_back(c);
        }

        self.queued_samples = self.chunks.iter().map(|c| c.samples.len()).sum();
        while self.queued_samples > MAX_QUEUED_SAMPLES && self.chunks.len() > 2 {
            if let Some(dropped) = self.chunks.pop_back() {
                self.queued_samples = self.queued_samples.saturating_sub(dropped.samples.len());
            }
        }
    }

    pub(crate) fn remove_range(&mut self, start: f64, end: f64) {
        let mut kept = VecDeque::with_capacity(self.chunks.len());
        let mut reset_cursor = false;
        for (idx, chunk) in self.chunks.drain(..).enumerate() {
            let c_end = chunk_end_secs(&chunk);
            if c_end <= start || chunk.pts_secs >= end {
                kept.push_back(chunk);
            } else if idx == 0 {
                reset_cursor = true;
            }
        }
        self.chunks = kept;
        if reset_cursor {
            self.frame_cursor = 0.0;
        }
        self.queued_samples = self.chunks.iter().map(|c| c.samples.len()).sum();
    }

    pub(crate) fn seek(&mut self, target_secs: f64) {
        while let Some(front) = self.chunks.front() {
            if chunk_end_secs(front) <= target_secs {
                let dropped = self.chunks.pop_front().unwrap();
                self.queued_samples = self.queued_samples.saturating_sub(dropped.samples.len());
            } else {
                break;
            }
        }
        if let Some(front) = self.chunks.front() {
            let delta = (target_secs - front.pts_secs).max(0.0);
            self.frame_cursor = delta * (front.sample_rate as f64);
        } else {
            self.frame_cursor = 0.0;
        }
        self.clock_secs = None;
        self.clock_updated_at = None;
    }

    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    pub(crate) fn queued_secs(&self) -> f64 {
        self.queued_samples as f64 / (48_000.0 * 2.0)
    }

    pub(crate) fn clear(&mut self) {
        self.chunks.clear();
        self.queued_samples = 0;
        self.frame_cursor = 0.0;
        self.clock_secs = None;
        self.clock_updated_at = None;
    }

    /// Render `out_frames` interleaved stereo/multi-channel frames at
    /// `device_rate` into `out` (length = `out_frames * device_channels`).
    ///
    /// Returns `true` if at least one non-silence sample was rendered from
    /// queued media chunks (so the audio clock is live).
    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    pub(crate) fn render_f32(
        &mut self,
        out: &mut [f32],
        device_rate: u32,
        device_channels: usize,
        now: Instant,
    ) -> bool {
        if device_channels == 0 || device_rate == 0 {
            out.fill(0.0);
            return false;
        }
        if !self.playing || self.chunks.is_empty() {
            out.fill(0.0);
            return false;
        }

        let gain = if self.muted { 0.0 } else { self.volume };
        let rate = self.playback_rate.clamp(0.1, 16.0);
        let mut rendered_any = false;
        let mut last_pts: Option<f64> = None;

        for frame_slice in out.chunks_exact_mut(device_channels) {
            let Some((l, r, pts)) = self.next_stereo_sample(device_rate, rate) else {
                frame_slice.fill(0.0);
                continue;
            };
            rendered_any = true;
            last_pts = Some(pts);

            let ls = l * gain;
            let rs = r * gain;
            if device_channels == 1 {
                frame_slice[0] = 0.5 * (ls + rs);
            } else {
                frame_slice[0] = ls;
                frame_slice[1] = rs;
                for extra in &mut frame_slice[2..] {
                    *extra = 0.0;
                }
            }
        }

        if let Some(pts) = last_pts {
            self.clock_secs = Some(pts);
            self.clock_updated_at = Some(now);
        }
        rendered_any
    }

    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    fn next_stereo_sample(&mut self, device_rate: u32, playback_rate: f64) -> Option<(f32, f32, f64)> {
        loop {
            let front = self.chunks.front()?;
            let src_ch = front.channels as usize;
            let total_frames = front.samples.len() / src_ch.max(1);
            if total_frames == 0 {
                let dropped = self.chunks.pop_front().unwrap();
                self.queued_samples = self.queued_samples.saturating_sub(dropped.samples.len());
                self.frame_cursor = 0.0;
                continue;
            }

            let idx0 = self.frame_cursor.floor() as usize;
            if idx0 >= total_frames {
                let overflow_frames = self.frame_cursor - total_frames as f64;
                let src_rate = front.sample_rate as f64;
                let dropped = self.chunks.pop_front().unwrap();
                self.queued_samples = self.queued_samples.saturating_sub(dropped.samples.len());
                if let Some(next_front) = self.chunks.front() {
                    let overflow_secs = overflow_frames / src_rate.max(1.0);
                    self.frame_cursor = overflow_secs * (next_front.sample_rate as f64);
                } else {
                    self.frame_cursor = 0.0;
                }
                continue;
            }

            let frac = (self.frame_cursor - idx0 as f64) as f32;
            let idx1 = (idx0 + 1).min(total_frames - 1);
            let (l0, r0) = read_stereo_frame(&front.samples, src_ch, idx0);
            let (l1, r1) = read_stereo_frame(&front.samples, src_ch, idx1);
            let l = l0 + (l1 - l0) * frac;
            let r = r0 + (r1 - r0) * frac;
            let pts = front.pts_secs + (self.frame_cursor / front.sample_rate as f64);

            let step = (front.sample_rate as f64 / device_rate as f64) * playback_rate;
            self.frame_cursor += step;
            return Some((l, r, pts));
        }
    }

    pub(crate) fn master_clock(&self, now: Instant) -> Option<f64> {
        if !self.playing {
            return None;
        }
        let base = self.clock_secs?;
        let updated = self.clock_updated_at?;
        let age = now.saturating_duration_since(updated).as_secs_f64();
        // If the hardware callback hasn't fired recently (underflow / stalled),
        // fall back to the wall clock rather than freezing video.
        if age > 0.25 {
            return None;
        }
        Some(base + age.min(0.05) * self.playback_rate)
    }
}

#[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
fn read_stereo_frame(samples: &[f32], channels: usize, frame_idx: usize) -> (f32, f32) {
    let base = frame_idx * channels;
    let l = samples.get(base).copied().unwrap_or(0.0);
    let r = if channels >= 2 {
        samples.get(base + 1).copied().unwrap_or(l)
    } else {
        l
    };
    (l, r)
}

fn chunk_end_secs(chunk: &DecodedAudioChunk) -> f64 {
    let frames = chunk.samples.len() / (chunk.channels.max(1) as usize);
    chunk.pts_secs + (frames as f64 / chunk.sample_rate.max(1) as f64)
}

/// Hardware-backed audio output stream (`cpal`) + shared sample queue.
pub(crate) struct AudioSink {
    queue: Arc<Mutex<AudioQueue>>,
    #[cfg(feature = "media-ffmpeg")]
    _stream: Option<cpal::Stream>,
    #[cfg(feature = "media-ffmpeg")]
    stream_attempted: bool,
}

impl Default for AudioSink {
    fn default() -> Self {
        Self {
            queue: Arc::new(Mutex::new(AudioQueue::default())),
            #[cfg(feature = "media-ffmpeg")]
            _stream: None,
            #[cfg(feature = "media-ffmpeg")]
            stream_attempted: false,
        }
    }
}

impl AudioSink {
    #[allow(dead_code)]
    pub(crate) fn push_chunks(&mut self, chunks: Vec<DecodedAudioChunk>) {
        if chunks.is_empty() {
            return;
        }
        self.ensure_stream();
        if let Ok(mut q) = self.queue.lock() {
            q.push_chunks(chunks);
        }
    }

    pub(crate) fn remove_range(&self, start: f64, end: f64) {
        if let Ok(mut q) = self.queue.lock() {
            q.remove_range(start, end);
        }
    }

    pub(crate) fn seek(&self, target_secs: f64) {
        if let Ok(mut q) = self.queue.lock() {
            q.seek(target_secs);
        }
    }

    pub(crate) fn set_playing(&mut self, playing: bool) {
        if playing {
            self.ensure_stream();
        }
        if let Ok(mut q) = self.queue.lock() {
            q.playing = playing;
            if !playing {
                q.clock_updated_at = None;
            }
        }
        #[cfg(feature = "media-ffmpeg")]
        if let Some(stream) = self._stream.as_ref() {
            use cpal::traits::StreamTrait;
            if playing {
                let _ = stream.play();
            } else {
                let _ = stream.pause();
            }
        }
    }

    pub(crate) fn set_volume(&self, volume: f64) {
        if let Ok(mut q) = self.queue.lock() {
            q.volume = volume.clamp(0.0, 1.0) as f32;
        }
    }

    pub(crate) fn set_muted(&self, muted: bool) {
        if let Ok(mut q) = self.queue.lock() {
            q.muted = muted;
        }
    }

    pub(crate) fn set_playback_rate(&self, rate: f64) {
        if let Ok(mut q) = self.queue.lock() {
            q.playback_rate = rate.clamp(0.1, 16.0);
        }
    }

    pub(crate) fn clear(&self) {
        if let Ok(mut q) = self.queue.lock() {
            q.clear();
        }
    }

    pub(crate) fn queue_handle(&self) -> Arc<Mutex<AudioQueue>> {
        Arc::clone(&self.queue)
    }

    pub(crate) fn ensure_hardware_stream(&mut self) {
        self.ensure_stream();
    }

    /// Returns the audio hardware's current presentation timestamp when actively
    /// streaming audio, or `None` when silent/underflowed/headless.
    pub(crate) fn master_clock(&self, now: Instant) -> Option<f64> {
        self.queue.lock().ok()?.master_clock(now)
    }

    fn ensure_stream(&mut self) {
        #[cfg(feature = "media-ffmpeg")]
        {
            if self._stream.is_some() || self.stream_attempted {
                return;
            }
            self.stream_attempted = true;
            // Never open hardware audio in tests, screenshots, replays, or headless runs.
            if cfg!(test) || crate::fetch::cookies::is_automated_run() {
                return;
            }
            match open_cpal_stream(Arc::clone(&self.queue)) {
                Ok(stream) => {
                    self._stream = Some(stream);
                }
                Err(err) => {
                    log::warn!(target: "aurora::media", "[MEDIA] audio output unavailable: {err}");
                }
            }
        }
    }
}

#[cfg(feature = "media-ffmpeg")]
fn open_cpal_stream(queue: Arc<Mutex<AudioQueue>>) -> Result<cpal::Stream, String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "no default audio output device".to_string())?;
    let supported = device
        .default_output_config()
        .map_err(|e| format!("default_output_config failed: {e}"))?;
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();

    let stream = match sample_format {
        cpal::SampleFormat::F32 => build_typed_stream::<f32>(&device, &config, queue)?,
        cpal::SampleFormat::I16 => build_typed_stream::<i16>(&device, &config, queue)?,
        cpal::SampleFormat::U16 => build_typed_stream::<u16>(&device, &config, queue)?,
        cpal::SampleFormat::I32 => build_typed_stream::<i32>(&device, &config, queue)?,
        cpal::SampleFormat::F64 => build_typed_stream::<f64>(&device, &config, queue)?,
        other => return Err(format!("unsupported sample format: {other:?}")),
    };
    stream
        .play()
        .map_err(|e| format!("stream.play failed: {e}"))?;
    Ok(stream)
}

#[cfg(feature = "media-ffmpeg")]
fn build_typed_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    queue: Arc<Mutex<AudioQueue>>,
) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    use cpal::traits::DeviceTrait;

    let device_rate = config.sample_rate;
    let channels = config.channels as usize;
    let mut scratch = Vec::<f32>::new();

    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                if scratch.len() != data.len() {
                    scratch.resize(data.len(), 0.0);
                }
                if let Ok(mut q) = queue.try_lock() {
                    q.render_f32(&mut scratch, device_rate, channels, Instant::now());
                } else {
                    scratch.fill(0.0);
                }
                for (dst, &src) in data.iter_mut().zip(scratch.iter()) {
                    *dst = T::from_sample(src.clamp(-1.0, 1.0));
                }
            },
            |err| {
                // Transient ALSA/PipeWire xruns on long sessions are expected and recover automatically.
                let msg = err.to_string();
                if msg.contains("underrun") || msg.contains("overrun") {
                    log::debug!(target: "aurora::media", "[MEDIA] audio stream xrun: {msg}");
                } else {
                    log::warn!(target: "aurora::media", "[MEDIA] audio stream error: {msg}");
                }
            },
            None,
        )
        .map_err(|e| format!("build_output_stream failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn make_chunk(pts: f64, frames: usize, left: f32, right: f32) -> DecodedAudioChunk {
        let mut samples = Vec::with_capacity(frames * 2);
        for _ in 0..frames {
            samples.push(left);
            samples.push(right);
        }
        DecodedAudioChunk {
            pts_secs: pts,
            sample_rate: 48_000,
            channels: 2,
            samples,
        }
    }

    #[test]
    fn audio_queue_renders_stereo_volume_mute_and_master_clock() {
        let mut q = AudioQueue {
            playing: true,
            volume: 0.5,
            ..Default::default()
        };
        q.push_chunks(vec![make_chunk(1.0, 4800, 0.8, -0.4)]); // 0.1s at 48kHz

        let t0 = Instant::now();
        let mut buf = vec![0.0f32; 960 * 2]; // 20ms stereo @ 48kHz
        assert!(q.render_f32(&mut buf, 48_000, 2, t0));
        assert!((buf[0] - 0.4).abs() < 1e-4);
        assert!((buf[1] + 0.2).abs() < 1e-4);

        // Master clock should be ~1.02s right after rendering 20ms starting at 1.0s.
        let clk = q.master_clock(t0).expect("clock active");
        assert!((clk - 1.02).abs() < 0.002, "got {clk}");

        // Muted outputs silence while still advancing the clock.
        q.muted = true;
        assert!(q.render_f32(&mut buf, 48_000, 2, t0 + Duration::from_millis(20)));
        assert!(buf.iter().all(|&s| s == 0.0));
        let clk2 = q.master_clock(t0 + Duration::from_millis(20)).unwrap();
        assert!((clk2 - 1.04).abs() < 0.002, "got {clk2}");
    }

    #[test]
    fn audio_queue_seeks_and_scales_playback_rate() {
        let mut q = AudioQueue {
            playing: true,
            playback_rate: 2.0,
            ..Default::default()
        };
        q.push_chunks(vec![
            make_chunk(0.0, 48_000, 0.2, 0.2),
            make_chunk(1.0, 48_000, 0.6, 0.6),
        ]);
        q.seek(1.25);

        let t0 = Instant::now();
        let mut buf = vec![0.0f32; 4800 * 2]; // 0.1s device time -> 0.2s media time at 2x
        assert!(q.render_f32(&mut buf, 48_000, 2, t0));
        assert!((buf[0] - 0.6).abs() < 1e-4);
        let clk = q.master_clock(t0).unwrap();
        assert!((clk - 1.45).abs() < 0.01, "got {clk}");
    }
}
