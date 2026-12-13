use super::*;
use crate::media::coded_frame::{CodecConfig, CodecId};

fn dummy_config() -> Arc<CodecConfig> {
    Arc::new(CodecConfig {
        codec_id: CodecId::Vp9,
        extradata: Vec::new(),
        width: 640,
        height: 360,
        sample_rate: 0,
        channels: 0,
        timescale: 1_000_000,
    })
}

fn frame(pts_ms: i64, dur_ms: i64, key: bool, tag: u8) -> CodedFrame {
    CodedFrame {
        pts_us: pts_ms * 1000,
        dts_us: pts_ms * 1000,
        duration_us: dur_ms * 1000,
        is_keyframe: key,
        data: vec![tag; 16],
        codec_config: dummy_config(),
    }
}

#[test]
fn coded_frame_removal_drops_dependant_non_keyframes_up_to_next_rap() {
    let info = TrackInfo {
        id: 1,
        track_type: TrackType::Video,
        codec_config: dummy_config(),
        default_duration_us: 100_000,
        language: String::new(),
    };
    let demux = TrackBufferDemuxer::new(&info);
    // GOP 1: key@0ms, P@100ms, P@200ms. GOP 2: key@300ms, P@400ms.
    demux.add_coded_frame(frame(0, 100, true, 1));
    demux.add_coded_frame(frame(100, 100, false, 2));
    demux.add_coded_frame(frame(200, 100, false, 3));
    demux.add_coded_frame(frame(300, 100, true, 4));
    demux.add_coded_frame(frame(400, 100, false, 5));

    // Removing [100ms, 150ms) MUST remove P@100ms AND dependant P@200ms,
    // stopping right at key@300ms!
    let removed = demux.remove_coded_frames_and_dependants_in_range(100_000, 150_000);
    assert_eq!(removed, vec![100_000, 200_000]);
    assert_eq!(demux.frame_count(), 3);
    assert_eq!(
        demux.track_buffer_ranges().as_slice(),
        &[(0, 100_000), (300_000, 500_000)]
    );
}

#[test]
fn bframe_pyramid_does_not_deadlock_demuxer() {
    let info = TrackInfo {
        id: 1,
        track_type: TrackType::Video,
        codec_config: dummy_config(),
        default_duration_us: 33_333,
        language: String::new(),
    };
    let demux = TrackBufferDemuxer::new(&info);
    // 4-frame B-frame / AV1 ARF pyramid: monotonic DTS, PTS jumps +133ms (> 2 * 33ms).
    let samples = [
        (0, 0, true, 1),
        (33_333, 133_332, false, 2),
        (66_666, 66_666, false, 3),
        (99_999, 33_333, false, 4),
        (133_332, 99_999, false, 5),
    ];
    for (dts_us, pts_us, is_keyframe, tag) in samples {
        demux.add_coded_frame(CodedFrame {
            pts_us,
            dts_us,
            duration_us: 33_333,
            is_keyframe,
            data: vec![tag; 8],
            codec_config: dummy_config(),
        });
    }

    let mut tags = Vec::new();
    for _ in 0..samples.len() {
        let f = demux
            .get_next_sample()
            .expect("B-frame pyramid must not stall");
        tags.push(f.data[0]);
    }
    assert_eq!(tags, vec![1, 2, 3, 4, 5]);
}

#[test]
fn gap_recovery_bridges_unbuffered_hole() {
    let info = TrackInfo {
        id: 1,
        track_type: TrackType::Video,
        codec_config: dummy_config(),
        default_duration_us: 33_333,
        language: String::new(),
    };
    let demux = TrackBufferDemuxer::new(&info);
    demux.add_coded_frame(frame(0, 33, true, 1));
    // 1-second unbuffered hole, then a new GOP starting at 1000ms.
    demux.add_coded_frame(frame(1000, 33, true, 2));

    let f0 = demux.get_next_sample().unwrap();
    assert_eq!(f0.data[0], 1);
    // Demuxer pauses at the 1s hole until playback reaches 1.0s, then bridges cleanly.
    demux.bridge_gap_if_reached(1_000_000);
    let f1 = demux.get_next_sample().unwrap();
    assert_eq!(f1.data[0], 2);
}

#[test]
fn batch_eviction_matches_single_frame_eviction_on_ranges_cursor_and_bytes() {
    let info = TrackInfo {
        id: 1,
        track_type: TrackType::Video,
        codec_config: dummy_config(),
        default_duration_us: 100_000,
        language: String::new(),
    };
    let batch = TrackBufferDemuxer::new(&info);
    let single = TrackBufferDemuxer::new(&info);
    for i in 0..100i64 {
        let f = frame(i * 100, 100, i % 10 == 0, (i % 251) as u8);
        batch.add_coded_frame(f.clone());
        single.add_coded_frame(f);
    }
    // Advance decoder read cursor to frame 40 (pts = 4_000ms).
    for _ in 0..40 {
        let _ = batch.get_next_sample().unwrap();
        let _ = single.get_next_sample().unwrap();
    }
    let current_time_us = 4_000_000;

    // Front eviction: 15 earliest evictable frames.
    let batch_front = batch.evict_earliest_batch(15, current_time_us);
    let mut single_front = 0;
    for _ in 0..15 {
        assert!(
            single
                .earliest_evictable_frame_ts(current_time_us)
                .is_some()
        );
        single_front += single.take_earliest_frame();
    }
    assert_eq!(batch_front, single_front);
    assert_eq!(batch.total_bytes(), single.total_bytes());
    assert_eq!(batch.frame_count(), single.frame_count());
    assert_eq!(
        batch.track_buffer_ranges().as_slice(),
        single.track_buffer_ranges().as_slice()
    );

    // Back eviction: 20 latest evictable frames.
    let (batch_back, batch_dts) = batch.evict_latest_batch(20, current_time_us);
    let mut single_back = 0;
    let mut single_dts = Vec::new();
    for _ in 0..20 {
        assert!(single.latest_evictable_frame_ts(current_time_us).is_some());
        let (b, dts) = single.take_latest_frame();
        single_back += b;
        single_dts.push(dts.unwrap());
    }
    assert_eq!(batch_back, single_back);
    assert_eq!(batch_dts, single_dts);
    assert_eq!(batch.total_bytes(), single.total_bytes());
    assert_eq!(batch.frame_count(), single.frame_count());
    assert_eq!(
        batch.track_buffer_ranges().as_slice(),
        single.track_buffer_ranges().as_slice()
    );

    // Next sample from read cursor must be identical in both demuxers.
    let next_batch = batch.get_next_sample().unwrap();
    let next_single = single.get_next_sample().unwrap();
    assert_eq!(next_batch.pts_us, next_single.pts_us);
    assert_eq!(next_batch.data, next_single.data);
}
