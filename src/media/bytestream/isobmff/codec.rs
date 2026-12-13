use super::box_reader::{iter_complete_boxes, read_u16_be, read_u32_be};
use crate::media::bytestream::ParseError;
use crate::media::coded_frame::{CodecConfig, CodecId, TrackType};

pub(super) fn parse_stsd(
    p: &[u8],
    track_type: TrackType,
    timescale: u32,
) -> Result<Option<CodecConfig>, ParseError> {
    if p.len() < 8 {
        return Err(ParseError::Corrupted("truncated 'stsd'".into()));
    }
    let entries_slice = &p[8..];
    for entry in iter_complete_boxes(entries_slice)? {
        let ep = &entries_slice[entry.payload_start..entry.end];
        match track_type {
            TrackType::Video => {
                let codec_id = match &entry.fourcc {
                    b"avc1" | b"avc3" => CodecId::H264,
                    b"av01" => CodecId::Av1,
                    b"vp09" => CodecId::Vp9,
                    b"vp08" => CodecId::Vp8,
                    _ => continue,
                };
                if ep.len() < 78 {
                    return Err(ParseError::Corrupted(
                        "truncated visual sample entry".into(),
                    ));
                }
                let width = read_u16_be(ep, 24).unwrap_or(0) as u32;
                let height = read_u16_be(ep, 26).unwrap_or(0) as u32;
                let mut extradata = Vec::new();
                for sub in iter_complete_boxes(&ep[78..])? {
                    let sp = &ep[78 + sub.payload_start..78 + sub.end];
                    match (&entry.fourcc, &sub.fourcc) {
                        (b"avc1" | b"avc3", b"avcC")
                        | (b"av01", b"av1C")
                        | (b"vp09" | b"vp08", b"vpcC") => {
                            extradata = sp.to_vec();
                            break;
                        }
                        _ => {}
                    }
                }
                return Ok(Some(CodecConfig {
                    codec_id,
                    extradata,
                    width,
                    height,
                    sample_rate: 0,
                    channels: 0,
                    timescale,
                }));
            }
            TrackType::Audio => {
                let codec_id = match &entry.fourcc {
                    b"mp4a" => CodecId::Aac,
                    b"Opus" => CodecId::Opus,
                    _ => continue,
                };
                if ep.len() < 28 {
                    return Err(ParseError::Corrupted("truncated audio sample entry".into()));
                }
                let version = read_u16_be(ep, 8).unwrap_or(0);
                let channels = read_u16_be(ep, 16).unwrap_or(2);
                let sample_rate = read_u32_be(ep, 24).unwrap_or(48_000 << 16) >> 16;
                let child_off = match version {
                    0 => 28,
                    1 => 44,
                    2 => 64,
                    _ => 28,
                };
                let mut extradata = Vec::new();
                if child_off <= ep.len() {
                    for sub in iter_complete_boxes(&ep[child_off..])? {
                        let sp = &ep[child_off + sub.payload_start..child_off + sub.end];
                        if &sub.fourcc == b"esds" && codec_id == CodecId::Aac {
                            if let Some(asc) = extract_esds_audio_specific_config(sp) {
                                extradata = asc;
                                break;
                            }
                        } else if &sub.fourcc == b"dOps"
                            && codec_id == CodecId::Opus
                            && let Some(head) = synthesize_opus_head_from_dops(sp)
                        {
                            extradata = head;
                            break;
                        }
                    }
                }
                return Ok(Some(CodecConfig {
                    codec_id,
                    extradata,
                    width: 0,
                    height: 0,
                    sample_rate: if sample_rate > 0 {
                        sample_rate
                    } else {
                        timescale
                    },
                    channels: channels.max(1),
                    timescale,
                }));
            }
            TrackType::Text => return Ok(None),
        }
    }
    Ok(None)
}

/// Extract ISO 14496-1 `DecoderSpecificInfo` (tag `0x05`, i.e. `AudioSpecificConfig`)
/// from an MP4 `esds` FullBox payload.
fn extract_esds_audio_specific_config(esds: &[u8]) -> Option<Vec<u8>> {
    if esds.len() < 6 {
        return None;
    }
    let mut pos = 4usize; // skip FullBox version/flags
    while pos < esds.len() {
        let tag = esds[pos];
        pos += 1;
        let (len, next) = read_esds_len(esds, pos)?;
        pos = next;
        match tag {
            0x03 => {
                // ES_Descriptor: ES_ID(2) + flags(1) + optional fields
                if pos + 3 > esds.len() {
                    return None;
                }
                let flags = esds[pos + 2];
                pos += 3;
                if flags & 0x80 != 0 {
                    pos += 2; // dependsOn_ES_ID
                }
                if flags & 0x40 != 0 {
                    let url_len = *esds.get(pos)? as usize;
                    pos += 1 + url_len;
                }
                if flags & 0x20 != 0 {
                    pos += 2; // OCR_ES_Id
                }
            }
            0x04 => {
                // DecoderConfigDescriptor: objectTypeIndication(1) + streamType(1) + bufferSizeDB(3) + maxBitrate(4) + avgBitrate(4) = 13 bytes
                if pos + 13 > esds.len() {
                    return None;
                }
                pos += 13;
            }
            0x05 => {
                // DecoderSpecificInfo = AudioSpecificConfig
                return esds.get(pos..pos + len).map(|s| s.to_vec());
            }
            _ => {
                pos = pos.checked_add(len)?;
            }
        }
    }
    None
}

fn read_esds_len(buf: &[u8], mut pos: usize) -> Option<(usize, usize)> {
    let mut len = 0usize;
    for _ in 0..4 {
        let b = *buf.get(pos)?;
        pos += 1;
        len = (len << 7) | (b & 0x7F) as usize;
        if b & 0x80 == 0 {
            return Some((len, pos));
        }
    }
    Some((len, pos))
}

/// Convert MP4 `dOps` box payload (big-endian) into RFC 7845 `OpusHead` (little-endian).
fn synthesize_opus_head_from_dops(dops: &[u8]) -> Option<Vec<u8>> {
    if dops.len() < 11 {
        return None;
    }
    let channels = dops[1];
    let pre_skip = u16::from_be_bytes([dops[2], dops[3]]);
    let input_rate = u32::from_be_bytes([dops[4], dops[5], dops[6], dops[7]]);
    let output_gain = i16::from_be_bytes([dops[8], dops[9]]);
    let mapping_family = dops[10];

    let mut head = Vec::with_capacity(19 + dops.len().saturating_sub(11));
    head.extend_from_slice(b"OpusHead");
    head.push(1); // version
    head.push(channels);
    head.extend_from_slice(&pre_skip.to_le_bytes());
    head.extend_from_slice(&input_rate.to_le_bytes());
    head.extend_from_slice(&output_gain.to_le_bytes());
    head.push(mapping_family);
    if mapping_family != 0 && dops.len() > 11 {
        head.extend_from_slice(&dops[11..]);
    }
    Some(head)
}
