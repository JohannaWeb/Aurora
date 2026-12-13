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

mod output;
mod queue;
#[cfg(test)]
mod tests;

#[allow(unused_imports)]
use super::mse::DecodedAudioChunk;

pub(crate) use output::AudioSink;
pub(crate) use queue::AudioQueue;
