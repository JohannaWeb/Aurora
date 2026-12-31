//! Real-time audio output sink (`cpal`) and master A/V sync clock for MSE playback.
//!
//! Decoded audio arrives as interleaved stereo `f32` PCM chunks at 48 kHz (see
//! [`DecodedAudioChunk`]). In interactive runs with `media-ffmpeg` enabled,
//! [`AudioSink`] opens the host's default audio output device lazily on first
//! audio data. Its [`speaker::Speaker`] converts to the device's rate and channel
//! count inside the real-time callback, without waiting for other threads, and
//! publishes what is being heard as the master clock for video synchronization.
//!
//! Automated runs (`AURORA_SCREENSHOT`, `AURORA_HEADLESS`, `AURORA_REPLAY`,
//! `AURORA_RECORD`, and unit tests) never open a hardware audio device.

mod output;
mod queue;
#[cfg(any(test, feature = "media-ffmpeg"))]
mod speaker;
#[cfg(test)]
mod tests;

#[allow(unused_imports)]
use super::mse::DecodedAudioChunk;

pub(crate) use output::AudioSink;
pub(crate) use queue::AudioQueue;
#[cfg(test)]
pub(crate) use speaker::Speaker;
