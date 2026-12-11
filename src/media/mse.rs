//! Streaming Media Source Extensions (MSE) demuxer, decoder, and playback clock.
//!
//! Each `<video>` / `<audio>` element attached to a `MediaSource` owns an
//! [`MseMediaPlayer`]. Compressed init and media segments appended via
//! `SourceBuffer.appendBuffer` are framed (supporting split appends across both
//! ISO-BMFF fMP4 and EBML WebM), queued to a lazy background worker thread, and
//! decoded in memory via FFmpeg's `AVIOContext` when the `media-ffmpeg` feature
//! is enabled. Decoded video frames are held in a bounded PTS-ordered buffer
//! and presented into Blitz via `BlitzDocument::set_element_raster_frame`.

use super::audio::AudioSink;
use std::collections::BTreeMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[cfg(feature = "media-ffmpeg")]
use std::ffi::{c_int, c_void};

#[cfg(feature = "media-ffmpeg")]
use ffmpeg_next as ffmpeg;

/// Soft ceiling on decoded RGBA video frames held in RAM per player (~64 MiB).
const MAX_DECODED_FRAME_BYTES: usize = 64 * 1024 * 1024;

/// Minimum interval between JS `timeupdate` events (HTML spec allows 15–250ms).
const TIMEUPDATE_INTERVAL: Duration = Duration::from_millis(250);

/// One decoded video frame ready for painting into a `<video>` element.
#[derive(Clone)]
pub(crate) struct DecodedVideoFrame {
    pub(crate) pts_secs: f64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: peniko::Blob<u8>,
}

/// One decoded stereo f32 PCM audio chunk (interleaved stereo @ 48 kHz).
#[derive(Clone)]
pub(crate) struct DecodedAudioChunk {
    pub(crate) pts_secs: f64,
    pub(crate) sample_rate: u32,
    pub(crate) channels: u16,
    pub(crate) samples: Vec<f32>,
}

/// Summary of what changed during [`MseMediaPlayer::advance`].
pub(crate) struct MediaTickUpdate {
    /// New video frame to upload into Blitz (only set when the presented frame changed).
    pub(crate) frame: Option<DecodedVideoFrame>,
    pub(crate) current_time: f64,
    pub(crate) video_width: u32,
    pub(crate) video_height: u32,
    pub(crate) dimensions_changed: bool,
    pub(crate) timeupdate_due: bool,
    pub(crate) newly_ended: bool,
}

#[derive(Clone)]
struct CompressedSegment {
    init: Vec<u8>,
    data: Vec<u8>,
    timestamp_offset: f64,
    start_hint: f64,
    end_hint: f64,
    decoded: bool,
}

#[derive(Default)]
struct TrackBuffer {
    is_video: bool,
    is_webm: bool,
    init_segment: Option<Vec<u8>>,
    pending: Vec<u8>,
    segments: Vec<CompressedSegment>,
}

#[cfg_attr(not(feature = "media-ffmpeg"), allow(dead_code))]
struct DecodeJob {
    generation: u64,
    is_video: bool,
    init: Vec<u8>,
    segment: Vec<u8>,
    timestamp_offset: f64,
}

struct DecodeResult {
    generation: u64,
    video_frames: Vec<DecodedVideoFrame>,
    audio_chunks: Vec<DecodedAudioChunk>,
    error: Option<String>,
}

struct DecoderWorker {
    tx: mpsc::Sender<DecodeJob>,
    rx: mpsc::Receiver<DecodeResult>,
    in_flight: usize,
}

impl DecoderWorker {
    fn spawn() -> Option<Self> {
        #[cfg(not(feature = "media-ffmpeg"))]
        {
            None
        }
        #[cfg(feature = "media-ffmpeg")]
        {
            if !ensure_ffmpeg_init() {
                return None;
            }
            let (job_tx, job_rx) = mpsc::channel::<DecodeJob>();
            let (res_tx, res_rx) = mpsc::channel::<DecodeResult>();
            let spawned = std::thread::Builder::new()
                .name("aurora-media-dec".into())
                .spawn(move || {
                    while let Ok(job) = job_rx.recv() {
                        let res = decode_job(job);
                        if res_tx.send(res).is_err() {
                            break;
                        }
                    }
                });
            spawned.ok().map(|_| Self {
                tx: job_tx,
                rx: res_rx,
                in_flight: 0,
            })
        }
    }
}

/// Per-`<video>` / `<audio>` MSE playback engine and presentation clock.
pub(crate) struct MseMediaPlayer {
    tracks: BTreeMap<u32, TrackBuffer>,
    worker: Option<DecoderWorker>,
    worker_attempted: bool,
    generation: u64,

    video_frames: Vec<DecodedVideoFrame>,
    decoded_frame_bytes: usize,
    audio_sink: AudioSink,

    playing: bool,
    ended: bool,
    media_source_ended: bool,
    current_time: f64,
    duration: f64,
    playback_rate: f64,
    volume: f64,
    muted: bool,

    last_tick: Option<Instant>,
    last_timeupdate: Option<Instant>,
    presented_pts: Option<f64>,
    video_width: u32,
    video_height: u32,
    total_decoded_frames: u64,
    dropped_frames: u64,
}

impl Default for MseMediaPlayer {
    fn default() -> Self {
        Self {
            tracks: BTreeMap::new(),
            worker: None,
            worker_attempted: false,
            generation: 1,
            video_frames: Vec::new(),
            decoded_frame_bytes: 0,
            audio_sink: AudioSink::default(),
            playing: false,
            ended: false,
            media_source_ended: false,
            current_time: 0.0,
            duration: f64::NAN,
            playback_rate: 1.0,
            volume: 1.0,
            muted: false,
            last_tick: None,
            last_timeupdate: None,
            presented_pts: None,
            video_width: 0,
            video_height: 0,
            total_decoded_frames: 0,
            dropped_frames: 0,
        }
    }
}

