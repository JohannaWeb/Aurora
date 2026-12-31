//! The sound card's side of an [`AudioQueue`].

use super::queue::AudioQueue;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How much sound to have in hand beyond what the card asks for.
///
/// The card can't wait for the queue. A thread that holds its lock can be put
/// aside by the system at any moment, on a busy one for several milliseconds.
const RESERVE: Duration = Duration::from_millis(40);
/// How long sound takes to come and go. A waveform that is cut off clicks.
const FADE: Duration = Duration::from_millis(5);

struct Frame {
    left: f32,
    right: f32,
    pts_secs: f64,
}

/// Fills the card's buffers from a queue. Never waits and never frees memory.
pub(crate) struct Speaker {
    queue: Arc<Mutex<AudioQueue>>,
    device_rate: u32,
    channels: usize,
    /// Taken from the queue, and not played yet.
    ahead: VecDeque<Frame>,
    /// The queue's epoch that [`Self::ahead`] is from.
    epoch: u64,
    playing: bool,
    volume: f32,
    /// The volume in effect, on its way to [`Self::volume`].
    gain: f32,
    /// How far sound has faded in, from 0 to 1.
    level: f32,
}

/// The part of the media that went into one of the card's buffers.
struct Played {
    /// Where it starts in the buffer.
    index: usize,
    start_secs: f64,
    end_secs: f64,
}

fn step(from: f32, to: f32, by: f32) -> f32 {
    from + (to - from).clamp(-by, by)
}

impl Speaker {
    pub(crate) fn new(queue: Arc<Mutex<AudioQueue>>, device_rate: u32, channels: usize) -> Self {
        Self {
            queue,
            device_rate,
            channels: channels.max(1),
            // Enough for any buffer size there is, to not allocate later on.
            ahead: VecDeque::with_capacity(device_rate as usize / 4),
            epoch: 0,
            playing: false,
            volume: 1.0,
            gain: 1.0,
            level: 0.0,
        }
    }

    fn frames(&self, duration: Duration) -> usize {
        (duration.as_secs_f64() * f64::from(self.device_rate)) as usize
    }

    /// Fills `out`, which is heard `delay` from `now`, and tells the queue what
    /// is being heard.
    pub(crate) fn fill(&mut self, mut out: &mut [f32], now: Instant, delay: Duration) {
        let queue = Arc::clone(&self.queue);
        let Ok(mut queue) = queue.try_lock() else {
            self.play(out, self.playing);
            return;
        };
        queue.last_render = Some(now);
        self.playing = queue.playing;
        self.volume = if queue.muted { 0.0 } else { queue.volume };

        let mut faded = 0;
        if self.epoch != queue.epoch {
            if self.level > 0.0 {
                faded = self.frames(FADE).min(out.len() / self.channels);
                let (old, new) = out.split_at_mut(faded * self.channels);
                self.play(old, false);
                out = new;
            }
            self.ahead.clear();
            self.level = 0.0;
            self.epoch = queue.epoch;
        }
        if !self.playing {
            self.play(out, false);
            return;
        }
        let rate = queue.playback_rate.clamp(0.1, 16.0);
        let wanted = out.len() / self.channels + self.frames(RESERVE);
        while self.ahead.len() < wanted {
            let Some((left, right, pts_secs)) = queue.next_stereo_sample(self.device_rate, rate)
            else {
                break;
            };
            self.ahead.push_back(Frame {
                left,
                right,
                pts_secs,
            });
        }
        let played = self.play(out, true);
        queue.clock_updated_at = played.is_some().then_some(now);
        queue.clock_secs = played.as_ref().map(|played| {
            let before = (faded + played.index) as f64 / f64::from(self.device_rate);
            played.start_secs - (delay.as_secs_f64() + before) * rate
        });
        queue.clock_end = played.map_or(0.0, |played| played.end_secs);
    }

    /// Plays on, or fades out and stops.
    fn play(&mut self, out: &mut [f32], is_on: bool) -> Option<Played> {
        let fade = self.frames(FADE).max(1) as f32;
        let mut played: Option<Played> = None;
        for (index, out) in out.chunks_exact_mut(self.channels).enumerate() {
            out.fill(0.0);
            if !is_on && self.level == 0.0 {
                continue;
            }
            let Some(frame) = self.ahead.pop_front() else {
                self.level = 0.0;
                continue;
            };
            if self.level == 0.0 {
                self.gain = self.volume;
            }
            self.gain = step(self.gain, self.volume, 1.0 / fade);
            self.level = step(self.level, if is_on { 1.0 } else { 0.0 }, 1.0 / fade)
                // Fades out in time where the sound stops.
                .min(self.ahead.len() as f32 / fade);
            let [left, right] = [frame.left, frame.right].map(|it| it * self.gain * self.level);
            match out {
                [mono] => *mono = 0.5 * (left + right),
                [out_left, out_right, ..] => (*out_left, *out_right) = (left, right),
                [] => {}
            }
            match &mut played {
                Some(played) => played.end_secs = frame.pts_secs,
                None => {
                    played = Some(Played {
                        index,
                        start_secs: frame.pts_secs,
                        end_secs: frame.pts_secs,
                    });
                }
            }
        }
        played
    }
}
