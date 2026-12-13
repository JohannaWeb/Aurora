use super::*;

#[test]
fn parses_real_two_frames_webm_fixture() {
    let bytes = include_bytes!("../../../../tests/media/two-frames.webm");
    let mut parser = WebMByteStreamParser::default();
    assert_eq!(
        parser.sniff_segment_type(bytes).unwrap(),
        SegmentType::InitializationSegment
    );
    let (init_len, info) = parser.parse_initialization_segment(bytes).unwrap();
    assert_eq!(info.tracks.len(), 1);
    assert_eq!(info.tracks[0].track_type, TrackType::Video);

    let rest = &bytes[init_len..];
    let skipped = parser.skip_ignored_bytes(rest).unwrap();
    let rest = &rest[skipped..];
    assert_eq!(
        parser.sniff_segment_type(rest).unwrap(),
        SegmentType::MediaSegment
    );
    let res = parser.parse_media_segment(rest).unwrap();
    assert!(res.completed_segment);
    assert_eq!(res.coded_frames.len(), 2);
    assert!(res.coded_frames[0].frame.is_keyframe);
    assert!(res.coded_frames[1].frame.pts_us > res.coded_frames[0].frame.pts_us);
}

#[test]
fn rejects_cluster_missing_leading_timecode() {
    let bytes = include_bytes!("../../../../tests/media/two-frames.webm");
    let mut parser = WebMByteStreamParser::default();
    let _ = parser.parse_initialization_segment(bytes).unwrap();

    // Cluster with SimpleBlock immediately (missing Timecode 0xE7) -> spec violation!
    let bad_cluster = [0x1F, 0x43, 0xB6, 0x75, 0x85, 0xA3, 0x83, 0x81, 0x00, 0x00];
    let err = parser.parse_media_segment(&bad_cluster).unwrap_err();
    assert!(matches!(err, ParseError::Corrupted(_)));
}

#[test]
fn partial_cues_between_clusters_waits_for_more_bytes() {
    let mut parser = WebMByteStreamParser::default();
    // Truncated Cues element (ID 0x1C53BB6B, declared size 32 bytes, only 4 bytes present)
    let partial_cues = [0x1C, 0x53, 0xBB, 0x6B, 0xA0, 0x00, 0x01, 0x02, 0x03];
    assert_eq!(parser.skip_ignored_bytes(&partial_cues).unwrap(), 0);
    assert_eq!(
        parser.sniff_segment_type(&partial_cues).unwrap(),
        SegmentType::Incomplete
    );
}
