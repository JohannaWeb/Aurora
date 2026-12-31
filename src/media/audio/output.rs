use super::queue::AudioQueue;
#[cfg(feature = "media-ffmpeg")]
use super::speaker::Speaker;
use crate::media::mse::DecodedAudioChunk;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Hardware-backed audio output stream (`cpal`) + shared sample queue.
pub(crate) struct AudioSink {
    queue: Arc<Mutex<AudioQueue>>,
    #[cfg(feature = "media-ffmpeg")]
    stream: Option<Arc<cpal::Stream>>,
    #[cfg(feature = "media-ffmpeg")]
    stream_attempted: bool,
    /// Whether the device asks for samples, or is about to be told not to.
    #[cfg(feature = "media-ffmpeg")]
    is_running: bool,
    /// When playback last started, for telling a device that is starting up
    /// from one that has stopped.
    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    started_at: Option<Instant>,
}

/// How long the output device may take to ask for samples before playback
/// goes on without it.
#[cfg(feature = "media-ffmpeg")]
const OUTPUT_TIMEOUT: Duration = Duration::from_millis(250);
/// How many samples the device asks for at once. It has twice that, so sound
/// goes on when the system lets its thread wait for up to 40 ms.
#[cfg(feature = "media-ffmpeg")]
const BUFFER_FRAMES: u32 = 1024;
/// The most to believe when the device says how long sound takes to be heard.
#[cfg(feature = "media-ffmpeg")]
const MAX_DELAY: Duration = Duration::from_millis(500);
/// How long the device goes on after a pause. Sound fades out in the meantime.
#[cfg(feature = "media-ffmpeg")]
const STOP_DELAY: Duration = Duration::from_millis(80);

