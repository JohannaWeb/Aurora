use super::queue::AudioQueue;
use crate::media::mse::DecodedAudioChunk;
use std::sync::{Arc, Mutex};
use std::time::Instant;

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
