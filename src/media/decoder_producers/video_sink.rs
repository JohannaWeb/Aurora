use super::VideoProducer;
use crate::media::mse::DecodedVideoFrame;

#[derive(Default)]
pub(crate) struct DisplayingVideoSink {
    current_frame: Option<DecodedVideoFrame>,
    next_frame: Option<DecodedVideoFrame>,
    dropped_frames: u64,
}

impl DisplayingVideoSink {
    /// Pull decoded frames from `producer` up to `current_time_secs`, dropping
    /// any late frames behind the master clock, and return `Some(frame)` when
    /// the displayed frame changed.
    pub(crate) fn update(
        &mut self,
        producer: &VideoProducer,
        current_time_secs: f64,
    ) -> Option<DecodedVideoFrame> {
        let mut changed = false;

        loop {
            if self.next_frame.is_none() {
                self.next_frame = producer.pull();
            }
            let Some(next) = self.next_frame.as_ref() else {
                break;
            };
            // Always present the very first decoded frame immediately (even at t=0 or paused).
            if self.current_frame.is_none() {
                self.current_frame = self.next_frame.take();
                changed = true;
                continue;
            }
            if next.pts_secs > current_time_secs + 0.004 {
                break;
            }
            // Frame is due! Check if it's already late and a newer frame is waiting.
            let frame_end = next.pts_secs + next.duration_secs * 1.5;
            if current_time_secs > frame_end
                && let Some(newer) = producer.pull()
            {
                self.dropped_frames += 1;
                self.next_frame = Some(newer);
                continue;
            }
            self.current_frame = self.next_frame.take();
            changed = true;
        }

        if changed {
            self.current_frame.clone()
        } else {
            None
        }
    }

    /// The time of the frame that comes after the displayed one, if it is
    /// decoded already.
    pub(crate) fn next_frame_secs(&self) -> Option<f64> {
        self.next_frame.as_ref().map(|frame| frame.pts_secs)
    }

    /// How far `current_time_secs` is past the end of the displayed frame.
    pub(crate) fn lag_secs(&self, current_time_secs: f64) -> f64 {
        self.current_frame.as_ref().map_or(0.0, |frame| {
            (current_time_secs - frame.pts_secs - frame.duration_secs).max(0.0)
        })
    }

    pub(crate) fn clear_for_seek(&mut self) {
        self.current_frame = None;
        self.next_frame = None;
    }

    pub(crate) fn current_frame(&self) -> Option<DecodedVideoFrame> {
        self.current_frame.clone()
    }

    pub(crate) fn dropped_frames(&self) -> u64 {
        self.dropped_frames
    }
}
