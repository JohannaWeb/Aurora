use super::{AudioProducer, AudioSeek, VideoProducer};
use crate::media::audio::AudioQueue;
use crate::media::coded_frame::{CodecConfig, CodecId, TrackInfo, TrackType};
use crate::media::track_buffer::TrackBufferDemuxer;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn test_track_info(track_type: TrackType, codec_id: CodecId) -> TrackInfo {
    TrackInfo {
        id: 1,
        track_type,
        codec_config: Arc::new(CodecConfig {
            codec_id,
            extradata: Vec::new(),
            width: 16,
            height: 16,
            sample_rate: 48_000,
            channels: 2,
            timescale: 1_000_000,
        }),
        default_duration_us: 33_333,
        language: String::new(),
    }
}

#[cfg(feature = "media-ffmpeg")]
#[test]
fn copy_plane_handles_padded_odd_and_negative_strides() {
    use super::video_decoder::copy_plane;

    // 5x3 odd dimensions with stride = 8 (3 padding bytes per row).
    let padded: Vec<u8> = vec![
        1, 2, 3, 4, 5, 99, 99, 99, // row 0
        6, 7, 8, 9, 10, 88, 88, 88, // row 1
        11, 12, 13, 14, 15, 77, 77, 77, // row 2
    ];
    let expected: Vec<u8> = (1..=15).collect();

    // SAFETY: `padded` has 3 rows of stride 8 >= width 5.
    let copied = unsafe { copy_plane(padded.as_ptr(), 8, 5, 3) }.expect("positive padded stride");
    assert_eq!(copied, expected);

    // FFmpeg negative linesize: pointer sits at the last row in memory, and each
    // logical row steps backwards by `stride` bytes.
    let bottom_up: Vec<u8> = vec![
        11, 12, 13, 14, 15, 77, 77, 77, // logical row 2
        6, 7, 8, 9, 10, 88, 88, 88, // logical row 1
        1, 2, 3, 4, 5, 99, 99, 99, // logical row 0 (ptr starts here)
    ];
    // SAFETY: `ptr` points at offset 16 (logical row 0); offsets 0, -8, -16 all stay in `bottom_up`.
    let neg_ptr = unsafe { bottom_up.as_ptr().add(16) };
    let flipped = unsafe { copy_plane(neg_ptr, -8, 5, 3) }.expect("negative stride");
    assert_eq!(flipped, expected);
}

#[cfg(feature = "media-ffmpeg")]
#[test]
fn copy_plane_rejects_null_zero_undersized_and_overflow() {
    use super::video_decoder::copy_plane;

    let buf = [0u8; 16];
    // SAFETY: error paths return before dereferencing `ptr`.
    unsafe {
        assert!(copy_plane(std::ptr::null(), 8, 4, 4).is_err());
        assert!(copy_plane(buf.as_ptr(), 0, 4, 4).is_err());
        assert!(copy_plane(buf.as_ptr(), 3, 4, 2).is_err());
        assert!(copy_plane(buf.as_ptr(), -3, 4, 2).is_err());
        assert!(copy_plane(buf.as_ptr(), 8, usize::MAX, 2).is_err());
        assert_eq!(
            copy_plane(std::ptr::null(), 0, 0, 4).unwrap(),
            Vec::<u8>::new()
        );
    }
}

#[cfg(feature = "media-ffmpeg")]
#[test]
fn decoder_early_init_failure_cleans_up_raii_resources() {
    use super::audio_decoder::DirectAudioDecoder;
    use super::video_decoder::DirectVideoDecoder;

    // Invalid Vorbis extradata forces `avcodec_open2` failure after `OwnedCodecContext`
    // and extradata allocation; RAII Drop must clean up without leaking or crashing.
    let bad_audio = Arc::new(CodecConfig {
        codec_id: CodecId::Vorbis,
        extradata: vec![0xDE, 0xAD, 0xBE, 0xEF],
        width: 0,
        height: 0,
        sample_rate: 48_000,
        channels: 2,
        timescale: 1_000_000,
    });
    assert!(DirectAudioDecoder::open(bad_audio).is_err());

    // Zero-dimension / corrupt avcC extradata exercises video init error cleanup too.
    let bad_video = Arc::new(CodecConfig {
        codec_id: CodecId::H264,
        extradata: vec![1, 2],
        width: 0,
        height: 0,
        sample_rate: 0,
        channels: 0,
        timescale: 1_000_000,
    });
    let _ = DirectVideoDecoder::open(bad_video);
}

#[test]
fn producers_shut_down_and_join_cleanly_while_blocked_on_read() {
    let v_demuxer = TrackBufferDemuxer::new(&test_track_info(TrackType::Video, CodecId::Vp9));
    let a_demuxer = TrackBufferDemuxer::new(&test_track_info(TrackType::Audio, CodecId::Opus));
    let audio_queue = Arc::new(Mutex::new(AudioQueue::default()));

    let video = VideoProducer::spawn(v_demuxer.clone(), 0).expect("spawn video producer");
    let start = AudioSeek {
        target_us: 0,
        epoch: 0,
    };
    let audio =
        AudioProducer::spawn(a_demuxer.clone(), audio_queue, start).expect("spawn audio producer");

    // Let workers enter `demuxer.get_next_sample()` blocked wait.
    std::thread::sleep(Duration::from_millis(20));
    video.seek(0);
    audio.seek(start);
    std::thread::sleep(Duration::from_millis(10));

    // Dropping must wake blocked reads and join both workers promptly.
    let t0 = Instant::now();
    drop(video);
    drop(audio);
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "producer drop took too long: {:?}",
        t0.elapsed()
    );
}
