use super::*;
use crate::media::coded_frame::CodecId;

fn box_wrap(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let len = (8 + payload.len()) as u32;
    let mut out = Vec::with_capacity(len as usize);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(fourcc);
    out.extend_from_slice(payload);
    out
}

fn build_valid_init(stsz_count: u32) -> Vec<u8> {
    let mut mvhd = vec![0u8; 20];
    mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
    mvhd[16..20].copy_from_slice(&5000u32.to_be_bytes());

    let mut tkhd = vec![0u8; 24];
    tkhd[12..16].copy_from_slice(&1u32.to_be_bytes());

    let mut mdhd = vec![0u8; 20];
    mdhd[12..16].copy_from_slice(&90_000u32.to_be_bytes());

    let mut hdlr = vec![0u8; 20];
    hdlr[8..12].copy_from_slice(b"vide");

    let mut avc1 = vec![0u8; 78];
    avc1[24..26].copy_from_slice(&640u16.to_be_bytes());
    avc1[26..28].copy_from_slice(&360u16.to_be_bytes());
    avc1.extend_from_slice(&box_wrap(b"avcC", &[1, 0x4d, 0x40, 0x1f]));

    let mut stsd = vec![0u8; 8];
    stsd[4..8].copy_from_slice(&1u32.to_be_bytes());
    stsd.extend_from_slice(&box_wrap(b"avc1", &avc1));

    let mut stsz = vec![0u8; 12];
    stsz[8..12].copy_from_slice(&stsz_count.to_be_bytes());

    let mut stbl = box_wrap(b"stsd", &stsd);
    stbl.extend_from_slice(&box_wrap(b"stsz", &stsz));
    let minf = box_wrap(b"minf", &box_wrap(b"stbl", &stbl));

    let mut mdia = box_wrap(b"mdhd", &mdhd);
    mdia.extend_from_slice(&box_wrap(b"hdlr", &hdlr));
    mdia.extend_from_slice(&minf);

    let mut trak = box_wrap(b"tkhd", &tkhd);
    trak.extend_from_slice(&box_wrap(b"mdia", &mdia));

    let mut trex = vec![0u8; 24];
    trex[4..8].copy_from_slice(&1u32.to_be_bytes());
    trex[12..16].copy_from_slice(&3_000u32.to_be_bytes());
    let mvex = box_wrap(b"mvex", &box_wrap(b"trex", &trex));

    let mut moov = box_wrap(b"mvhd", &mvhd);
    moov.extend_from_slice(&box_wrap(b"trak", &trak));
    moov.extend_from_slice(&mvex);

    let mut seg = box_wrap(b"ftyp", b"iso5\0\0\0\0iso5");
    seg.extend_from_slice(&box_wrap(b"moov", &moov));
    seg
}

#[test]
fn rejects_non_empty_stsz_in_init_segment() {
    let bad = build_valid_init(1);
    let mut parser = IsoBmffByteStreamParser::default();
    let err = parser.parse_initialization_segment(&bad).unwrap_err();
    assert!(matches!(err, ParseError::Corrupted(_)));
}

#[test]
fn parses_init_and_media_segment_with_bframe_cto_and_keyframe_flags() {
    let init = build_valid_init(0);
    let mut parser = IsoBmffByteStreamParser::default();
    let (consumed, info) = parser.parse_initialization_segment(&init).unwrap();
    assert_eq!(consumed, init.len());
    assert_eq!(info.duration_us, Some(5_000_000));
    assert_eq!(info.tracks.len(), 1);
    assert_eq!(info.tracks[0].codec_config.codec_id, CodecId::H264);
    assert_eq!(
        info.tracks[0].codec_config.extradata,
        vec![1, 0x4d, 0x40, 0x1f]
    );

    // Build moof + mdat with 2 samples: keyframe (CTO +3000) and non-keyframe (CTO -3000).
    let mfhd = vec![0u8; 8];
    let mut tfhd = vec![0u8; 8];
    tfhd[1..4].copy_from_slice(&[0x02, 0x00, 0x00]); // default-base-is-moof
    tfhd[4..8].copy_from_slice(&1u32.to_be_bytes());

    let mut tfdt = vec![0u8; 8];
    tfdt[4..8].copy_from_slice(&90_000u32.to_be_bytes()); // 1.0s

    // trun v1: flags = data_offset(1) | sample_size(0x200) | sample_flags(0x400) | sample_cto(0x800)
    let mut trun = vec![0u8; 12 + 2 * 12];
    trun[0] = 1; // v1 signed CTO
    trun[1..4].copy_from_slice(&[0x00, 0x0E, 0x01]);
    trun[4..8].copy_from_slice(&2u32.to_be_bytes());
    // data_offset patched once moof size is known
    // Sample 0: size=4, flags=0 (sync), cto=+3000
    trun[12..16].copy_from_slice(&4u32.to_be_bytes());
    trun[16..20].copy_from_slice(&0u32.to_be_bytes());
    trun[20..24].copy_from_slice(&3000i32.to_be_bytes());
    // Sample 1: size=3, flags=0x00010000 (non-sync), cto=-3000
    trun[24..28].copy_from_slice(&3u32.to_be_bytes());
    trun[28..32].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    trun[32..36].copy_from_slice(&(-3000i32).to_be_bytes());

    let mut traf = box_wrap(b"tfhd", &tfhd);
    traf.extend_from_slice(&box_wrap(b"tfdt", &tfdt));
    let trun_box_off_in_traf = traf.len();
    traf.extend_from_slice(&box_wrap(b"trun", &trun));

    let mut moof_payload = box_wrap(b"mfhd", &mfhd);
    let traf_off_in_moof = moof_payload.len();
    moof_payload.extend_from_slice(&box_wrap(b"traf", &traf));
    let mut moof = box_wrap(b"moof", &moof_payload);
    let mdat_payload_offset = (moof.len() + 8) as i32;
    let data_offset_pos = 8 + traf_off_in_moof + 8 + trun_box_off_in_traf + 8 + 8;
    moof[data_offset_pos..data_offset_pos + 4].copy_from_slice(&mdat_payload_offset.to_be_bytes());

    let mut seg = moof;
    seg.extend_from_slice(&box_wrap(b"mdat", &[1, 2, 3, 4, 5, 6, 7]));

    let res = parser.parse_media_segment(&seg).unwrap();
    assert!(res.completed_segment);
    assert_eq!(res.consumed, seg.len());
    assert_eq!(res.coded_frames.len(), 2);

    let f0 = &res.coded_frames[0].frame;
    assert!(f0.is_keyframe);
    assert_eq!(f0.dts_us, 1_000_000);
    assert_eq!(f0.pts_us, 1_033_333);
    assert_eq!(f0.data, vec![1, 2, 3, 4]);

    let f1 = &res.coded_frames[1].frame;
    assert!(!f1.is_keyframe);
    assert_eq!(f1.dts_us, 1_033_333);
    assert_eq!(f1.pts_us, 1_000_000);
    assert_eq!(f1.data, vec![5, 6, 7]);
}
