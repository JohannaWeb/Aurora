use super::*;
use std::time::Duration;

#[test]
fn mse_player_clock_advances_and_reaches_ended() {
    let mut player = MseMediaPlayer::default();
    player.set_duration(2.0);
    player.set_media_source_ended(true);

    let t0 = Instant::now();
    player.play(t0);
    assert!(player.is_active());

    let u1 = player.advance(t0 + Duration::from_millis(200));
    assert!((u1.current_time - 0.2).abs() < 1e-3);
    assert!(!u1.newly_ended);

    // Advance in 200ms steps up to 2.0s.
    let mut t = t0 + Duration::from_millis(200);
    let mut ended = false;
    for _ in 0..12 {
        t += Duration::from_millis(200);
        let u = player.advance(t);
        if u.newly_ended {
            ended = true;
            assert!((u.current_time - 2.0).abs() < 1e-3);
            break;
        }
    }
    assert!(ended, "player should fire ended when reaching duration");
    assert!(!player.is_active());
}

#[cfg(feature = "media-ffmpeg")]
#[test]
fn mse_player_decodes_real_webm_via_direct_packet_pipeline() {
    let webm = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/media/two-frames.webm"
    ))
    .expect("read two-frames.webm");

    let mut player = MseMediaPlayer::default();
    player
        .add_source_buffer(1, r#"video/webm; codecs="vp8""#)
        .expect("addSourceBuffer");
    let res = player.append_and_parse(1, &webm);
    assert!(
        res.append_error.is_none(),
        "unexpected append error: {:?}",
        res.append_error
    );
    assert!(res.init_segment_received);
    assert!(res.has_buffered_frames);
    let ranges = player.buffered_ranges(1);
    assert_eq!(ranges.len(), 1);
    assert!(ranges[0].1 > ranges[0].0);

    // Wait up to 2 seconds for the background VideoProducer to decode the first VP8 frame.
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut got_frame = None;
    while Instant::now() < deadline {
        let u = player.advance(Instant::now());
        if let Some(frame) = u.frame {
            got_frame = Some(frame);
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let frame = got_frame.expect("VideoProducer should decode VP8 frame from TrackBuffer");
    assert!(frame.width > 0 && frame.height > 0);
    assert!(
        matches!(frame.pixels, VideoFramePixels::Yuv420p { .. }),
        "VP8 frame should bypass CPU swscale and stay planar YUV420P"
    );
    let rgba = frame.to_rgba8_blob();
    assert_eq!(
        rgba.as_ref().len(),
        (frame.width as usize) * (frame.height as usize) * 4
    );
}

#[test]
fn yuv420p_to_rgba8_converts_limited_and_full_range_accurately() {
    // 2x2 limited-range BT.709 neutral white (Y=235, U=128, V=128) -> (255, 255, 255, 255)
    let white = VideoFramePixels::Yuv420p {
        y: vec![235u8; 4].into(),
        u: vec![128u8; 1].into(),
        v: vec![128u8; 1].into(),
        color_space: YuvColorSpace::Bt709,
        full_range: false,
    };
    let rgba = white.to_rgba8_blob(2, 2);
    assert_eq!(rgba.as_ref().len(), 16);
    for px in rgba.as_ref().as_chunks::<4>().0 {
        assert!(
            px[0] >= 253 && px[1] >= 253 && px[2] >= 253 && px[3] == 255,
            "got {px:?}"
        );
    }

    // 2x2 full-range BT.601 black (Y=0, U=128, V=128) -> (0, 0, 0, 255)
    let black = VideoFramePixels::Yuv420p {
        y: vec![0u8; 4].into(),
        u: vec![128u8; 1].into(),
        v: vec![128u8; 1].into(),
        color_space: YuvColorSpace::Bt601,
        full_range: true,
    };
    let rgba_b = black.to_rgba8_blob(2, 2);
    for px in rgba_b.as_ref().as_chunks::<4>().0 {
        assert!(
            px[0] <= 2 && px[1] <= 2 && px[2] <= 2 && px[3] == 255,
            "got {px:?}"
        );
    }
}

#[test]
fn mse_player_signals_waiting_on_buffer_starvation_and_resumes_when_refilled() {
    let mut player = MseMediaPlayer::default();
    player.set_duration(10.0);
    player
        .add_source_buffer(1, r#"video/webm; codecs="vp8""#)
        .unwrap();
    let webm = include_bytes!("../../../tests/media/two-frames.webm");
    let res = player.append_and_parse(1, webm);
    assert!(res.append_error.is_none());

    let mut t = Instant::now();
    player.play(t);
    // Play past the 2-second buffered range while MediaSource is still open.
    let mut states = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while states.last() != Some(&ReadyState::CurrentData) && Instant::now() < deadline {
        t += Duration::from_millis(100);
        let u = player.advance(t);
        assert!(!u.newly_ended);
        states.extend(u.ready_state.filter(|&state| state > ReadyState::Metadata));
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        states,
        [ReadyState::FutureData, ReadyState::CurrentData],
        "playback starts, then waits at the end of the open buffer"
    );
    assert!((player.current_time - 2.0).abs() < 1e-3);

    // Appending more data at timestampOffset=2.0 must let playback go on.
    player.set_sb_timestamp_offset(1, 2.0);
    let res2 = player.append_and_parse(1, webm);
    assert!(res2.append_error.is_none());
    t += Duration::from_millis(50);
    assert_eq!(player.advance(t).ready_state, Some(ReadyState::FutureData));

    // Ending the stream and advancing to end must finish cleanly.
    player.set_media_source_ended(true);
    player.set_duration(player.current_time);
    let u_end = player.advance(t + Duration::from_millis(50));
    assert!(u_end.newly_ended);
}
