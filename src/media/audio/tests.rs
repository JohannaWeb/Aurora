use super::*;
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

#[test]
fn audio_queue_renders_stereo_volume_mute_and_master_clock() {
    let mut q = AudioQueue {
        playing: true,
        volume: 0.5,
        ..Default::default()
    };
    q.push_chunks(vec![make_chunk(1.0, 4800, 0.8, -0.4)]); // 0.1s at 48kHz

    let t0 = Instant::now();
    let mut buf = vec![0.0f32; 960 * 2]; // 20ms stereo @ 48kHz
    assert!(q.render_f32(&mut buf, 48_000, 2, t0));
    assert!((buf[0] - 0.4).abs() < 1e-4);
    assert!((buf[1] + 0.2).abs() < 1e-4);

    // Master clock should be ~1.02s right after rendering 20ms starting at 1.0s.
    let clk = q.master_clock(t0).expect("clock active");
    assert!((clk - 1.02).abs() < 0.002, "got {clk}");

    // Muted outputs silence while still advancing the clock.
    q.muted = true;
    assert!(q.render_f32(&mut buf, 48_000, 2, t0 + Duration::from_millis(20)));
    assert!(buf.iter().all(|&s| s == 0.0));
    let clk2 = q.master_clock(t0 + Duration::from_millis(20)).unwrap();
    assert!((clk2 - 1.04).abs() < 0.002, "got {clk2}");
}

#[test]
fn audio_queue_seeks_and_scales_playback_rate() {
    let mut q = AudioQueue {
        playing: true,
        playback_rate: 2.0,
        ..Default::default()
    };
    let chunks = vec![
        make_chunk(0.0, 48_000, 0.2, 0.2),
        make_chunk(1.0, 48_000, 0.6, 0.6),
    ];
    q.push_chunks(chunks.clone());
    let epoch = q.seek(1.25);
    assert_eq!(q.decoded_end_secs(), None, "a seek drops queued audio");
    q.push_decoded(epoch - 1, chunks.clone());
    assert_eq!(q.decoded_end_secs(), None, "output from before the seek");
    q.push_decoded(epoch, chunks);

    let t0 = Instant::now();
    let mut buf = vec![0.0f32; 4800 * 2]; // 0.1s device time -> 0.2s media time at 2x
    assert!(q.render_f32(&mut buf, 48_000, 2, t0));
    assert!((buf[0] - 0.6).abs() < 1e-4);
    let clk = q.master_clock(t0).unwrap();
    assert!((clk - 1.45).abs() < 0.01, "got {clk}");
}
