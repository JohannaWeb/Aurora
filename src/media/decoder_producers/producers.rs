#[cfg(feature = "media-ffmpeg")]
use super::AUDIO_PREBUFFER_SECS;
use super::VIDEO_FRAME_QUEUE_CAPACITY;
#[cfg(feature = "media-ffmpeg")]
use super::audio_decoder::DirectAudioDecoder;
#[cfg(feature = "media-ffmpeg")]
use super::video_decoder::DirectVideoDecoder;
use crate::media::audio::AudioQueue;
#[cfg(feature = "media-ffmpeg")]
use crate::media::coded_frame::us_to_secs;
use crate::media::mse::DecodedVideoFrame;
#[cfg(feature = "media-ffmpeg")]
use crate::media::track_buffer::DemuxError;
use crate::media::track_buffer::TrackBufferDemuxer;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};

struct VideoProducerState {
    queue: VecDeque<DecodedVideoFrame>,
    pending_seek_us: Option<i64>,
    exit: bool,
    total_decoded: u64,
    in_flight_first_frame: bool,
}

pub(crate) struct VideoProducer {
    demuxer: TrackBufferDemuxer,
    state: Arc<(Mutex<VideoProducerState>, Condvar)>,
}

impl VideoProducer {
    pub(crate) fn spawn(demuxer: TrackBufferDemuxer) -> Self {
        let state = Arc::new((
            Mutex::new(VideoProducerState {
                queue: VecDeque::with_capacity(VIDEO_FRAME_QUEUE_CAPACITY),
                pending_seek_us: None,
                exit: false,
                total_decoded: 0,
                in_flight_first_frame: cfg!(feature = "media-ffmpeg"),
            }),
            Condvar::new(),
        ));

        #[cfg(feature = "media-ffmpeg")]
        {
            let worker_state = Arc::clone(&state);
            let worker_demux = demuxer.clone();
            let _ = std::thread::Builder::new()
                .name("aurora-vid-dec".into())
                .spawn(move || video_producer_loop(worker_demux, worker_state));
        }

        Self { demuxer, state }
    }

    pub(crate) fn pull(&self) -> Option<DecodedVideoFrame> {
        let mut st = self.state.0.lock().unwrap();
        let frame = st.queue.pop_front();
        if frame.is_some() {
            self.state.1.notify_all();
        }
        frame
    }

    pub(crate) fn seek(&self, target_us: i64) {
        {
            let mut st = self.state.0.lock().unwrap();
            st.pending_seek_us = Some(target_us);
            st.queue.clear();
        }
        self.demuxer.abort_blocking_reads();
        self.state.1.notify_all();
    }

    pub(crate) fn total_decoded(&self) -> u64 {
        self.state.0.lock().unwrap().total_decoded
    }

    pub(crate) fn awaiting_first_frame(&self) -> bool {
        let st = self.state.0.lock().unwrap();
        st.in_flight_first_frame && st.total_decoded == 0 && self.demuxer.frame_count() > 0
    }

    pub(crate) fn has_queued_frames(&self) -> bool {
        !self.state.0.lock().unwrap().queue.is_empty()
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
            let mut st = self.state.0.lock().unwrap();
            st.exit = true;
        }
        self.demuxer.abort_blocking_reads();
        self.state.1.notify_all();
    }
}

