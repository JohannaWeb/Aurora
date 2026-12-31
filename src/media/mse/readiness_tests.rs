//! Playback from separate audio and video source buffers, one second per
//! segment, with real decoders.

use super::*;
use crate::media::audio::Speaker;
use std::time::Duration;

const VIDEO: &[u8] = include_bytes!("../../../tests/media/segmented-video.webm");
const AUDIO: &[u8] = include_bytes!("../../../tests/media/segmented-audio.webm");
const VIDEO_SB: u32 = 1;
const AUDIO_SB: u32 = 2;

/// Split a fixture into its init segment and its clusters.
fn segments(webm: &[u8]) -> Vec<&[u8]> {
    const CLUSTER_ID: [u8; 4] = [0x1f, 0x43, 0xb6, 0x75];
    let mut starts = vec![0];
    starts.extend((0..webm.len()).filter(|&at| webm[at..].starts_with(&CLUSTER_ID)));
    starts.push(webm.len());
    starts.windows(2).map(|w| &webm[w[0]..w[1]]).collect()
}

struct Playback {
    player: MseMediaPlayer,
    now: Instant,
    /// Ready states reported, except for waiting on the first decode.
    states: Vec<ReadyState>,
    frames: Vec<f64>,
    seeks_completed: usize,
}

impl Playback {
    fn new() -> Self {
        let mut player = MseMediaPlayer::default();
        player.attach_media_source(false);
        Self {
            player,
            now: Instant::now(),
            states: Vec::new(),
            frames: Vec::new(),
            seeks_completed: 0,
        }
    }