impl MseMediaPlayer {
    /// Feed bytes from `SourceBuffer.appendBuffer` into track `sb_id`.
    pub(crate) fn append_buffer(
        &mut self,
        sb_id: u32,
        mime: &str,
        bytes: &[u8],
        timestamp_offset: f64,
        range_hint: Option<(f64, f64)>,
    ) {
        if bytes.is_empty() {
            return;
        }
        let mime_lc = mime.to_ascii_lowercase();
        let is_video = mime_lc.starts_with("video/");
        let is_webm = mime_lc.contains("webm");

        let track = self.tracks.entry(sb_id).or_insert_with(|| TrackBuffer {
            is_video,
            is_webm,
            ..TrackBuffer::default()
        });
        track.is_video = is_video;
        track.is_webm = is_webm;

        let extracted = if is_webm {
            extract_webm_units(&mut track.pending, bytes)
        } else {
            extract_fmp4_units(&mut track.pending, bytes)
        };

        if let Some(init) = extracted.init_segment {
            track.init_segment = Some(init);
        }

        let mut newly_added = Vec::new();
        if let Some(init) = track.init_segment.clone() {
            for seg_bytes in extracted.media_segments {
                let (start_hint, end_hint) = range_hint.unwrap_or((0.0, 0.0));
                let seg = CompressedSegment {
                    init: init.clone(),
                    data: seg_bytes,
                    timestamp_offset,
                    start_hint,
                    end_hint,
                    decoded: false,
                };
                newly_added.push((track.segments.len(), seg.clone()));
                track.segments.push(seg);
            }
        }

        if !newly_added.is_empty() {
            self.ensure_worker();
            for (idx, seg) in newly_added {
                self.submit_decode(sb_id, idx, seg, is_video);
            }
        }
    }

    /// Evict stored compressed segments and decoded frames overlapping `[start, end]`.
    pub(crate) fn remove_range(&mut self, sb_id: u32, start: f64, end: f64) {
        if let Some(track) = self.tracks.get_mut(&sb_id) {
            track
                .segments
                .retain(|s| s.end_hint <= start || s.start_hint >= end);
            if track.is_video {
                self.video_frames
                    .retain(|f| f.pts_secs < start || f.pts_secs >= end);
                self.recompute_frame_bytes();
            } else {
                self.audio_sink.remove_range(start, end);
            }
        }
    }

    pub(crate) fn play(&mut self, now: Instant) {
        if self.ended && self.duration.is_finite() && self.duration > 0.0 {
            self.seek(0.0, now);
        }
        self.playing = true;
        self.ended = false;
        self.last_tick = Some(now);
        self.audio_sink.set_playing(true);
    }

    pub(crate) fn pause(&mut self, now: Instant) {
        self.advance_clock_only(now);
        self.playing = false;
        self.last_tick = None;
        self.audio_sink.set_playing(false);
    }

    pub(crate) fn seek(&mut self, target_secs: f64, now: Instant) {
        let mut t = if target_secs.is_finite() {
            target_secs.max(0.0)
        } else {
            0.0
        };
        if self.duration.is_finite() && self.duration > 0.0 {
            t = t.min(self.duration);
        }
        self.current_time = t;
        self.ended = false;
        self.presented_pts = None;
        self.last_tick = self.playing.then_some(now);
        self.audio_sink.seek(t);

        // Re-queue evicted video segments and audio segments around the seek target.
        let have_near = self
            .video_frames
            .iter()
            .any(|f| (f.pts_secs - t).abs() <= 1.0);
        self.requeue_segments_around(t, !have_near);
    }

    pub(crate) fn set_playback_rate(&mut self, rate: f64, now: Instant) {
        self.advance_clock_only(now);
        if rate.is_finite() && rate > 0.0 {
            self.playback_rate = rate;
            self.audio_sink.set_playback_rate(rate);
        }
    }

    pub(crate) fn set_volume(&mut self, volume: f64) {
        if volume.is_finite() {
            self.volume = volume.clamp(0.0, 1.0);
            self.audio_sink.set_volume(self.volume);
        }
    }

