use crate::media::mse::DecodedAudioChunk;
use std::collections::VecDeque;
use std::time::Instant;

/// Maximum buffered decoded PCM samples (~16 MiB, ~43s of 48 kHz stereo f32).
const MAX_QUEUED_SAMPLES: usize = 4 * 1024 * 1024;

/// Decoded audio on its way to the output device, and what the device is to do.
pub(crate) struct AudioQueue {
    pub(super) chunks: VecDeque<DecodedAudioChunk>,
    pub(super) queued_samples: usize,
    /// Fractional stereo-frame cursor within `chunks[0]`.
    pub(super) frame_cursor: f64,
    pub(super) playing: bool,
    pub(super) volume: f32,
    pub(super) muted: bool,
    pub(super) playback_rate: f64,
    /// Presentation timestamp (seconds) heard at [`Self::clock_updated_at`].
    pub(super) clock_secs: Option<f64>,
    /// Presentation timestamp of the last sample the output device has.
    pub(super) clock_end: f64,
    pub(super) clock_updated_at: Option<Instant>,
    /// When the output device last asked for samples.
    pub(super) last_render: Option<Instant>,
    /// Counts seeks and clears; decoders tag their output with it.
    pub(super) epoch: u64,
    /// Where the next decoded chunk starts to be heard after a seek.
    pub(super) start_at: Option<f64>,
    /// Where the last chunk ended that the output device has used up.
    pub(super) used_up_to: Option<f64>,
    /// Used up chunks. The output device must not free memory itself, as that
    /// can take a while.
    pub(super) used_up: Vec<DecodedAudioChunk>,
}

impl Default for AudioQueue {
    fn default() -> Self {
        Self {
            chunks: VecDeque::new(),
            queued_samples: 0,
            frame_cursor: 0.0,
            playing: false,
            volume: 1.0,
            muted: false,
            playback_rate: 1.0,
            clock_secs: None,
            clock_end: 0.0,
            clock_updated_at: None,
            last_render: None,
            epoch: 0,
            start_at: None,
            used_up_to: None,
            used_up: Vec::with_capacity(64),
        }
    }
}

impl AudioQueue {
    /// Queue decoder output, unless it was decoded for a position playback has
    /// since left.
    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    pub(crate) fn push_decoded(&mut self, epoch: u64, incoming: Vec<DecodedAudioChunk>) {
        if epoch != self.epoch {
            return;
        }
        self.push_chunks(incoming);
        if let Some(start) = self.start_at {
            self.discard_until(start);
            if !self.chunks.is_empty() {
                self.start_at = None;
            }
        }
    }

    pub(crate) fn push_chunks(&mut self, incoming: Vec<DecodedAudioChunk>) {
        self.used_up.clear();
        if incoming.is_empty() {
            return;
        }
        // O(1) fast path for monotonic streaming appends (AudioProducer feeding 20ms chunks).
        let is_monotonic = incoming
            .windows(2)
            .all(|w| w[1].pts_secs > w[0].pts_secs + 1e-4)
            && self.chunks.back().is_none_or(|back| {
                incoming[0].pts_secs > back.pts_secs + 1e-4
                    && chunk_end_secs(&incoming[0]) > chunk_end_secs(back) - 0.005
            });
        if is_monotonic {
            for chunk in incoming {
                if chunk.samples.is_empty() || chunk.sample_rate == 0 || chunk.channels == 0 {
                    continue;
                }
                self.queued_samples += chunk.samples.len();
                self.chunks.push_back(chunk);
            }
            while self.queued_samples > MAX_QUEUED_SAMPLES && self.chunks.len() > 2 {
                if let Some(dropped) = self.chunks.pop_back() {
                    self.queued_samples = self.queued_samples.saturating_sub(dropped.samples.len());
                }
            }
            return;
        }

        // Preserve the currently playing head chunk if we are mid-chunk.
        let active_head = if self.frame_cursor > 0.0 {
            self.chunks.pop_front()
        } else {
            None
        };
        let min_pts = active_head.as_ref().map(|c| chunk_end_secs(c) - 0.005);

        let mut all: Vec<DecodedAudioChunk> = self.chunks.drain(..).collect();
        for chunk in incoming {
            if chunk.samples.is_empty() || chunk.sample_rate == 0 || chunk.channels == 0 {
                continue;
            }
            if let Some(floor) = min_pts
                && chunk_end_secs(&chunk) <= floor
            {
                continue;
            }
            all.push(chunk);
        }
        all.sort_by(|a, b| a.pts_secs.total_cmp(&b.pts_secs));
        all.dedup_by(|a, b| (a.pts_secs - b.pts_secs).abs() < 1e-4);

        self.chunks.clear();
        if let Some(head) = active_head {
            self.chunks.push_back(head);
        }
        for c in all {
            self.chunks.push_back(c);
        }

        self.queued_samples = self.chunks.iter().map(|c| c.samples.len()).sum();
        while self.queued_samples > MAX_QUEUED_SAMPLES && self.chunks.len() > 2 {
            if let Some(dropped) = self.chunks.pop_back() {
                self.queued_samples = self.queued_samples.saturating_sub(dropped.samples.len());
            }
        }
    }

