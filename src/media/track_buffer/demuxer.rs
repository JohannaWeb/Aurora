use super::{DemuxError, TrackBufferDemuxer};
use crate::media::coded_frame::CodedFrame;

impl TrackBufferDemuxer {
    pub(crate) fn set_reached_end_of_stream(&self) {
        let mut storage = self.inner.0.lock().unwrap();
        storage.reached_eos = true;
        self.inner.1.notify_all();
    }

    pub(crate) fn clear_reached_end_of_stream(&self) {
        let mut storage = self.inner.0.lock().unwrap();
        storage.reached_eos = false;
    }

    pub(crate) fn abort_blocking_reads(&self) {
        let mut storage = self.inner.0.lock().unwrap();
        storage.aborted = true;
        self.inner.1.notify_all();
    }

    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    pub(crate) fn reset_abort(&self) {
        let mut storage = self.inner.0.lock().unwrap();
        storage.aborted = false;
    }

    /// Blocking read called on the decoder producer thread to pull the next
    /// coded frame in decode order. Blocks until data arrives, EOS, or abort.
    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    pub(crate) fn get_next_sample(&self) -> Result<CodedFrame, DemuxError> {
        let mut storage = self.inner.0.lock().unwrap();
        loop {
            if storage.aborted {
                return Err(DemuxError::Aborted);
            }
            storage.resolve_pending_seek();
            if storage.has_readable_frame() {
                let idx = storage.read_position;
                let frame = storage.frames[idx].clone();
                storage.last_returned_pts_us = Some(frame.pts_us);
                storage.last_returned_dts_end_us =
                    Some(frame.dts_us.saturating_add(frame.duration_us.max(0)));
                storage.read_position = idx + 1;
                storage.reader_idle = false;
                return Ok(frame);
            }
            // The reader still has to drain its decoder before it is idle.
            if storage.reached_eos {
                return Err(DemuxError::EndOfStream);
            }
            storage.reader_idle = true;
            storage = self.inner.1.wait(storage).unwrap();
        }
    }

    /// If the demuxer is paused at an unbuffered gap and playback has reached
    /// the start of the next buffered frame, bridge across the gap to the next
    /// keyframe so playback never freezes permanently on a DASH/SABR hole.
    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    pub(crate) fn bridge_gap_if_reached(&self, current_time_us: i64) {
        let mut storage = self.inner.0.lock().unwrap();
        if storage.read_position < storage.frames.len()
            && storage.next_frame_is_in_gap()
            && current_time_us.saturating_add(50_000)
                >= storage.frames[storage.read_position].pts_us
        {
            let start = storage.read_position;
            if let Some(rel) = storage.frames[start..].iter().position(|f| f.is_keyframe) {
                storage.read_position = start + rel;
            }
            storage.last_returned_dts_end_us = None;
            self.inner.1.notify_all();
        }
    }

    /// Read from the keyframe that presents `target_us` next, as soon as that
    /// position is buffered.
    pub(crate) fn seek(&self, target_us: i64) {
        self.inner.0.lock().unwrap().pending_seek_us = Some(target_us);
        self.inner.1.notify_all();
    }

    /// The reader has passed on everything it read before the end of stream.
    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    pub(crate) fn set_reader_idle(&self) {
        self.inner.0.lock().unwrap().reader_idle = true;
    }

    /// Whether the reader has used up all it may read, so that only another
    /// append, an end of stream or a seek gives it more to do.
    pub(crate) fn reader_is_starved(&self) -> bool {
        let storage = self.inner.0.lock().unwrap();
        storage.reader_idle && !storage.has_readable_frame()
    }

    /// See [`TrackBufferStorage::playable_end_us`](super::storage::TrackBufferStorage).
    pub(crate) fn playable_end_us(&self, pos_us: i64) -> Option<i64> {
        self.inner.0.lock().unwrap().playable_end_us(pos_us)
    }
}