    pub(crate) fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        self.audio_sink.set_muted(muted);
    }

    pub(crate) fn set_duration(&mut self, duration: f64) {
        if duration.is_finite() && duration >= 0.0 {
            self.duration = duration;
        }
    }

    pub(crate) fn set_media_source_ended(&mut self, ended: bool) {
        self.media_source_ended = ended;
    }

    pub(crate) fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.tracks.clear();
        self.video_frames.clear();
        self.decoded_frame_bytes = 0;
        self.audio_sink.set_playing(false);
        self.audio_sink.clear();
        self.playing = false;
        self.ended = false;
        self.media_source_ended = false;
        self.current_time = 0.0;
        self.duration = f64::NAN;
        self.last_tick = None;
        self.last_timeupdate = None;
        self.presented_pts = None;
    }

    /// True while video is playing or the background decoder still has jobs in flight.
    pub(crate) fn is_active(&self) -> bool {
        (self.playing && !self.ended) || self.has_pending_decode()
    }

    /// True while the background decoder has jobs in flight.
    pub(crate) fn has_pending_decode(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| w.in_flight > 0)
    }

    pub(crate) fn quality_counts(&self) -> (u64, u64) {
        (self.total_decoded_frames, self.dropped_frames)
    }

    /// Returns the currently selected decoded video frame, if any.
    pub(crate) fn current_frame(&self) -> Option<DecodedVideoFrame> {
        let pts = self.presented_pts?;
        let idx = self
            .video_frames
            .partition_point(|f| f.pts_secs <= pts + 1e-4)
            .saturating_sub(1);
        self.video_frames.get(idx).cloned()
    }

    /// Drain decoded results, advance the playback clock, and return any new frame/events.
    pub(crate) fn advance(&mut self, now: Instant) -> MediaTickUpdate {
        self.drain_worker();

        let prev_time = self.current_time;
        let prev_ended = self.ended;
        self.advance_clock_only(now);

        let mut frame_to_present: Option<DecodedVideoFrame> = None;
        let mut dimensions_changed = false;

        if !self.video_frames.is_empty() {
            let idx = self
                .video_frames
                .partition_point(|f| f.pts_secs <= self.current_time + 0.004)
                .saturating_sub(1);
            let candidate = &self.video_frames[idx];
            let changed = self
                .presented_pts
                .is_none_or(|prev| (prev - candidate.pts_secs).abs() > 1e-4);
            if changed {
                if let Some(prev_pts) = self.presented_pts {
                    let prev_idx = self
                        .video_frames
                        .partition_point(|f| f.pts_secs <= prev_pts + 1e-4)
                        .saturating_sub(1);
                    if idx > prev_idx + 1 {
                        self.dropped_frames += (idx - prev_idx - 1) as u64;
                    }
                }
                self.presented_pts = Some(candidate.pts_secs);
                if candidate.width != self.video_width || candidate.height != self.video_height {
                    self.video_width = candidate.width;
                    self.video_height = candidate.height;
                    dimensions_changed = true;
                }
                frame_to_present = Some(candidate.clone());
            }
            self.evict_old_frames();
        }

        let newly_ended = !prev_ended && self.ended;
        let time_moved = (self.current_time - prev_time).abs() > 1e-4;
        let timeupdate_due = newly_ended
            || (time_moved
                && self
                    .last_timeupdate
                    .is_none_or(|t| now.saturating_duration_since(t) >= TIMEUPDATE_INTERVAL));
        if timeupdate_due {
            self.last_timeupdate = Some(now);
        }

        MediaTickUpdate {
            frame: frame_to_present,
            current_time: self.current_time,
            video_width: self.video_width,
            video_height: self.video_height,
            dimensions_changed,
            timeupdate_due,
            newly_ended,
        }
    }

    fn advance_clock_only(&mut self, now: Instant) {
        if !self.playing || self.ended {
            return;
        }
        let mut next = if let Some(audio_clock) = self.audio_sink.master_clock(now) {
            self.last_tick = Some(now);
            audio_clock
        } else {
            let Some(last) = self.last_tick else {
                self.last_tick = Some(now);
                return;
            };
            let dt = now.saturating_duration_since(last).as_secs_f64();
            self.last_tick = Some(now);
            if dt <= 0.0 {
                return;
            }
            // Clamp huge single-tick jumps (e.g. window dragged or paused by OS).
            self.current_time + dt.min(0.25) * self.playback_rate
        };

        if let Some(max_end) = self.max_playable_time()
            && next >= max_end
        {
            next = max_end;
            if self.media_source_ended
                && (!self.duration.is_finite() || next + 0.05 >= self.duration)
            {
                if self.duration.is_finite() && self.duration > 0.0 {
                    next = self.duration;
                }
                self.ended = true;
                self.playing = false;
                self.audio_sink.set_playing(false);
            }
        }
        self.current_time = next;
    }

    fn max_playable_time(&self) -> Option<f64> {
        let mut max_t: Option<f64> = None;
        if let Some(last) = self.video_frames.last() {
            max_t = Some(last.pts_secs + 0.04);
        }
        for track in self.tracks.values() {
            for seg in &track.segments {
                if seg.end_hint > 0.0 {
                    max_t = Some(max_t.map_or(seg.end_hint, |m| m.max(seg.end_hint)));
                }
            }
        }
        if self.duration.is_finite() && self.duration > 0.0 {
            max_t = Some(max_t.map_or(self.duration, |m| m.min(self.duration)));
        }
        max_t
    }

    fn ensure_worker(&mut self) {
        if self.worker.is_none() && !self.worker_attempted {
            self.worker_attempted = true;
            self.worker = DecoderWorker::spawn();
        }
    }

    fn submit_decode(&mut self, sb_id: u32, seg_idx: usize, seg: CompressedSegment, is_video: bool) {
        let Some(worker) = self.worker.as_mut() else {
            return;
        };
        let job = DecodeJob {
            generation: self.generation,
            is_video,
            init: seg.init,
            segment: seg.data,
            timestamp_offset: seg.timestamp_offset,
        };
        if worker.tx.send(job).is_ok() {
            worker.in_flight += 1;
            if let Some(track) = self.tracks.get_mut(&sb_id)
                && let Some(entry) = track.segments.get_mut(seg_idx)
            {
                entry.decoded = true;
            }
        }
    }

    fn requeue_segments_around(&mut self, target_secs: f64, include_video: bool) {
        let mut to_submit = Vec::new();
        for (&sb_id, track) in &mut self.tracks {
            if track.is_video && !include_video {
                continue;
            }
            for (idx, seg) in track.segments.iter_mut().enumerate() {
                if seg.end_hint >= target_secs && seg.start_hint <= target_secs + 5.0 {
                    seg.decoded = false;
                    to_submit.push((sb_id, idx, seg.clone(), track.is_video));
                }
            }
        }
        if !to_submit.is_empty() {
            self.ensure_worker();
            for (sb_id, idx, seg, is_video) in to_submit {
                self.submit_decode(sb_id, idx, seg, is_video);
            }
        }
    }

    fn drain_worker(&mut self) {
        let mut results = Vec::new();
        if let Some(worker) = self.worker.as_mut() {
            while let Ok(res) = worker.rx.try_recv() {
                worker.in_flight = worker.in_flight.saturating_sub(1);
                results.push(res);
            }
        }
        for res in results {
            if res.generation != self.generation {
                continue;
            }
            if let Some(err) = res.error {
                log::debug!(target: "aurora::media", "[MEDIA] segment decode skipped: {err}");
            }
            if !res.video_frames.is_empty() {
                self.total_decoded_frames += res.video_frames.len() as u64;
                self.video_frames.extend(res.video_frames);
                self.video_frames
                    .sort_by(|a, b| a.pts_secs.total_cmp(&b.pts_secs));
                self.video_frames
                    .dedup_by(|a, b| (a.pts_secs - b.pts_secs).abs() < 1e-4);
                self.recompute_frame_bytes();
            }
            if !res.audio_chunks.is_empty() {
                self.audio_sink.push_chunks(res.audio_chunks);
            }
        }
    }

    fn recompute_frame_bytes(&mut self) {
        self.decoded_frame_bytes = self
            .video_frames
            .iter()
            .map(|f| (f.width as usize) * (f.height as usize) * 4)
            .sum();
    }

    fn evict_old_frames(&mut self) {
        if self.decoded_frame_bytes <= MAX_DECODED_FRAME_BYTES {
            return;
        }
        let cutoff = (self.current_time - 1.0).max(0.0);
        self.video_frames.retain(|f| f.pts_secs >= cutoff);
        self.recompute_frame_bytes();
        // Still over budget? Drop furthest-future frames last, oldest first.
        while self.decoded_frame_bytes > MAX_DECODED_FRAME_BYTES && self.video_frames.len() > 2 {
            let removed = self.video_frames.remove(0);
            let sz = (removed.width as usize) * (removed.height as usize) * 4;
            self.decoded_frame_bytes = self.decoded_frame_bytes.saturating_sub(sz);
        }
    }
}