    pub(crate) fn remove_range(&mut self, start: f64, end: f64) {
        let mut kept = VecDeque::with_capacity(self.chunks.len());
        let mut reset_cursor = false;
        for (idx, chunk) in self.chunks.drain(..).enumerate() {
            let c_end = chunk_end_secs(&chunk);
            if c_end <= start || chunk.pts_secs >= end {
                kept.push_back(chunk);
            } else if idx == 0 {
                reset_cursor = true;
            }
        }
        self.chunks = kept;
        if reset_cursor {
            self.frame_cursor = 0.0;
        }
        self.queued_samples = self.chunks.iter().map(|c| c.samples.len()).sum();
    }

    /// Drop everything queued and start over at `target_secs`. Returns the
    /// epoch that output decoded for the new position must carry.
    pub(crate) fn seek(&mut self, target_secs: f64) -> u64 {
        self.clear();
        self.start_at = Some(target_secs);
        self.epoch
    }

    /// Move the cursor to `position_secs`, dropping the chunks before it.
    pub(crate) fn discard_until(&mut self, position_secs: f64) {
        while let Some(front) = self.chunks.front()
            && chunk_end_secs(front) <= position_secs
        {
            self.use_up_front();
        }
        if let Some(front) = self.chunks.front() {
            let offset = (position_secs - front.pts_secs) * f64::from(front.sample_rate);
            self.frame_cursor = self.frame_cursor.max(offset);
        }
    }

    /// The first chunk has been played.
    fn use_up_front(&mut self) {
        if let Some(front) = self.chunks.pop_front() {
            self.queued_samples = self.queued_samples.saturating_sub(front.samples.len());
            self.used_up_to = Some(chunk_end_secs(&front));
            self.used_up.push(front);
        }
        self.frame_cursor = 0.0;
    }

    /// Presentation time up to which audio has been decoded.
    pub(crate) fn decoded_end_secs(&self) -> Option<f64> {
        self.chunks.back().map(chunk_end_secs).or(self.used_up_to)
    }

    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    pub(crate) fn queued_secs(&self) -> f64 {
        self.queued_samples as f64 / (48_000.0 * 2.0)
    }

    pub(crate) fn clear(&mut self) {
        self.chunks.clear();
        self.queued_samples = 0;
        self.frame_cursor = 0.0;
        self.clock_secs = None;
        self.clock_updated_at = None;
        self.start_at = None;
        self.used_up_to = None;
        self.epoch += 1;
    }

    /// The next sample for a device with `device_rate`, and its presentation
    /// timestamp.
    #[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
    pub(super) fn next_stereo_sample(
        &mut self,
        device_rate: u32,
        playback_rate: f64,
    ) -> Option<(f32, f32, f64)> {
        loop {
            let front = self.chunks.front()?;
            let src_ch = front.channels as usize;
            let total_frames = front.samples.len() / src_ch.max(1);
            if total_frames == 0 {
                self.use_up_front();
                continue;
            }

            let idx0 = self.frame_cursor.floor() as usize;
            if idx0 >= total_frames {
                let overflow_frames = self.frame_cursor - total_frames as f64;
                let src_rate = front.sample_rate as f64;
                self.use_up_front();
                if let Some(next_front) = self.chunks.front() {
                    let overflow_secs = overflow_frames / src_rate.max(1.0);
                    self.frame_cursor = overflow_secs * (next_front.sample_rate as f64);
                }
                continue;
            }

            let frac = (self.frame_cursor - idx0 as f64) as f32;
            let (l0, r0) = read_stereo_frame(&front.samples, src_ch, idx0);
            // What follows the last frame is in the next chunk.
            let (l1, r1) = match self.chunks.get(1) {
                _ if idx0 + 1 < total_frames => read_stereo_frame(&front.samples, src_ch, idx0 + 1),
                Some(next) => read_stereo_frame(&next.samples, next.channels as usize, 0),
                None => (l0, r0),
            };
            let l = l0 + (l1 - l0) * frac;
            let r = r0 + (r1 - r0) * frac;
            let pts = front.pts_secs + (self.frame_cursor / front.sample_rate as f64);

            let step = (front.sample_rate as f64 / device_rate as f64) * playback_rate;
            self.frame_cursor += step;
            return Some((l, r, pts));
        }
    }

    pub(crate) fn master_clock(&self, now: Instant) -> Option<f64> {
        if !self.playing {
            return None;
        }
        let base = self.clock_secs?;
        let updated = self.clock_updated_at?;
        let age = now.saturating_duration_since(updated).as_secs_f64();
        // If the hardware callback hasn't fired recently (underflow / stalled),
        // fall back to the wall clock rather than freezing video.
        if age > 0.25 {
            return None;
        }
        Some((base + age * self.playback_rate).min(self.clock_end))
    }
}

#[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
fn read_stereo_frame(samples: &[f32], channels: usize, frame_idx: usize) -> (f32, f32) {
    let base = frame_idx * channels;
    let l = samples.get(base).copied().unwrap_or(0.0);
    let r = if channels >= 2 {
        samples.get(base + 1).copied().unwrap_or(l)
    } else {
        l
    };
    (l, r)
}

fn chunk_end_secs(chunk: &DecodedAudioChunk) -> f64 {
    let frames = chunk.samples.len() / (chunk.channels.max(1) as usize);
    chunk.pts_secs + (frames as f64 / chunk.sample_rate.max(1) as f64)
}
