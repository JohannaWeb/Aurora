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
            if storage.read_position < storage.frames.len() && !storage.next_frame_is_in_gap() {
                let idx = storage.read_position;
                let frame = storage.frames[idx].clone();
                storage.last_returned_pts_us = Some(frame.pts_us);
                storage.last_returned_dts_end_us =
                    Some(frame.dts_us.saturating_add(frame.duration_us.max(0)));
                storage.read_position = idx + 1;
                return Ok(frame);
            }
            if storage.read_position >= storage.frames.len() && storage.reached_eos {
                return Err(DemuxError::EndOfStream);
            }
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

    /// Seek `read_position` to the most recent keyframe `<= target_us`
    /// (or the earliest keyframe if all frames are slightly after `target_us`).
    /// Returns `true` if a suitable keyframe was found.
    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    pub(crate) fn seek_to_most_recent_keyframe(&self, target_us: i64) -> bool {
        let mut storage = self.inner.0.lock().unwrap();
        if storage.frames.is_empty() {
            storage.read_position = 0;
            storage.last_returned_pts_us = None;
            storage.last_returned_dts_end_us = None;
            return false;
        }
        let mut best_idx: Option<usize> = None;
        for (i, f) in storage.frames.iter().enumerate() {
            if f.pts_us <= target_us + 5_000 && f.is_keyframe {
                best_idx = Some(i);
            }
            if f.pts_us > target_us + 5_000 && best_idx.is_some() {
                break;
            }
        }
        let chosen = best_idx.or_else(|| storage.frames.iter().position(|f| f.is_keyframe));
        if let Some(idx) = chosen {
            storage.read_position = idx;
            storage.last_returned_pts_us = None;
            storage.last_returned_dts_end_us = None;
            self.inner.1.notify_all();
            true
        } else {
            false
        }
    }
}