// ---------------------------------------------------------------------------
// Segment framing (fMP4 & WebM) — accumulates partial appends cleanly
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct ExtractedUnits {
    init_segment: Option<Vec<u8>>,
    media_segments: Vec<Vec<u8>>,
}

fn read_u32_be(s: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_be_bytes(s.get(off..off + 4)?.try_into().ok()?))
}

fn read_u64_be(s: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_be_bytes(s.get(off..off + 8)?.try_into().ok()?))
}

/// Extract complete ISO-BMFF `init` (`ftyp`+`moov`) and `media` (`moof`+`mdat`)
/// segments from `pending + incoming`, leaving any trailing incomplete box or
/// unpaired `moof` in `pending` for the next `appendBuffer` call.
fn extract_fmp4_units(pending: &mut Vec<u8>, incoming: &[u8]) -> ExtractedUnits {
    pending.extend_from_slice(incoming);
    let mut out = ExtractedUnits::default();

    let mut boxes: Vec<([u8; 4], usize, usize)> = Vec::new();
    let mut offset = 0usize;
    while offset + 8 <= pending.len() {
        let Some(size32) = read_u32_be(pending, offset) else {
            break;
        };
        let fourcc: [u8; 4] = pending[offset + 4..offset + 8].try_into().unwrap();
        let box_end = if size32 == 1 {
            let Some(size64) = read_u64_be(pending, offset + 8) else {
                break;
            };
            let Ok(sz) = usize::try_from(size64) else {
                break;
            };
            if sz < 16 {
                break;
            }
            match offset.checked_add(sz) {
                Some(e) if e <= pending.len() => e,
                _ => break,
            }
        } else if size32 == 0 {
            pending.len()
        } else {
            let sz = size32 as usize;
            if sz < 8 {
                break;
            }
            match offset.checked_add(sz) {
                Some(e) if e <= pending.len() => e,
                _ => break,
            }
        };
        boxes.push((fourcc, offset, box_end));
        offset = box_end;
    }

    let mut consumed = 0usize;
    let mut init_start: Option<usize> = None;
    let mut frag_start: Option<usize> = None;

    for &(fourcc, start, end) in &boxes {
        match &fourcc {
            b"ftyp" => {
                init_start = Some(start);
                frag_start = None;
            }
            b"moov" => {
                let s = init_start.take().unwrap_or(start);
                out.init_segment = Some(pending[s..end].to_vec());
                consumed = end;
                frag_start = None;
            }
            b"styp" | b"sidx" | b"prft" | b"emsg" => {
                if init_start.is_none() && frag_start.is_none() {
                    frag_start = Some(start);
                }
            }
            b"moof" => {
                if frag_start.is_none() {
                    frag_start = Some(start);
                }
            }
            b"mdat" => {
                if let Some(s) = frag_start.take() {
                    out.media_segments.push(pending[s..end].to_vec());
                    consumed = end;
                } else {
                    consumed = end;
                }
            }
            _ => {
                if init_start.is_none() && frag_start.is_none() {
                    consumed = end;
                }
            }
        }
    }

    if consumed > 0 {
        pending.drain(..consumed);
    }
    out
}

