use super::VIDEO_FRAME_QUEUE_CAPACITY;
#[cfg(feature = "media-ffmpeg")]
use super::video_decoder::DirectVideoDecoder;
#[cfg(feature = "media-ffmpeg")]
use crate::media::coded_frame::us_to_secs;
use crate::media::mse::DecodedVideoFrame;
#[cfg(feature = "media-ffmpeg")]
use crate::media::track_buffer::DemuxError;
use crate::media::track_buffer::TrackBufferDemuxer;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct VideoProducerState {
    queue: VecDeque<DecodedVideoFrame>,
    pending_seek_us: Option<i64>,
    exit: bool,
    total_decoded: u64,
    /// No decoder could be opened for the stream's current configuration.
    failed: bool,
}

pub(crate) struct VideoProducer {
    demuxer: TrackBufferDemuxer,
    state: Arc<(Mutex<VideoProducerState>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

impl VideoProducer {
    /// Start decoding `demuxer` for presentation from `start_us`.
    pub(crate) fn spawn(demuxer: TrackBufferDemuxer, start_us: i64) -> std::io::Result<Self> {
        let state = Arc::new((
            Mutex::new(VideoProducerState {
                queue: VecDeque::with_capacity(VIDEO_FRAME_QUEUE_CAPACITY),
                pending_seek_us: Some(start_us),
                exit: false,
                total_decoded: 0,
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
                    .name("aurora-vid-dec".into())
                    .spawn(move || video_producer_loop(worker_demux, worker_state))?,
            )
        };
        #[cfg(not(feature = "media-ffmpeg"))]
        let worker = None;

        Ok(Self {
            demuxer,
            state,
            worker,
        })
    }

    pub(crate) fn pull(&self) -> Option<DecodedVideoFrame> {
        let mut st = lock_unpoisoned(&self.state.0);
        let frame = st.queue.pop_front();
        if frame.is_some() {
            self.state.1.notify_all();
        }
        frame
    }

    pub(crate) fn seek(&self, target_us: i64) {
        {
            let mut st = lock_unpoisoned(&self.state.0);
            st.pending_seek_us = Some(target_us);
            st.queue.clear();
        }
        // The worker seeks too, once it has stopped reading from the old
        // position. Until then this shows that it has something to do.
        self.demuxer.seek(target_us);
        self.demuxer.abort_blocking_reads();
        self.state.1.notify_all();
    }

    pub(crate) fn total_decoded(&self) -> u64 {
        lock_unpoisoned(&self.state.0).total_decoded
    }

    /// Whether this track cannot be decoded, so playback must not wait for it.
    pub(crate) fn has_failed(&self) -> bool {
        lock_unpoisoned(&self.state.0).failed
    }

    /// Whether every frame there is to decode has been decoded and pulled.
    pub(crate) fn is_exhausted(&self) -> bool {
        // In this order: a starved reader has already queued all its output.
        self.demuxer.reader_is_starved() && lock_unpoisoned(&self.state.0).queue.is_empty()
    }

    pub(crate) fn notify_playback_position(&self, current_time_us: i64) {
        #[cfg(feature = "media-ffmpeg")]
        self.demuxer.bridge_gap_if_reached(current_time_us);
        #[cfg(not(feature = "media-ffmpeg"))]
        let _ = current_time_us;
    }
}

impl Drop for VideoProducer {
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

/// Discards what is decoded only to reach a seek target.
#[cfg(feature = "media-ffmpeg")]
struct SkipToTarget {
    before_secs: f64,
    /// Presented after all if the track ends before the target.
    last_skipped: Option<DecodedVideoFrame>,
}

#[cfg(feature = "media-ffmpeg")]
fn video_producer_loop(
    demuxer: TrackBufferDemuxer,
    state: Arc<(Mutex<VideoProducerState>, Condvar)>,
) {
    let mut decoder: Option<DirectVideoDecoder> = None;
    let mut skip: Option<SkipToTarget> = None;
    let mut decoded_batch = Vec::new();
    let mut drained = false;

    loop {
        // Before looking for a seek or an exit: both are recorded first and
        // abort reads second, so neither can be missed.
        demuxer.reset_abort();
        let seek_target = {
            let mut st = lock_unpoisoned(&state.0);
            loop {
                if st.exit {
                    return;
                }
                if let Some(t) = st.pending_seek_us.take() {
                    break Some(t);
                }
                if st.queue.len() < VIDEO_FRAME_QUEUE_CAPACITY {
                    break None;
                }
                st = state.1.wait(st).unwrap_or_else(PoisonError::into_inner);
            }
        };

        if let Some(target_us) = seek_target {
            demuxer.seek(target_us);
            if let Some(dec) = decoder.as_mut() {
                dec.flush();
            }
            drained = false;
            skip = Some(SkipToTarget {
                before_secs: us_to_secs(target_us) + 0.001,
                last_skipped: None,
            });
        }

        let coded = match demuxer.get_next_sample() {
            Ok(f) => f,
            Err(DemuxError::Aborted) => continue,
            Err(DemuxError::EndOfStream) => {
                if !drained {
                    drained = true;
                    decoded_batch.clear();
                    if let Some(dec) = decoder.as_mut() {
                        dec.send_eof_and_drain(&mut decoded_batch);
                        dec.flush();
                    }
                    enqueue_video_batch(&state, &mut decoded_batch, &mut skip);
                    if let Some(last) = skip.take().and_then(|s| s.last_skipped) {
                        enqueue_video_batch(&state, &mut vec![last], &mut None);
                    }
                    demuxer.set_reader_idle();
                }
                let st = lock_unpoisoned(&state.0);
                if !st.exit && st.pending_seek_us.is_none() {
                    let _ = state
                        .1
                        .wait_timeout(st, std::time::Duration::from_millis(50));
                }
                continue;
            }
        };
        drained = false;

        let need_reopen = match &decoder {
            Some(d) => {
                !Arc::ptr_eq(&d.config, &coded.codec_config) && *d.config != *coded.codec_config
            }
            None => true,
        };
        if need_reopen {
            if let Some(mut old) = decoder.take() {
                decoded_batch.clear();
                old.send_eof_and_drain(&mut decoded_batch);
                enqueue_video_batch(&state, &mut decoded_batch, &mut skip);
            }
            let opened = DirectVideoDecoder::open(Arc::clone(&coded.codec_config));
            lock_unpoisoned(&state.0).failed = opened.is_err();
            match opened {
                Ok(d) => decoder = Some(d),
                Err(err) => {
                    log::warn!(target: "aurora::media", "[MEDIA] video decoder open failed: {err}");
                    continue;
                }
            }
        }

        decoded_batch.clear();
        if let Some(dec) = decoder.as_mut()
            && let Err(err) = dec.decode_packet(&coded, &mut decoded_batch)
        {
            log::debug!(target: "aurora::media", "[MEDIA] video packet skipped: {err}");
        }
        enqueue_video_batch(&state, &mut decoded_batch, &mut skip);
    }
}

#[cfg(feature = "media-ffmpeg")]
fn enqueue_video_batch(
    state: &Arc<(Mutex<VideoProducerState>, Condvar)>,
    batch: &mut Vec<DecodedVideoFrame>,
    skip: &mut Option<SkipToTarget>,
) {
    if batch.is_empty() {
        return;
    }
    let mut st = lock_unpoisoned(&state.0);
    // Frames decoded before a seek must not be shown after it.
    if st.pending_seek_us.is_some() {
        batch.clear();
        return;
    }
    for frame in batch.drain(..) {
        if let Some(target) = skip.as_mut() {
            if frame.pts_secs + frame.duration_secs <= target.before_secs {
                target.last_skipped = Some(frame);
                continue;
            }
            *skip = None;
        }
        st.total_decoded += 1;
        st.queue.push_back(frame);
    }
}