    /// Both source buffers with their init segments.
    fn with_audio_and_video() -> Self {
        let mut playback = Self::new();
        playback.add(VIDEO_SB, r#"video/webm; codecs="vp8""#);
        playback.add(AUDIO_SB, r#"audio/webm; codecs="opus""#);
        playback.append(VIDEO_SB, VIDEO, 0..1);
        playback.append(AUDIO_SB, AUDIO, 0..1);
        playback
    }

    fn add(&mut self, sb_id: u32, mime: &str) {
        self.player.add_source_buffer(sb_id, mime).unwrap();
    }

    /// Append segments of `webm`: 0 is the init segment, `n` is second `n - 1`.
    fn append(&mut self, sb_id: u32, webm: &[u8], range: std::ops::Range<usize>) {
        for segment in &segments(webm)[range] {
            let result = self.player.append_and_parse(sb_id, segment);
            assert_eq!(result.append_error, None);
        }
    }

    fn advance(&mut self, by: Duration) {
        self.now += by;
        let update = self.player.advance(self.now);
        let state = update.ready_state;
        self.states
            .extend(state.filter(|&state| state > ReadyState::Metadata));
        self.frames.extend(update.frame.map(|frame| frame.pts_secs));
        self.seeks_completed += usize::from(update.seek_completed);
    }

    /// Let decoders finish without media time passing.
    fn settle(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.player.is_active() && Instant::now() < deadline {
            let playing = std::mem::replace(&mut self.player.playing, false);
            self.advance(Duration::ZERO);
            self.player.playing = playing;
            if playing && !self.player.has_pending_decode() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Play for `secs` of media time, much faster than real time: give the
    /// decoder the time it would have had.
    fn run(&mut self, secs: f64) {
        for _ in 0..(secs * 50.0).round() as u32 {
            self.advance(Duration::from_millis(20));
            let deadline = Instant::now() + Duration::from_secs(5);
            while !self.player.audio_reaches(self.position() + 0.2) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn position(&self) -> f64 {
        self.player.current_time
    }

    fn state(&self) -> ReadyState {
        self.player.ready_state
    }
}

#[test]
fn readiness_follows_the_track_that_runs_out_first() {
    let mut p = Playback::with_audio_and_video();
    p.append(VIDEO_SB, VIDEO, 1..5);
    p.append(AUDIO_SB, AUDIO, 1..3);
    p.settle();
    assert_eq!(p.state(), ReadyState::FutureData);
    assert_eq!(p.frames, [0.0]);
    p.states.clear();

    // Video goes on arriving while audio is delayed.
    p.player.play(p.now);
    p.run(1.0);
    p.append(VIDEO_SB, VIDEO, 5..7);
    p.run(2.0);
    assert!((p.position() - 2.0).abs() < 0.05, "at {}", p.position());
    assert_eq!(p.state(), ReadyState::CurrentData);

    p.append(AUDIO_SB, AUDIO, 3..8);
    p.settle();
    p.run(1.0);
    assert!(p.position() > 2.8, "at {}", p.position());
    assert_eq!(p.state(), ReadyState::FutureData);
    assert_eq!(
        p.states[..2],
        [ReadyState::CurrentData, ReadyState::FutureData]
    );
}

#[test]
fn clock_stops_at_a_hole_and_a_seek_gets_past_it() {
    let mut p = Playback::new();
    p.add(VIDEO_SB, r#"video/webm; codecs="vp8""#);
    p.append(VIDEO_SB, VIDEO, 0..3);
    p.player.set_sb_timestamp_offset(VIDEO_SB, 10.0);
    p.append(VIDEO_SB, VIDEO, 1..3);
    p.settle();
    p.player.play(p.now);
    p.run(3.0);
    assert!((p.position() - 2.0).abs() < 1e-3, "at {}", p.position());
    assert_eq!(p.state(), ReadyState::CurrentData);

    p.frames.clear();
    p.player.seek(10.5, p.now);
    p.settle();
    assert_eq!((p.seeks_completed, p.state()), (1, ReadyState::FutureData));
    assert_eq!(p.frames, [10.5]);
}

#[test]
fn end_of_stream_does_not_skip_an_unbuffered_gap() {
    let mut p = Playback::new();
    p.add(VIDEO_SB, r#"video/webm; codecs="vp8""#);
    p.append(VIDEO_SB, VIDEO, 0..3);
    p.player.set_sb_timestamp_offset(VIDEO_SB, 2.75);
    p.append(VIDEO_SB, VIDEO, 1..3);
    p.player.set_duration(4.75);
    p.player.set_media_source_ended(true);
    p.settle();
    p.player.play(p.now);
    p.run(1.0);

    // At 16x, this tick would pass the end of the stream if the clock
    // ignored the hole between 2s and 2.75s.
    p.player.set_playback_rate(16.0, p.now);
    p.advance(Duration::from_millis(250));
    assert!(!p.player.ended);
    assert!((p.position() - 2.0).abs() < 1e-3, "at {}", p.position());
    assert_eq!(p.state(), ReadyState::CurrentData);

    p.player.seek(3.0, p.now);
    p.settle();
    p.run(0.25);
    assert!(p.player.ended);
    assert_eq!(p.position(), 4.75);
}

#[test]
fn clock_does_not_run_without_media() {
    let mut p = Playback::with_audio_and_video();
    p.player.set_duration(60.0);
    p.player.play(p.now);
    p.run(1.0);
    assert_eq!(p.position(), 0.0);
    // Video alone is not enough once there is an audio track.
    p.append(VIDEO_SB, VIDEO, 1..7);
    p.run(1.0);
    assert_eq!((p.position(), p.state()), (0.0, ReadyState::Metadata));
}

#[test]
fn seek_waits_for_media_at_its_target() {
    let mut p = Playback::with_audio_and_video();
    p.append(VIDEO_SB, VIDEO, 1..3);
    p.append(AUDIO_SB, AUDIO, 1..3);
    p.settle();
    p.frames.clear();

    p.player.seek(4.5, p.now);
    p.settle();
    p.append(VIDEO_SB, VIDEO, 5..7);
    p.settle();
    assert_eq!((p.seeks_completed, p.state()), (0, ReadyState::Metadata));
    p.append(AUDIO_SB, AUDIO, 5..8);
    p.settle();
    assert_eq!((p.seeks_completed, p.state()), (1, ReadyState::FutureData));
    assert_eq!(p.frames, [4.5]);
    assert!(!p.player.is_active(), "a settled, paused player goes idle");
}

#[test]
fn seeking_back_plays_the_audio_of_the_new_position() {
    let mut p = Playback::with_audio_and_video();
    p.append(VIDEO_SB, VIDEO, 1..7);
    p.append(AUDIO_SB, AUDIO, 1..8);
    p.player.seek(4.0, p.now);
    p.settle();
    p.player.seek(1.0, p.now);
    p.settle();
    assert_eq!(p.frames, [4.0, 1.0]);
    p.player.audio_sink.set_playing(true);
    let mut speaker = Speaker::new(p.player.audio_sink.queue_handle(), 48_000, 2);
    let now = Instant::now();
    speaker.fill(&mut [0.0; 2], now, Duration::ZERO);
    let clock = p.player.audio_sink.master_clock(now).unwrap();
    assert!((clock - 1.0).abs() < 0.001, "audio plays from {clock}");
}

#[test]
fn replaced_source_buffer_decodes_only_its_own_media() {
    let mut p = Playback::with_audio_and_video();
    p.append(VIDEO_SB, VIDEO, 1..3);
    p.append(AUDIO_SB, AUDIO, 1..8);
    p.settle();
    let (decoded, _) = p.player.quality_counts();
    assert!(decoded > 0);

    p.player.remove_source_buffer(VIDEO_SB);
    assert!(p.player.current_frame().is_none());
    p.frames.clear();
    p.add(3, r#"video/webm; codecs="vp8""#);
    p.append(3, VIDEO, 0..1);
    p.append(3, VIDEO, 5..7);
    p.settle();
    assert_eq!(p.frames, [] as [f64; 0], "0 is not in the new buffer");
    p.player.seek(4.0, p.now);
    p.settle();
    assert_eq!(p.frames, [4.0]);
    assert_eq!(p.state(), ReadyState::FutureData);
    assert!(p.player.quality_counts().0 > decoded, "counts carry over");
}

#[test]
fn audio_keeps_decoding_without_an_output_device() {
    let mut p = Playback::with_audio_and_video();
    p.append(VIDEO_SB, VIDEO, 1..7);
    p.append(AUDIO_SB, AUDIO, 1..8);
    p.settle();
    p.states.clear();
    p.player.play(p.now);
    p.run(4.0);
    assert!(p.position() > 3.8, "at {}", p.position());
    assert!(
        !p.states.contains(&ReadyState::CurrentData),
        "{:?}",
        p.states
    );
    let decoded = p.player.audio_sink.decoded_end_secs().unwrap();
    assert!(decoded > p.position(), "decoded up to {decoded}");
}

#[test]
fn seeking_to_the_end_shows_the_last_frame() {
    let mut p = Playback::with_audio_and_video();
    p.append(VIDEO_SB, VIDEO, 1..5);
    p.append(AUDIO_SB, AUDIO, 1..8);
    p.player.set_media_source_ended(true);
    p.player.set_duration(6.0);
    p.settle();
    p.frames.clear();
    // Video ends at 4, two seconds before audio.
    p.player.seek(6.0, p.now);
    p.settle();
    assert_eq!((p.seeks_completed, p.state()), (1, ReadyState::EnoughData));
    assert_eq!(p.frames, [3.9]);
}

#[test]
fn a_playing_video_needs_no_attention_until_its_next_frame() {
    let mut p = Playback::new();
    p.add(VIDEO_SB, r#"video/webm; codecs="vp8""#);
    p.append(VIDEO_SB, VIDEO, 0..3);
    p.settle();
    p.advance(Duration::ZERO);
    assert_eq!(p.player.next_advance(p.now), None);

    p.player.play(p.now);
    p.frames.clear();
    let mut late = Vec::new();
    let mut wakeups = 0;
    while p.position() < 0.5 {
        let wait = p.player.next_advance(p.now).unwrap() - p.now;
        assert!(!wait.is_zero(), "at {}", p.position());
        std::thread::sleep(wait);
        let shown = p.frames.len();
        p.advance(wait);
        wakeups += 1;
        late.extend(p.frames[shown..].iter().map(|pts| p.position() - pts));
    }
    assert!(p.frames.len() > 4, "{:?}", p.frames);
    assert!(late.iter().all(|by| by.abs() < 0.005), "{late:?}");
    // At most one every 16 ms, and one for each frame.
    assert!(wakeups <= 34 + p.frames.len(), "{wakeups} wakeups");
}