fn read_ebml_id(bytes: &[u8], offset: usize) -> Option<(u32, usize)> {
    let first = *bytes.get(offset)?;
    if first == 0 {
        return None;
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 4 || offset + len > bytes.len() {
        return None;
    }
    let mut id = 0u32;
    for i in 0..len {
        id = (id << 8) | bytes[offset + i] as u32;
    }
    Some((id, offset + len))
}

fn read_ebml_size(bytes: &[u8], offset: usize) -> Option<(Option<usize>, usize)> {
    let first = *bytes.get(offset)?;
    if first == 0 {
        return None;
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 8 || offset + len > bytes.len() {
        return None;
    }
    let mask = if len == 8 { 0 } else { (1u8 << (8 - len)) - 1 };
    let mut val = (first & mask) as u64;
    let mut all_ones = (first & mask) == mask;
    for i in 1..len {
        let b = bytes[offset + i];
        if b != 0xFF {
            all_ones = false;
        }
        val = (val << 8) | b as u64;
    }
    if all_ones {
        return Some((None, offset + len));
    }
    Some((usize::try_from(val).ok(), offset + len))
}

/// Rewrite a WebM init segment so its `Segment` element (`0x18538067`) uses
/// unknown size (`0x01FFFFFFFFFFFFFF`), ensuring FFmpeg's Matroska demuxer
/// reads concatenated `Cluster` segments past the end of `Info`+`Tracks`.
fn normalize_webm_init(init: &[u8]) -> Vec<u8> {
    let mut off = 0usize;
    while off < init.len() {
        let Some((id, after_id)) = read_ebml_id(init, off) else {
            break;
        };
        let Some((size_opt, payload_start)) = read_ebml_size(init, after_id) else {
            break;
        };
        if id == 0x1853_8067 {
            if size_opt.is_none() {
                return init.to_vec();
            }
            let mut out = Vec::with_capacity(init.len() + 8);
            out.extend_from_slice(&init[..after_id]);
            out.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
            out.extend_from_slice(&init[payload_start..]);
            return out;
        }
        let Some(sz) = size_opt else {
            break;
        };
        let Some(next) = payload_start.checked_add(sz) else {
            break;
        };
        if next > init.len() || next <= off {
            break;
        }
        off = next;
    }
    init.to_vec()
}

/// Extract WebM init (`EBML`+`Segment` header+`Info`+`Tracks`) and `Cluster`
/// (`0x1F43B675`) media segments.
fn extract_webm_units(pending: &mut Vec<u8>, incoming: &[u8]) -> ExtractedUnits {
    pending.extend_from_slice(incoming);
    let mut out = ExtractedUnits::default();

    let mut offset = 0usize;
    // Check if the buffer begins with an EBML header (init segment).
    if pending.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        // Scan for the first Cluster (0x1F43B675), if present in the same buffer.
        if let Some(cluster_pos) = find_ebml_cluster(pending) {
            out.init_segment = Some(normalize_webm_init(&pending[..cluster_pos]));
            offset = cluster_pos;
        } else {
            out.init_segment = Some(normalize_webm_init(pending));
            pending.clear();
            return out;
        }
    }

    while offset < pending.len() {
        let Some((id, after_id)) = read_ebml_id(pending, offset) else {
            break;
        };
        let Some((size_opt, payload_start)) = read_ebml_size(pending, after_id) else {
            break;
        };
        if id == 0x1F43_B675 {
            match size_opt {
                Some(sz) => {
                    let Some(end) = payload_start.checked_add(sz) else {
                        break;
                    };
                    if end > pending.len() {
                        // Incomplete Cluster — wait for remaining bytes.
                        break;
                    }
                    out.media_segments.push(pending[offset..end].to_vec());
                    offset = end;
                }
                None => {
                    // Unknown-size Cluster runs to next Cluster or end of buffer.
                    let rest = &pending[payload_start..];
                    let end = find_ebml_cluster(rest)
                        .map(|rel| payload_start + rel)
                        .unwrap_or(pending.len());
                    out.media_segments.push(pending[offset..end].to_vec());
                    offset = end;
                }
            }
        } else if let Some(sz) = size_opt {
            let Some(end) = payload_start.checked_add(sz) else {
                break;
            };
            if end > pending.len() {
                break;
            }
            offset = end;
        } else {
            // Unknown-size non-cluster container (e.g. Segment): step into payload.
            offset = payload_start;
        }
    }

    if offset > 0 {
        pending.drain(..offset);
    }
    out
}

fn find_ebml_cluster(slice: &[u8]) -> Option<usize> {
    slice.windows(4).position(|w| w == [0x1F, 0x43, 0xB6, 0x75])
}

// ---------------------------------------------------------------------------
// FFmpeg in-memory AVIO demuxer + decoder (`media-ffmpeg` feature)
// ---------------------------------------------------------------------------

#[cfg(feature = "media-ffmpeg")]
fn ensure_ffmpeg_init() -> bool {
    use std::sync::OnceLock;
    static INIT: OnceLock<bool> = OnceLock::new();
    *INIT.get_or_init(|| {
        if let Err(err) = ffmpeg::init() {
            log::warn!(target: "aurora::media", "[MEDIA] ffmpeg::init failed: {err}");
            return false;
        }
        ffmpeg::log::set_level(ffmpeg::log::Level::Quiet);
        true
    })
}

#[cfg(feature = "media-ffmpeg")]
struct MemoryReader {
    data: Vec<u8>,
    pos: usize,
}

#[cfg(feature = "media-ffmpeg")]
unsafe extern "C" fn avio_read_packet(
    opaque: *mut c_void,
    buf: *mut u8,
    buf_size: c_int,
) -> c_int {
    if opaque.is_null() || buf.is_null() || buf_size <= 0 {
        return ffmpeg::ffi::AVERROR_EOF;
    }
    let reader = unsafe { &mut *(opaque as *mut MemoryReader) };
    let remaining = reader.data.len().saturating_sub(reader.pos);
    if remaining == 0 {
        return ffmpeg::ffi::AVERROR_EOF;
    }
    let to_copy = remaining.min(buf_size as usize);
    unsafe {
        std::ptr::copy_nonoverlapping(reader.data.as_ptr().add(reader.pos), buf, to_copy);
    }
    reader.pos += to_copy;
    to_copy as c_int
}

#[cfg(feature = "media-ffmpeg")]
unsafe extern "C" fn avio_seek(opaque: *mut c_void, offset: i64, whence: c_int) -> i64 {
    const SEEK_SET: c_int = 0;
    const SEEK_CUR: c_int = 1;
    const SEEK_END: c_int = 2;
    if opaque.is_null() {
        return -1;
    }
    let reader = unsafe { &mut *(opaque as *mut MemoryReader) };
    if whence == ffmpeg::ffi::AVSEEK_SIZE {
        return reader.data.len() as i64;
    }
    let base: i64 = match whence & !ffmpeg::ffi::AVSEEK_FORCE {
        SEEK_SET => 0,
        SEEK_CUR => reader.pos as i64,
        SEEK_END => reader.data.len() as i64,
        _ => return -1,
    };
    let Some(next) = base.checked_add(offset) else {
        return -1;
    };
    if next < 0 || next > reader.data.len() as i64 {
        return -1;
    }
    reader.pos = next as usize;
    next
}

#[cfg(feature = "media-ffmpeg")]
struct MemoryInput {
    input: Option<ffmpeg::format::context::Input>,
    avio: *mut ffmpeg::ffi::AVIOContext,
    opaque: *mut MemoryReader,
}

#[cfg(feature = "media-ffmpeg")]
impl MemoryInput {
    fn open(data: Vec<u8>) -> Result<Self, String> {
        const AVIO_BUF_SIZE: usize = 32 * 1024;
        unsafe {
            let avio_buf = ffmpeg::ffi::av_malloc(AVIO_BUF_SIZE) as *mut u8;
            if avio_buf.is_null() {
                return Err("av_malloc failed".into());
            }
            let opaque = Box::into_raw(Box::new(MemoryReader { data, pos: 0 }));
            let avio = ffmpeg::ffi::avio_alloc_context(
                avio_buf,
                AVIO_BUF_SIZE as c_int,
                0,
                opaque as *mut c_void,
                Some(avio_read_packet),
                None,
                Some(avio_seek),
            );
            if avio.is_null() {
                ffmpeg::ffi::av_free(avio_buf as *mut c_void);
                drop(Box::from_raw(opaque));
                return Err("avio_alloc_context failed".into());
            }

            let mut fmt_ctx = ffmpeg::ffi::avformat_alloc_context();
            if fmt_ctx.is_null() {
                let mut avio_mut = avio;
                ffmpeg::ffi::av_freep(&mut (*avio_mut).buffer as *mut _ as *mut c_void);
                ffmpeg::ffi::avio_context_free(&mut avio_mut);
                drop(Box::from_raw(opaque));
                return Err("avformat_alloc_context failed".into());
            }
            (*fmt_ctx).pb = avio;
            (*fmt_ctx).flags |= ffmpeg::ffi::AVFMT_FLAG_CUSTOM_IO;

            let open_rc = ffmpeg::ffi::avformat_open_input(
                &mut fmt_ctx,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            if open_rc < 0 {
                // `avformat_open_input` frees `fmt_ctx` on error, but not our custom `avio`.
                let mut avio_mut = avio;
                ffmpeg::ffi::av_freep(&mut (*avio_mut).buffer as *mut _ as *mut c_void);
                ffmpeg::ffi::avio_context_free(&mut avio_mut);
                drop(Box::from_raw(opaque));
                return Err(format!("avformat_open_input failed: {open_rc}"));
            }

            let mut input = ffmpeg::format::context::Input::wrap(fmt_ctx);
            let info_rc =
                ffmpeg::ffi::avformat_find_stream_info(input.as_mut_ptr(), std::ptr::null_mut());
            if info_rc < 0 {
                drop(input);
                let mut avio_mut = avio;
                ffmpeg::ffi::av_freep(&mut (*avio_mut).buffer as *mut _ as *mut c_void);
                ffmpeg::ffi::avio_context_free(&mut avio_mut);
                drop(Box::from_raw(opaque));
                return Err(format!("avformat_find_stream_info failed: {info_rc}"));
            }

            Ok(Self {
                input: Some(input),
                avio,
                opaque,
            })
        }
    }

    fn input_mut(&mut self) -> &mut ffmpeg::format::context::Input {
        self.input.as_mut().expect("MemoryInput still open")
    }
}

#[cfg(feature = "media-ffmpeg")]
impl Drop for MemoryInput {
    fn drop(&mut self) {
        // Close AVFormatContext BEFORE freeing our custom AVIOContext & MemoryReader.
        drop(self.input.take());
        unsafe {
            if !self.avio.is_null() {
                ffmpeg::ffi::av_freep(&mut (*self.avio).buffer as *mut _ as *mut c_void);
                ffmpeg::ffi::avio_context_free(&mut self.avio);
            }
            if !self.opaque.is_null() {
                drop(Box::from_raw(self.opaque));
                self.opaque = std::ptr::null_mut();
            }
        }
    }
}

#[cfg(feature = "media-ffmpeg")]
fn decode_job(job: DecodeJob) -> DecodeResult {
    let mut combined = Vec::with_capacity(job.init.len() + job.segment.len());
    combined.extend_from_slice(&job.init);
    combined.extend_from_slice(&job.segment);

    if job.is_video {
        match decode_video_from_memory(combined, job.timestamp_offset) {
            Ok(video_frames) => DecodeResult {
                generation: job.generation,
                video_frames,
                audio_chunks: Vec::new(),
                error: None,
            },
            Err(err) => DecodeResult {
                generation: job.generation,
                video_frames: Vec::new(),
                audio_chunks: Vec::new(),
                error: Some(err),
            },
        }
    } else {
        match decode_audio_from_memory(combined, job.timestamp_offset) {
            Ok(audio_chunks) => DecodeResult {
                generation: job.generation,
                video_frames: Vec::new(),
                audio_chunks,
                error: None,
            },
            Err(err) => DecodeResult {
                generation: job.generation,
                video_frames: Vec::new(),
                audio_chunks: Vec::new(),
                error: Some(err),
            },
        }
    }
}

/// Output sample rate used by FFmpeg `swresample` for all decoded audio tracks.
#[cfg(feature = "media-ffmpeg")]
const AUDIO_OUT_RATE: u32 = 48_000;

#[cfg(feature = "media-ffmpeg")]
pub(crate) fn decode_audio_from_memory(
    bytes: Vec<u8>,
    timestamp_offset: f64,
) -> Result<Vec<DecodedAudioChunk>, String> {
    if !ensure_ffmpeg_init() {
        return Err("ffmpeg init failed".into());
    }
    let mut mem = MemoryInput::open(bytes)?;
    let input = mem.input_mut();
    let stream = input
        .streams()
        .best(ffmpeg::media::Type::Audio)
        .ok_or_else(|| "no audio stream found".to_string())?;
    let stream_index = stream.index();
    let time_base = stream.time_base();

    let codec_ctx = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
        .map_err(|e| e.to_string())?;
    let mut decoder = codec_ctx.decoder().audio().map_err(|e| e.to_string())?;

    let mut resampler: Option<(
        ffmpeg::format::Sample,
        ffmpeg::ChannelLayout,
        u32,
        ffmpeg::software::resampling::Context,
    )> = None;
    let mut chunks = Vec::new();
    let mut fallback_pts = timestamp_offset.max(0.0);

    for (pkt_stream, packet) in input.packets() {
        if pkt_stream.index() != stream_index {
            continue;
        }
        if decoder.send_packet(&packet).is_err() {
            continue;
        }
        drain_audio_frames(
            &mut decoder,
            &mut resampler,
            time_base,
            timestamp_offset,
            &mut fallback_pts,
            &mut chunks,
        )?;
    }

    let _ = decoder.send_eof();
    drain_audio_frames(
        &mut decoder,
        &mut resampler,
        time_base,
        timestamp_offset,
        &mut fallback_pts,
        &mut chunks,
    )?;

    if let Some((_, _, _, ref mut ctx)) = resampler {
        loop {
            let mut tail = ffmpeg::util::frame::Audio::empty();
            unsafe {
                tail.alloc(
                    ffmpeg::format::Sample::F32(ffmpeg::format::sample::Type::Packed),
                    1024,
                    ffmpeg::ChannelLayout::STEREO,
                );
            }
            let more = ctx.flush(&mut tail).map_err(|e| e.to_string())?;
            let out_frames = tail.samples();
            if out_frames == 0 {
                break;
            }
            push_resampled_audio(&tail, fallback_pts, &mut chunks);
            fallback_pts += out_frames as f64 / AUDIO_OUT_RATE as f64;
            if more.is_none() {
                break;
            }
        }
    }

    Ok(chunks)
}

#[cfg(feature = "media-ffmpeg")]
fn push_resampled_audio(
    resampled: &ffmpeg::util::frame::Audio,
    pts_secs: f64,
    out: &mut Vec<DecodedAudioChunk>,
) {
    let out_frames = resampled.samples();
    if out_frames == 0 {
        return;
    }
    let byte_len = out_frames * 2 * std::mem::size_of::<f32>();
    let raw = &resampled.data(0)[..byte_len.min(resampled.data(0).len())];
    let mut samples = Vec::with_capacity(raw.len() / 4);
    for &chunk in raw.as_chunks::<4>().0 {
        samples.push(f32::from_ne_bytes(chunk));
    }
    out.push(DecodedAudioChunk {
        pts_secs: pts_secs.max(0.0),
        sample_rate: AUDIO_OUT_RATE,
        channels: 2,
        samples,
    });
}

#[cfg(feature = "media-ffmpeg")]
fn drain_audio_frames(
    decoder: &mut ffmpeg::decoder::Audio,
    resampler: &mut Option<(
        ffmpeg::format::Sample,
        ffmpeg::ChannelLayout,
        u32,
        ffmpeg::software::resampling::Context,
    )>,
    time_base: ffmpeg::Rational,
    timestamp_offset: f64,
    fallback_pts: &mut f64,
    out: &mut Vec<DecodedAudioChunk>,
) -> Result<(), String> {
    let mut decoded = ffmpeg::util::frame::Audio::empty();
    while decoder.receive_frame(&mut decoded).is_ok() {
        let rate = decoded.rate();
        let fmt = decoded.format();
        if rate == 0 || decoded.samples() == 0 {
            continue;
        }
        let mut layout = decoded.channel_layout();
        if layout.is_empty() {
            layout = ffmpeg::ChannelLayout::default(decoded.channels() as i32);
            decoded.set_channel_layout(layout);
        }
        let needs_new = match resampler {
            Some((sf, sl, sr, _)) => *sf != fmt || *sl != layout || *sr != rate,
            None => true,
        };
        if needs_new {
            let ctx = ffmpeg::software::resampling::Context::get(
                fmt,
                layout,
                rate,
                ffmpeg::format::Sample::F32(ffmpeg::format::sample::Type::Packed),
                ffmpeg::ChannelLayout::STEREO,
                AUDIO_OUT_RATE,
            )
            .map_err(|e| e.to_string())?;
            *resampler = Some((fmt, layout, rate, ctx));
        }

        // Pre-allocate enough room for upsampling (e.g. 44.1 kHz -> 48 kHz),
        // because ffmpeg-next's `run` only allocates `decoded.samples()`.
        let out_cap = ((decoded.samples() as u64 * AUDIO_OUT_RATE as u64) / rate as u64 + 64) as usize;
        let mut resampled = ffmpeg::util::frame::Audio::empty();
        unsafe {
            resampled.alloc(
                ffmpeg::format::Sample::F32(ffmpeg::format::sample::Type::Packed),
                out_cap,
                ffmpeg::ChannelLayout::STEREO,
            );
        }
        resampler
            .as_mut()
            .expect("resampler initialized")
            .3
            .run(&decoded, &mut resampled)
            .map_err(|e| e.to_string())?;

        let out_frames = resampled.samples();
        if out_frames == 0 {
            continue;
        }

        let raw_pts = decoded.pts().or_else(|| decoded.timestamp());
        let pts_secs = match raw_pts {
            Some(pts) if time_base.denominator() > 0 => {
                (pts as f64 * time_base.numerator() as f64 / time_base.denominator() as f64)
                    + timestamp_offset
            }
            _ => *fallback_pts,
        }
        .max(0.0);
        *fallback_pts = pts_secs + (out_frames as f64 / AUDIO_OUT_RATE as f64);

        push_resampled_audio(&resampled, pts_secs, out);
    }
    Ok(())
}

#[cfg(feature = "media-ffmpeg")]
pub(crate) fn decode_video_from_memory(
    bytes: Vec<u8>,
    timestamp_offset: f64,
) -> Result<Vec<DecodedVideoFrame>, String> {
    if !ensure_ffmpeg_init() {
        return Err("ffmpeg init failed".into());
    }
    let mut mem = MemoryInput::open(bytes)?;
    let input = mem.input_mut();
    let stream = input
        .streams()
        .best(ffmpeg::media::Type::Video)
        .ok_or_else(|| "no video stream found".to_string())?;
    let stream_index = stream.index();
    let time_base = stream.time_base();

    let mut codec_ctx = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
        .map_err(|e| e.to_string())?;
    // Allow multi-threaded software decoding (especially helpful for AV1/VP9).
    codec_ctx.set_threading(ffmpeg::threading::Config {
        kind: ffmpeg::threading::Type::Frame,
        count: 0,
    });
    let mut decoder = codec_ctx.decoder().video().map_err(|e| e.to_string())?;

    let mut scaler: Option<(ffmpeg::format::Pixel, u32, u32, ffmpeg::software::scaling::Context)> =
        None;
    let mut frames = Vec::new();

    for (pkt_stream, packet) in input.packets() {
        if pkt_stream.index() != stream_index {
            continue;
        }
        if decoder.send_packet(&packet).is_err() {
            continue;
        }
        drain_video_frames(
            &mut decoder,
            &mut scaler,
            time_base,
            timestamp_offset,
            &mut frames,
        )?;
    }

    let _ = decoder.send_eof();
    drain_video_frames(
        &mut decoder,
        &mut scaler,
        time_base,
        timestamp_offset,
        &mut frames,
    )?;

    Ok(frames)
}

#[cfg(feature = "media-ffmpeg")]
fn drain_video_frames(
    decoder: &mut ffmpeg::decoder::Video,
    scaler: &mut Option<(ffmpeg::format::Pixel, u32, u32, ffmpeg::software::scaling::Context)>,
    time_base: ffmpeg::Rational,
    timestamp_offset: f64,
    out: &mut Vec<DecodedVideoFrame>,
) -> Result<(), String> {
    let mut decoded = ffmpeg::util::frame::Video::empty();
    while decoder.receive_frame(&mut decoded).is_ok() {
        let w = decoded.width();
        let h = decoded.height();
        let fmt = decoded.format();
        if w == 0 || h == 0 || fmt == ffmpeg::format::Pixel::None {
            continue;
        }
        let needs_new_scaler = match scaler {
            Some((sf, sw, sh, _)) => *sf != fmt || *sw != w || *sh != h,
            None => true,
        };
        if needs_new_scaler {
            let ctx = ffmpeg::software::scaling::Context::get(
                fmt,
                w,
                h,
                ffmpeg::format::Pixel::RGBA,
                w,
                h,
                ffmpeg::software::scaling::Flags::BILINEAR,
            )
            .map_err(|e| e.to_string())?;
            *scaler = Some((fmt, w, h, ctx));
        }

        let mut rgba = ffmpeg::util::frame::Video::empty();
        scaler
            .as_mut()
            .expect("scaler initialized")
            .3
            .run(&decoded, &mut rgba)
            .map_err(|e| e.to_string())?;

        let raw_pts = decoded.pts().or_else(|| decoded.timestamp());
        let pts_secs = match raw_pts {
            Some(pts) if time_base.denominator() > 0 => {
                (pts as f64 * time_base.numerator() as f64 / time_base.denominator() as f64)
                    + timestamp_offset
            }
            _ => out.len() as f64 / 30.0 + timestamp_offset,
        };

        let stride = rgba.stride(0);
        let row_len = w as usize * 4;
        let data = rgba.data(0);
        let mut pixels = Vec::with_capacity(row_len * h as usize);
        for row in 0..h as usize {
            let start = row * stride;
            pixels.extend_from_slice(&data[start..start + row_len]);
        }

        out.push(DecodedVideoFrame {
            pts_secs: pts_secs.max(0.0),
            width: w,
            height: h,
            rgba: peniko::Blob::from(pixels),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box_wrap(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let len = (8 + payload.len()) as u32;
        let mut out = Vec::with_capacity(len as usize);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn fmp4_framer_handles_split_moof_and_mdat_appends() {
        let mut pending = Vec::new();
        let mut init = box_wrap(b"ftyp", b"iso5");
        init.extend_from_slice(&box_wrap(b"moov", b"header"));

        let u1 = extract_fmp4_units(&mut pending, &init);
        assert_eq!(u1.init_segment.as_deref(), Some(init.as_slice()));
        assert!(u1.media_segments.is_empty());
        assert!(pending.is_empty());

        let moof = box_wrap(b"moof", b"traf");
        let mdat = box_wrap(b"mdat", b"payload-bytes");

        // Append moof alone first -> held in pending until mdat arrives.
        let u2 = extract_fmp4_units(&mut pending, &moof);
        assert!(u2.media_segments.is_empty());
        assert_eq!(pending.len(), moof.len());

        // Append half of mdat -> still held in pending.
        let half = mdat.len() / 2;
        let u3 = extract_fmp4_units(&mut pending, &mdat[..half]);
        assert!(u3.media_segments.is_empty());

        // Append rest of mdat -> emits complete [moof + mdat].
        let u4 = extract_fmp4_units(&mut pending, &mdat[half..]);
        assert_eq!(u4.media_segments.len(), 1);
        let mut expected = moof;
        expected.extend_from_slice(&mdat);
        assert_eq!(u4.media_segments[0], expected);
        assert!(pending.is_empty());
    }

    #[test]
    fn webm_framer_patches_finite_segment_size_and_splits_clusters() {
        // EBML header (size 1) + Segment (finite size 4) + Info(2 bytes)
        let init = vec![
            0x1A, 0x45, 0xDF, 0xA3, 0x81, 0x00, // EBML
            0x18, 0x53, 0x80, 0x67, 0x82, 0xAA, 0xBB, // Segment (finite size 2)
        ];
        let mut pending = Vec::new();
        let u1 = extract_webm_units(&mut pending, &init);
        let patched = u1.init_segment.expect("init extracted");
        // Segment size should now be unknown (8-byte VINT 0x01FF..FF).
        assert_eq!(&patched[6..18], &[0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);

        // Cluster split across two appends.
        let cluster = vec![0x1F, 0x43, 0xB6, 0x75, 0x84, 0xE7, 0x81, 0x00, 0x00];
        let u2 = extract_webm_units(&mut pending, &cluster[..6]);
        assert!(u2.media_segments.is_empty());
        let u3 = extract_webm_units(&mut pending, &cluster[6..]);
        assert_eq!(u3.media_segments, vec![cluster]);
    }

    #[test]
    fn playback_clock_advances_seeks_and_ends() {
        let mut player = MseMediaPlayer::default();
        player.set_duration(2.0);
        player.set_media_source_ended(true);
        let t0 = Instant::now();
        player.play(t0);
        assert!(player.is_active());

        let u1 = player.advance(t0 + Duration::from_millis(200));
        assert!((u1.current_time - 0.2).abs() < 0.01);
        assert!(!u1.newly_ended);

        player.seek(1.9, t0 + Duration::from_millis(200));
        let u2 = player.advance(t0 + Duration::from_millis(400));
        assert_eq!(u2.current_time, 2.0);
        assert!(u2.newly_ended);
        assert!(!player.is_active());
    }

    #[cfg(feature = "media-ffmpeg")]
    #[test]
    fn ffmpeg_decodes_and_resamples_audio_in_memory_to_stereo_48khz() {
        // Minimal 44.1 kHz mono i16 WAV containing 0.1s of a 440 Hz sine wave.
        let sample_rate: u32 = 44_100;
        let num_samples: u32 = 4_410;
        let data_bytes: u32 = num_samples * 2;
        let mut wav = Vec::with_capacity(44 + data_bytes as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        for i in 0..num_samples {
            let t = i as f32 / sample_rate as f32;
            let s = ((2.0 * std::f32::consts::PI * 440.0 * t).sin() * 16_000.0) as i16;
            wav.extend_from_slice(&s.to_le_bytes());
        }

        let chunks = decode_audio_from_memory(wav, 0.0).expect("in-memory audio decode succeeds");
        assert!(!chunks.is_empty());
        assert_eq!(chunks[0].sample_rate, AUDIO_OUT_RATE);
        assert_eq!(chunks[0].channels, 2);
        let total_frames: usize = chunks.iter().map(|c| c.samples.len() / 2).sum();
        // ~0.1s resampled to 48 kHz -> ~4800 stereo frames.
        assert!(total_frames >= 4500 && total_frames <= 5000, "got {total_frames}");
        let peak = chunks
            .iter()
            .flat_map(|c| c.samples.iter().copied())
            .fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(peak > 0.3 && peak < 0.7, "expected ~0.49 peak, got {peak}");
    }
}