impl Default for AudioSink {
    fn default() -> Self {
        Self {
            queue: Arc::new(Mutex::new(AudioQueue::default())),
            #[cfg(feature = "media-ffmpeg")]
            stream: None,
            #[cfg(feature = "media-ffmpeg")]
            stream_attempted: false,
            #[cfg(feature = "media-ffmpeg")]
            is_running: false,
            started_at: None,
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

    /// See [`AudioQueue::seek`].
    pub(crate) fn seek(&self, target_secs: f64) -> u64 {
        self.queue
            .lock()
            .map(|mut q| q.seek(target_secs))
            .unwrap_or(0)
    }

    /// Presentation time up to which audio has been decoded.
    pub(crate) fn decoded_end_secs(&self) -> Option<f64> {
        self.queue.lock().ok()?.decoded_end_secs()
    }

    /// Consume audio up to `position_secs` when no device does, so decoding
    /// keeps up with playback.
    pub(crate) fn discard_unheard(&self, position_secs: f64) {
        if !self.output_is_live()
            && let Ok(mut q) = self.queue.lock()
        {
            q.discard_until(position_secs);
        }
    }

    /// Whether a device has queued audio to play but has not started on it, so
    /// the clock should wait for it.
    pub(crate) fn output_is_starting(&self) -> bool {
        self.output_is_live()
            && self
                .queue
                .lock()
                .is_ok_and(|q| q.playing && q.clock_secs.is_none() && !q.chunks.is_empty())
    }

    fn output_is_live(&self) -> bool {
        #[cfg(feature = "media-ffmpeg")]
        if self.stream.is_some() {
            let last_render = self.queue.lock().ok().and_then(|q| q.last_render);
            return [last_render, self.started_at]
                .into_iter()
                .flatten()
                .any(|at| at.elapsed() < OUTPUT_TIMEOUT);
        }
        false
    }

    pub(crate) fn set_playing(&mut self, playing: bool) {
        if playing {
            self.ensure_stream();
            self.started_at = Some(Instant::now());
        }
        if let Ok(mut q) = self.queue.lock() {
            q.playing = playing;
            if !playing {
                q.clock_secs = None;
                q.clock_updated_at = None;
            }
        }
        #[cfg(feature = "media-ffmpeg")]
        if let Some(stream) = self.stream.as_ref() {
            use cpal::traits::StreamTrait;
            if playing {
                let _ = stream.play();
            } else if self.is_running {
                stop_soon(Arc::clone(stream), Arc::clone(&self.queue));
            }
            self.is_running = playing;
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
            if self.stream.is_some() || self.stream_attempted {
                return;
            }
            self.stream_attempted = true;
            // Never open hardware audio in tests, screenshots, replays, or headless runs.
            if cfg!(test) || crate::fetch::cookies::is_automated_run() {
                return;
            }
            match open_cpal_stream(Arc::clone(&self.queue)) {
                Ok(stream) => {
                    self.stream = Some(Arc::new(stream));
                    self.is_running = true;
                }
                Err(err) => {
                    log::warn!(target: "aurora::media", "[MEDIA] audio output unavailable: {err}");
                }
            }
        }
    }
}

/// Stops the device, unless playback has gone on by then.
#[cfg(feature = "media-ffmpeg")]
fn stop_soon(stream: Arc<cpal::Stream>, queue: Arc<Mutex<AudioQueue>>) {
    use cpal::traits::StreamTrait;

    let stop = move || {
        std::thread::sleep(STOP_DELAY);
        // Playing again sets this first and starts the device after that.
        if let Ok(queue) = queue.lock()
            && !queue.playing
        {
            let _ = stream.pause();
        }
    };
    let thread = std::thread::Builder::new().name("aurora-aud-stop".into());
    if let Err(err) = thread.spawn(stop) {
        log::warn!(target: "aurora::media", "[MEDIA] audio output keeps running: {err}");
    }
}

/// The device's preferred format at the rate the decoder's output has, so that
/// samples only have to be copied. By default `cpal` takes 44,100 Hz wherever
/// it can, also from sound servers that run at 48,000 Hz themselves.
#[cfg(feature = "media-ffmpeg")]
fn output_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig, String> {
    use crate::media::decoder_producers::AUDIO_OUT_RATE;
    use cpal::traits::DeviceTrait;

    let default = device
        .default_output_config()
        .map_err(|e| format!("default_output_config failed: {e}"))?;
    let same_rate = device
        .supported_output_configs()
        .into_iter()
        .flatten()
        .filter(|range| {
            range.channels() == default.channels()
                && range.sample_format() == default.sample_format()
        })
        .find_map(|range| range.try_with_sample_rate(AUDIO_OUT_RATE));
    Ok(same_rate.unwrap_or(default))
}

#[cfg(feature = "media-ffmpeg")]
fn open_cpal_stream(queue: Arc<Mutex<AudioQueue>>) -> Result<cpal::Stream, String> {
    use cpal::traits::{HostTrait, StreamTrait};

    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "no default audio output device".to_string())?;
    let supported = output_config(&device)?;
    let sample_format = supported.sample_format();
    let build = match sample_format {
        cpal::SampleFormat::F32 => build_typed_stream::<f32>,
        cpal::SampleFormat::I16 => build_typed_stream::<i16>,
        cpal::SampleFormat::U16 => build_typed_stream::<u16>,
        cpal::SampleFormat::I32 => build_typed_stream::<i32>,
        cpal::SampleFormat::F64 => build_typed_stream::<f64>,
        other => return Err(format!("unsupported sample format: {other:?}")),
    };
    let default: cpal::StreamConfig = supported.into();
    let config = cpal::StreamConfig {
        buffer_size: cpal::BufferSize::Fixed(BUFFER_FRAMES),
        ..default.clone()
    };
    let stream =
        build(&device, &config, Arc::clone(&queue)).or_else(|_| build(&device, &default, queue))?;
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

    let mut speaker = Speaker::new(queue, config.sample_rate, config.channels as usize);
    let mut scratch = Vec::<f32>::new();

    device
        .build_output_stream(
            config,
            move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
                if scratch.len() != data.len() {
                    scratch.resize(data.len(), 0.0);
                }
                let at = info.timestamp();
                let delay = at.playback.duration_since(&at.callback).unwrap_or_default();
                speaker.fill(&mut scratch, Instant::now(), delay.min(MAX_DELAY));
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