#[cfg(feature = "media-ffmpeg")]
fn video_producer_loop(
    demuxer: TrackBufferDemuxer,
    state: Arc<(Mutex<VideoProducerState>, Condvar)>,
) {
    let mut decoder: Option<DirectVideoDecoder> = None;
    let mut skip_before_secs: Option<f64> = None;
    let mut decoded_batch = Vec::new();

    loop {
        let seek_target = {
            let mut st = state.0.lock().unwrap();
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
                st = state.1.wait(st).unwrap();
            }
        };

        if let Some(target_us) = seek_target {
            demuxer.reset_abort();
            let _ = demuxer.seek_to_most_recent_keyframe(target_us);
            if let Some(dec) = decoder.as_mut() {
                dec.flush();
            }
            skip_before_secs = Some((us_to_secs(target_us) - 0.02).max(0.0));
        }

        let coded = match demuxer.get_next_sample() {
            Ok(f) => f,
            Err(DemuxError::Aborted) => {
                demuxer.reset_abort();
                continue;
            }
            Err(DemuxError::EndOfStream) => {
                if let Some(dec) = decoder.as_mut() {
                    decoded_batch.clear();
                    dec.send_eof_and_drain(&mut decoded_batch);
                    dec.flush();
                    enqueue_video_batch(&state, &mut decoded_batch, &mut skip_before_secs);
                }
                let mut st = state.0.lock().unwrap();
                st.in_flight_first_frame = false;
                if !st.exit && st.pending_seek_us.is_none() {
                    let _ = state
                        .1
                        .wait_timeout(st, std::time::Duration::from_millis(50));
                }
                continue;
            }
        };

        let need_reopen = match &decoder {
            Some(d) => !Arc::ptr_eq(&d.config, &coded.codec_config) && *d.config != *coded.codec_config,
            None => true,
        };
        if need_reopen {
            if let Some(mut old) = decoder.take() {
                decoded_batch.clear();
                old.send_eof_and_drain(&mut decoded_batch);
                enqueue_video_batch(&state, &mut decoded_batch, &mut skip_before_secs);
            }
            match DirectVideoDecoder::open(Arc::clone(&coded.codec_config)) {
                Ok(d) => decoder = Some(d),
                Err(err) => {
                    log::warn!(target: "aurora::media", "[MEDIA] video decoder open failed: {err}");
                    let mut st = state.0.lock().unwrap();
                    st.in_flight_first_frame = false;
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
        enqueue_video_batch(&state, &mut decoded_batch, &mut skip_before_secs);
    }
}

#[cfg(feature = "media-ffmpeg")]
fn enqueue_video_batch(
    state: &Arc<(Mutex<VideoProducerState>, Condvar)>,
    batch: &mut Vec<DecodedVideoFrame>,
    skip_before_secs: &mut Option<f64>,
) {
    if batch.is_empty() {
        return;
    }
    let mut st = state.0.lock().unwrap();
    for frame in batch.drain(..) {
        if let Some(cutoff) = *skip_before_secs {
            if frame.pts_secs + frame.duration_secs <= cutoff {
                continue;
            }
            *skip_before_secs = None;
        }
        st.total_decoded += 1;
        st.in_flight_first_frame = false;
        st.queue.push_back(frame);
    }
}

struct AudioProducerState {
    pending_seek_us: Option<i64>,
    exit: bool,
}

pub(crate) struct AudioProducer {
    demuxer: TrackBufferDemuxer,
    state: Arc<(Mutex<AudioProducerState>, Condvar)>,
}

impl AudioProducer {
    pub(crate) fn spawn(demuxer: TrackBufferDemuxer, audio_queue: Arc<Mutex<AudioQueue>>) -> Self {
        let state = Arc::new((
            Mutex::new(AudioProducerState {
                pending_seek_us: None,
                exit: false,
            }),
            Condvar::new(),
        ));

        #[cfg(feature = "media-ffmpeg")]
        {
            let worker_state = Arc::clone(&state);
            let worker_demux = demuxer.clone();
            let _ = std::thread::Builder::new()
                .name("aurora-aud-dec".into())
                .spawn(move || audio_producer_loop(worker_demux, audio_queue, worker_state));
        }
        #[cfg(not(feature = "media-ffmpeg"))]
        let _ = audio_queue;

        Self { demuxer, state }
    }

    pub(crate) fn seek(&self, target_us: i64) {
        {
            let mut st = self.state.0.lock().unwrap();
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
            let mut st = self.state.0.lock().unwrap();
            st.exit = true;
        }
        self.demuxer.abort_blocking_reads();
        self.state.1.notify_all();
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
            let mut st = state.0.lock().unwrap();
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
            let st = state.0.lock().unwrap();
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
                demuxer.reset_abort();
                continue;
            }
            Err(DemuxError::EndOfStream) => {
                let st = state.0.lock().unwrap();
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
            Some(d) => !Arc::ptr_eq(&d.config, &coded.codec_config) && *d.config != *coded.codec_config,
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
