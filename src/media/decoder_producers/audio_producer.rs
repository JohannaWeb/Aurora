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
    pending_seek_us: Option<i64>,
    exit: bool,
}

pub(crate) struct AudioProducer {
    demuxer: TrackBufferDemuxer,
    state: Arc<(Mutex<AudioProducerState>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

impl AudioProducer {
    pub(crate) fn spawn(
        demuxer: TrackBufferDemuxer,
        audio_queue: Arc<Mutex<AudioQueue>>,
    ) -> std::io::Result<Self> {
        let state = Arc::new((
            Mutex::new(AudioProducerState {
                pending_seek_us: None,
                exit: false,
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

    pub(crate) fn seek(&self, target_us: i64) {
        {
            let mut st = lock_unpoisoned(&self.state.0);
            st.pending_seek_us = Some(target_us);
        }
        self.demuxer.abort_blocking_reads();
        self.state.1.notify_all();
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

    loop {
        let seek_target = {
            let mut st = lock_unpoisoned(&state.0);
            if st.exit {
                return;
            }
            st.pending_seek_us.take()
        };

        if let Some(target_us) = seek_target {
            demuxer.reset_abort();
            let _ = demuxer.seek_to_most_recent_keyframe(target_us);
            if let Some(dec) = decoder.as_mut() {
                dec.flush();
            }
        }

        let buffered = audio_queue.lock().map(|q| q.queued_secs()).unwrap_or(0.0);
        if buffered >= AUDIO_PREBUFFER_SECS {
            let st = lock_unpoisoned(&state.0);
            if st.exit {
                return;
            }
            if st.pending_seek_us.is_none() {
                let _ = state
                    .1
                    .wait_timeout(st, std::time::Duration::from_millis(25));
            }
            continue;
        }

        let coded = match demuxer.get_next_sample() {
            Ok(f) => f,
            Err(DemuxError::Aborted) => {
                if lock_unpoisoned(&state.0).exit {
                    return;
                }
                demuxer.reset_abort();
                continue;
            }
            Err(DemuxError::EndOfStream) => {
                let st = lock_unpoisoned(&state.0);
                if st.exit {
                    return;
                }
                if st.pending_seek_us.is_none() {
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
            match DirectAudioDecoder::open(Arc::clone(&coded.codec_config)) {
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
            q.push_chunks(std::mem::take(&mut chunks));
        }
    }
}
