#[cfg(feature = "media-ffmpeg")]
use super::AUDIO_PREBUFFER_SECS;
#[cfg(feature = "media-ffmpeg")]
use super::audio_decoder::DirectAudioDecoder;
use crate::media::audio::AudioQueue;
#[cfg(feature = "media-ffmpeg")]
use crate::media::track_buffer::DemuxError;
use crate::media::track_buffer::TrackBufferDemuxer;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct AudioProducerState {
    pending_seek: Option<AudioSeek>,
    exit: bool,
    /// No decoder could be opened for the stream's current configuration.
    failed: bool,
}

/// A position to decode from, and the [`AudioQueue`] epoch that wants it.
#[derive(Clone, Copy)]
pub(crate) struct AudioSeek {
    pub(crate) target_us: i64,
    pub(crate) epoch: u64,
}

pub(crate) struct AudioProducer {
    demuxer: TrackBufferDemuxer,
    state: Arc<(Mutex<AudioProducerState>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

impl AudioProducer {
    /// Start decoding `demuxer` into `audio_queue` from `start`.
    pub(crate) fn spawn(
        demuxer: TrackBufferDemuxer,
        audio_queue: Arc<Mutex<AudioQueue>>,
        start: AudioSeek,
    ) -> std::io::Result<Self> {
        let state = Arc::new((
            Mutex::new(AudioProducerState {
                pending_seek: Some(start),
                exit: false,
                failed: cfg!(not(feature = "media-ffmpeg")),
            }),
            Condvar::new(),
        ));

        #[cfg(feature = "media-ffmpeg")]
        let worker = {
            let worker_state = Arc::clone(&state);
            let worker_demux = demuxer.clone();
            Some(
                std::thread::Builder::new()
                    .name("aurora-aud-dec".into())
                    .spawn(move || audio_producer_loop(worker_demux, audio_queue, worker_state))?,
            )
        };
        #[cfg(not(feature = "media-ffmpeg"))]
        let worker = {
            let _ = audio_queue;
            None
        };

        Ok(Self {
            demuxer,
            state,
            worker,
        })
    }

    pub(crate) fn seek(&self, seek: AudioSeek) {
        {
            let mut st = lock_unpoisoned(&self.state.0);
            st.pending_seek = Some(seek);
        }
        // The worker seeks too, once it has stopped reading from the old
        // position. Until then this shows that it has something to do.
        self.demuxer.seek(seek.target_us);
        self.demuxer.abort_blocking_reads();
        self.state.1.notify_all();
    }

    /// Whether this track cannot be decoded, so playback must not wait for it.
    pub(crate) fn has_failed(&self) -> bool {
        lock_unpoisoned(&self.state.0).failed
    }

    /// Whether every sample there is to decode is in the audio queue.
    pub(crate) fn is_exhausted(&self) -> bool {
        self.demuxer.reader_is_starved()
    }

    pub(crate) fn notify_playback_position(&self, current_time_us: i64) {
        #[cfg(feature = "media-ffmpeg")]
        self.demuxer.bridge_gap_if_reached(current_time_us);
        #[cfg(not(feature = "media-ffmpeg"))]
        let _ = current_time_us;
    }
}

impl Drop for AudioProducer {
    fn drop(&mut self) {
        {
            let mut st = lock_unpoisoned(&self.state.0);
            st.exit = true;
        }
        self.demuxer.abort_blocking_reads();
        self.state.1.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(feature = "media-ffmpeg")]
fn audio_producer_loop(
    demuxer: TrackBufferDemuxer,
    audio_queue: Arc<Mutex<AudioQueue>>,
    state: Arc<(Mutex<AudioProducerState>, Condvar)>,
) {
    let mut decoder: Option<DirectAudioDecoder> = None;
    let mut chunks = Vec::new();
    let mut epoch = 0;

    loop {
        // Before looking for a seek or an exit: both are recorded first and
        // abort reads second, so neither can be missed.
        demuxer.reset_abort();
        let seek = {
            let mut st = lock_unpoisoned(&state.0);
            if st.exit {
                return;
            }
            st.pending_seek.take()
        };

        if let Some(seek) = seek {
            epoch = seek.epoch;
            demuxer.seek(seek.target_us);
            if let Some(dec) = decoder.as_mut() {
                dec.flush();
            }
        }

        let buffered = audio_queue.lock().map(|q| q.queued_secs()).unwrap_or(0.0);
        if buffered >= AUDIO_PREBUFFER_SECS {
            let st = lock_unpoisoned(&state.0);
            if !st.exit && st.pending_seek.is_none() {
                let _ = state
                    .1
                    .wait_timeout(st, std::time::Duration::from_millis(25));
            }
            continue;
        }

        let coded = match demuxer.get_next_sample() {
            Ok(f) => f,
            Err(DemuxError::Aborted) => continue,
            Err(DemuxError::EndOfStream) => {
                demuxer.set_reader_idle();
                let st = lock_unpoisoned(&state.0);
                if !st.exit && st.pending_seek.is_none() {
                    let _ = state
                        .1
                        .wait_timeout(st, std::time::Duration::from_millis(50));
                }
                continue;
            }
        };

        let need_reopen = match &decoder {
            Some(d) => {
                !Arc::ptr_eq(&d.config, &coded.codec_config) && *d.config != *coded.codec_config
            }
            None => true,
        };
        if need_reopen {
            let opened = DirectAudioDecoder::open(Arc::clone(&coded.codec_config));
            lock_unpoisoned(&state.0).failed = opened.is_err();
            match opened {
                Ok(d) => decoder = Some(d),
                Err(err) => {
                    log::warn!(target: "aurora::media", "[MEDIA] audio decoder open failed: {err}");
                    continue;
                }
            }
        }

        chunks.clear();
        if let Some(dec) = decoder.as_mut()
            && let Err(err) = dec.decode_packet(&coded, &mut chunks)
        {
            log::debug!(target: "aurora::media", "[MEDIA] audio packet skipped: {err}");
        }
        if !chunks.is_empty()
            && let Ok(mut q) = audio_queue.lock()
        {
            q.push_decoded(epoch, std::mem::take(&mut chunks));
        }
    }
}
