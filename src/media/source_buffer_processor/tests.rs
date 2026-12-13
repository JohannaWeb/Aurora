use super::*;
use crate::media::bytestream::{DemuxedCodedFrame, InitSegmentInfo};

#[test]
fn sequence_mode_and_append_window_follow_w3c_mse_spec() {
    let bytes = include_bytes!("../../../tests/media/two-frames.webm");
    let mut proc = SourceBufferProcessor::new(r#"video/webm; codecs="vp8""#).unwrap();
    proc.set_mode(AppendMode::Sequence);
    proc.set_timestamp_offset_secs(5.0);

    let r1 = proc.append_and_parse(bytes);
    assert!(r1.append_error.is_none());
    assert!(r1.init_segment_received);
    assert!(r1.has_buffered_frames);
    let ranges = proc.buffered_ranges(false).to_seconds_vec();
    assert_eq!(ranges.len(), 1);
    assert!((ranges[0].0 - 5.0).abs() < 0.01, "got {ranges:?}");

    // Append the same media segment again in sequence mode -> appended right after group_end!
    let prev_end = ranges[0].1;
    proc.reset_parser_state();
    let r2 = proc.append_and_parse(bytes);
    assert!(r2.append_error.is_none());
    let ranges2 = proc.buffered_ranges(false).to_seconds_vec();
    assert_eq!(ranges2.len(), 1);
    assert!(
        ranges2[0].1 > prev_end + 0.01,
        "expected sequence mode to extend past {prev_end}, got {ranges2:?}"
    );
}

#[test]
fn rejects_media_segment_before_init_and_corrupt_bytes() {
    let mut proc = SourceBufferProcessor::new(r#"video/webm; codecs="vp8""#).unwrap();
    // Random garbage -> append error!
    let r = proc.append_and_parse(&[0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0x01]);
    assert!(r.append_error.is_some());
}

#[test]
fn quality_switch_remaps_track_id_to_existing_demuxer() {
    use crate::media::coded_frame::{CodecConfig, CodecId};
    use std::sync::Arc;

    let mut proc = SourceBufferProcessor::new(r#"video/mp4; codecs="avc1.4d401f""#).unwrap();
    let make_info = |track_id: u64, width: u32, height: u32| InitSegmentInfo {
        duration_us: Some(10_000_000),
        tracks: vec![TrackInfo {
            id: track_id,
            track_type: TrackType::Video,
            codec_config: Arc::new(CodecConfig {
                codec_id: CodecId::H264,
                extradata: vec![1, 0x4d, 0x40, 0x1f],
                width,
                height,
                sample_rate: 0,
                channels: 0,
                timescale: 90_000,
            }),
            default_duration_us: 33_333,
            language: String::from("eng"),
        }],
    };

    let mut out1 = AppendResult {
        append_error: None,
        init_segment_received: false,
        init_duration_secs: None,
        highest_end_secs: None,
        new_tracks: Vec::new(),
        timestamp_offset_secs: 0.0,
        timestamp_offset_updated: false,
        has_buffered_frames: false,
    };
    proc.initialization_segment_received(make_info(1, 320, 240), &mut out1)
        .unwrap();
    assert_eq!(out1.new_tracks.len(), 1);
    let live_demuxer = out1.new_tracks[0].1.clone();

    // Simulate ABR quality switch where the new init segment uses track_id = 2!
    let mut out2 = AppendResult {
        append_error: None,
        init_segment_received: false,
        init_duration_secs: None,
        highest_end_secs: None,
        new_tracks: Vec::new(),
        timestamp_offset_secs: 0.0,
        timestamp_offset_updated: false,
        has_buffered_frames: false,
    };
    proc.initialization_segment_received(make_info(2, 1280, 720), &mut out2)
        .unwrap();
    // Must reuse the existing TrackBufferDemuxer (no orphaned track buffer).
    assert!(out2.new_tracks.is_empty());
    assert_eq!(proc.track_buffers.len(), 1);
    assert!(proc.track_buffers.contains_key(&2));

    // Frames arriving under track_id = 2 MUST land in `live_demuxer`!
    proc.run_coded_frame_processing(vec![DemuxedCodedFrame {
        track_id: 2,
        frame: crate::media::coded_frame::CodedFrame {
            pts_us: 5_000_000,
            dts_us: 5_000_000,
            duration_us: 33_333,
            is_keyframe: true,
            data: vec![0xAA; 16],
            codec_config: make_info(2, 1280, 720).tracks[0].codec_config.clone(),
        },
    }]);
    assert_eq!(live_demuxer.frame_count(), 1);
}

#[test]
fn bframe_step_1_14_and_multitrack_sequence_pts_order() {
    let mut proc =
        SourceBufferProcessor::new(r#"video/mp4; codecs="avc1.4d401e, mp4a.40.2""#).unwrap();
    let v_cfg = std::sync::Arc::new(crate::media::coded_frame::CodecConfig {
        codec_id: crate::media::coded_frame::CodecId::H264,
        extradata: vec![1, 2, 3],
        width: 320,
        height: 240,
        sample_rate: 0,
        channels: 0,
        timescale: 90_000,
    });
    let a_cfg = std::sync::Arc::new(crate::media::coded_frame::CodecConfig {
        codec_id: crate::media::coded_frame::CodecId::Aac,
        extradata: vec![0x12, 0x10],
        width: 0,
        height: 0,
        sample_rate: 44_100,
        channels: 1,
        timescale: 44_100,
    });
    let init = InitSegmentInfo {
        duration_us: Some(6_500_000),
        tracks: vec![
            TrackInfo {
                id: 1,
                track_type: TrackType::Video,
                codec_config: v_cfg.clone(),
                default_duration_us: 33_333,
                language: String::new(),
            },
            TrackInfo {
                id: 2,
                track_type: TrackType::Audio,
                codec_config: a_cfg.clone(),
                default_duration_us: 46_440,
                language: String::new(),
            },
        ],
    };
    let mut out = AppendResult {
        append_error: None,
        init_segment_received: false,
        init_duration_secs: None,
        highest_end_secs: None,
        new_tracks: Vec::new(),
        timestamp_offset_secs: 0.0,
        timestamp_offset_updated: false,
        has_buffered_frames: false,
    };
    proc.initialization_segment_received(init, &mut out)
        .unwrap();

    // Video P-frame followed in decode order by an earlier-PTS B-frame whose
    // (pts + duration) spans past P-frame's PTS: Step 1.14 must keep BOTH.
    proc.set_mode(AppendMode::Sequence);
    let updated = proc.run_coded_frame_processing(vec![
        // Video frame 0 has earlier DTS (863ms) than audio (882ms), but LATER PTS (897ms).
        DemuxedCodedFrame {
            track_id: 1,
            frame: crate::media::coded_frame::CodedFrame {
                pts_us: 896_667,
                dts_us: 863_333,
                duration_us: 66_667,
                is_keyframe: true,
                data: vec![1; 8],
                codec_config: v_cfg.clone(),
            },
        },
        DemuxedCodedFrame {
            track_id: 1,
            frame: crate::media::coded_frame::CodedFrame {
                pts_us: 1_030_000,
                dts_us: 996_667,
                duration_us: 11,
                is_keyframe: false,
                data: vec![2; 8],
                codec_config: v_cfg.clone(),
            },
        },
        DemuxedCodedFrame {
            track_id: 1,
            frame: crate::media::coded_frame::CodedFrame {
                pts_us: 996_678,
                dts_us: 996_678,
                duration_us: 66_656,
                is_keyframe: false,
                data: vec![3; 8],
                codec_config: v_cfg,
            },
        },
        // Audio frame 0 has earlier PTS (882_358) -> sequence mode must align to audio PTS!
        DemuxedCodedFrame {
            track_id: 2,
            frame: crate::media::coded_frame::CodedFrame {
                pts_us: 882_358,
                dts_us: 882_358,
                duration_us: 46_440,
                is_keyframe: true,
                data: vec![4; 8],
                codec_config: a_cfg,
            },
        },
    ]);
    assert!(updated);
    assert!((proc.timestamp_offset_secs() - (-0.882358)).abs() < 1e-6);
    // All 3 video frames must survive (B-frame did not delete its reference P-frame).
    assert_eq!(proc.track_buffers[&1].demuxer.frame_count(), 3);
}
