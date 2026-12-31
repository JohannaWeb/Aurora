use super::*;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn make_chunk(pts: f64, frames: usize, left: f32, right: f32) -> DecodedAudioChunk {
    let mut samples = Vec::with_capacity(frames * 2);
    for _ in 0..frames {
        samples.push(left);
        samples.push(right);
    }
    DecodedAudioChunk {
        pts_secs: pts,
        sample_rate: 48_000,
        channels: 2,
        samples,
    }
}

/// A card that asks for 20 ms at a time.
struct Card {
    queue: Arc<Mutex<AudioQueue>>,
    speaker: Speaker,
    now: Instant,
}

const PERIOD: Duration = Duration::from_millis(20);

impl Card {
    fn new(queue: AudioQueue, chunks: Vec<DecodedAudioChunk>) -> Self {
        let queue = Arc::new(Mutex::new(queue));
        queue.lock().unwrap().push_chunks(chunks);
        Self {
            speaker: Speaker::new(Arc::clone(&queue), 48_000, 2),
            queue,
            now: Instant::now(),
        }
    }

    /// The left channel of the next buffer.
    fn play(&mut self) -> Vec<f32> {
        let mut out = vec![0.0; 960 * 2];
        self.speaker.fill(&mut out, self.now, Duration::ZERO);
        self.now += PERIOD;
        out.chunks(2).map(|frame| frame[0]).collect()
    }

    fn clock(&self) -> Option<f64> {
        self.queue.lock().unwrap().master_clock(self.now)
    }
}

fn playing() -> AudioQueue {
    AudioQueue {
        playing: true,
        ..Default::default()
    }
}

/// Steps of more than this are heard as clicks.
fn largest_step(sound: &[f32]) -> f32 {
    sound
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max)
}

#[test]
fn volume_and_mute_apply_and_the_clock_goes_on() {
    let queue = AudioQueue {
        volume: 0.5,
        ..playing()
    };
    let mut card = Card::new(queue, vec![make_chunk(1.0, 48_000, 0.8, -0.4)]);
    let mut out = vec![0.0; 960 * 2];
    card.speaker.fill(&mut out, card.now, Duration::ZERO);
    assert_eq!(out[1918..], [0.4, -0.2]);
    card.now += PERIOD;
    assert!((card.clock().unwrap() - 1.02).abs() < 0.001);

    card.queue.lock().unwrap().muted = true;
    assert_eq!(card.play()[959], 0.0);
    assert!((card.clock().unwrap() - 1.04).abs() < 0.001);
}

#[test]
fn the_clock_says_what_is_heard_now() {
    let mut card = Card::new(playing(), vec![make_chunk(1.0, 4800, 0.5, 0.5)]);
    let delay = Duration::from_millis(30);
    let mut out = [0.0; 960 * 2];
    card.speaker.fill(&mut out, card.now, delay);
    let queue = card.queue.lock().unwrap();
    let clock = |ms| queue.master_clock(card.now + Duration::from_millis(ms));
    assert!((clock(0).unwrap() - 0.97).abs() < 0.001);
    assert!((clock(40).unwrap() - 1.01).abs() < 0.001);
    // No further than the card has sound, and not for long without it.
    assert!((clock(200).unwrap() - 1.02).abs() < 0.001);
    assert_eq!(clock(300), None);
}

#[test]
fn a_seek_drops_old_sound_and_the_playback_rate_scales_time() {
    let chunks = vec![
        make_chunk(0.0, 48_000, 0.2, 0.2),
        make_chunk(1.0, 48_000, 0.6, 0.6),
    ];
    let queue = AudioQueue {
        playback_rate: 2.0,
        ..playing()
    };
    let mut card = Card::new(queue, chunks.clone());
    card.play();
    {
        let mut q = card.queue.lock().unwrap();
        let epoch = q.seek(1.25);
        assert_eq!(q.decoded_end_secs(), None, "a seek drops queued audio");
        q.push_decoded(epoch - 1, chunks.clone());
        assert_eq!(q.decoded_end_secs(), None, "output from before the seek");
        q.push_decoded(epoch, chunks);
    }
    let out = card.play();
    assert_eq!(out[959], 0.6);
    assert!(largest_step(&out) < 0.01, "{}", largest_step(&out));
    // 5 of the 20 ms were for the old sound.
    let clock = card.clock().unwrap();
    assert!((clock - 1.28).abs() < 0.001, "got {clock}");
}

#[test]
fn sound_goes_on_while_another_thread_has_the_queue() {
    let mut card = Card::new(playing(), vec![make_chunk(0.0, 48_000, 0.5, 0.5)]);
    card.play();
    let queue = Arc::clone(&card.queue);
    {
        let _busy = queue.lock().unwrap();
        for _ in 0..2 {
            let out = card.play();
            assert!(out[..700].iter().all(|&it| it == 0.5));
        }
        // Then it has none left, and fades out.
        assert_eq!(card.play()[959], 0.0);
    }
    assert_eq!(card.play()[959], 0.5);
}

#[test]
fn sound_comes_and_goes_without_a_click() {
    let mut card = Card::new(playing(), vec![make_chunk(0.0, 9_600, 0.8, 0.8)]);
    let mut sound = card.play();
    let set = |card: &Card, playing| card.queue.lock().unwrap().playing = playing;
    set(&card, false);
    sound.extend(card.play());
    assert_eq!(sound[960 + 240..], [0.0; 720], "paused");
    set(&card, true);
    sound.extend(card.play());
    assert_eq!(sound.last(), Some(&0.8), "goes on");
    card.queue.lock().unwrap().volume = 0.25;
    for _ in 0..10 {
        sound.extend(card.play());
    }
    assert!(sound.contains(&0.2));
    assert_eq!(sound.last(), Some(&0.0), "ran out");
    let step = largest_step(&sound);
    assert!(step < 0.01, "a step of {step}");
}

/// Every sample of a pure tone follows from the two before it. Where that does
/// not hold there is a click.
#[test]
fn a_tone_has_no_clicks_at_any_device_rate() {
    let tone = |at: f64| (std::f64::consts::TAU * 440.0 * at).sin() as f32;
    for device_rate in [44_100, 48_000, 96_000] {
        let chunks = (0..50)
            .map(|packet| DecodedAudioChunk {
                pts_secs: f64::from(packet) * 0.02,
                sample_rate: 48_000,
                channels: 2,
                samples: (0..960)
                    .map(|i| tone(f64::from(packet * 960 + i) / 48_000.0))
                    .flat_map(|sample| [sample, sample])
                    .collect(),
            })
            .collect();
        let queue = Card::new(playing(), chunks).queue;
        let mut speaker = Speaker::new(queue, device_rate, 2);
        let mut out = vec![0.0f32; device_rate as usize / 10 * 9 * 2];
        for period in out.chunks_mut(512 * 2) {
            speaker.fill(period, Instant::now(), Duration::ZERO);
        }
        // After it has faded in.
        let worst = (1_000..out.len() / 2)
            .map(|i| (out[i * 2] - tone(i as f64 / f64::from(device_rate))).abs())
            .fold(0.0, f32::max);
        assert!(worst < 0.002, "off by {worst} at {device_rate} Hz");
    }
}
