use crate::media::bytestream::ParseError;

// EBML / Matroska / WebM element IDs
pub(super) const EBML_ID: u32 = 0x1A45_DFA3;
pub(super) const SEGMENT_ID: u32 = 0x1853_8067;
pub(super) const INFO_ID: u32 = 0x1549_A966;
pub(super) const TIMECODE_SCALE_ID: u32 = 0x2A_D7B1;
pub(super) const DURATION_ID: u32 = 0x4489;
pub(super) const TRACKS_ID: u32 = 0x1654_AE6B;
pub(super) const TRACK_ENTRY_ID: u32 = 0xAE;
pub(super) const TRACK_NUMBER_ID: u32 = 0xD7;
pub(super) const TRACK_TYPE_ID: u32 = 0x83;
pub(super) const DEFAULT_DURATION_ID: u32 = 0x23_E383;
pub(super) const LANGUAGE_ID: u32 = 0x22_B59C;
pub(super) const CODEC_ID_ID: u32 = 0x86;
pub(super) const CODEC_PRIVATE_ID: u32 = 0x63A2;
pub(super) const VIDEO_ID: u32 = 0xE0;
pub(super) const PIXEL_WIDTH_ID: u32 = 0xB0;
pub(super) const PIXEL_HEIGHT_ID: u32 = 0xBA;
pub(super) const AUDIO_ID: u32 = 0xE1;
pub(super) const SAMPLING_FREQ_ID: u32 = 0xB5;
pub(super) const CHANNELS_ID: u32 = 0x9F;

pub(super) const CLUSTER_ID: u32 = 0x1F43_B675;
pub(super) const CLUSTER_TIMECODE_ID: u32 = 0xE7;
pub(super) const SIMPLE_BLOCK_ID: u32 = 0xA3;
pub(super) const BLOCK_GROUP_ID: u32 = 0xA0;
pub(super) const BLOCK_ID: u32 = 0xA1;
pub(super) const BLOCK_DURATION_ID: u32 = 0x9B;
pub(super) const REFERENCE_BLOCK_ID: u32 = 0xFB;

pub(super) const CUES_ID: u32 = 0x1C53_BB6B;
pub(super) const CHAPTERS_ID: u32 = 0x1043_A770;
pub(super) const TAGS_ID: u32 = 0x1254_C367;
pub(super) const SEEKHEAD_ID: u32 = 0x114D_9B74;
pub(super) const ATTACHMENTS_ID: u32 = 0x1941_A469;
pub(super) const VOID_ID: u32 = 0xEC;
pub(super) const CRC32_ID: u32 = 0xBF;

pub(super) enum EbmlRead<T> {
    Ok(T),
    Incomplete,
    Invalid(String),
}

pub(super) fn read_ebml_id(bytes: &[u8], offset: usize) -> EbmlRead<(u32, usize)> {
    let Some(&first) = bytes.get(offset) else {
        return EbmlRead::Incomplete;
    };
    if first == 0 {
        return EbmlRead::Invalid("EBML element ID cannot have leading 0x00".into());
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 4 {
        return EbmlRead::Invalid("EBML element ID exceeds 4 bytes".into());
    }
    if offset + len > bytes.len() {
        return EbmlRead::Incomplete;
    }
    let mut id = 0u32;
    for i in 0..len {
        id = (id << 8) | bytes[offset + i] as u32;
    }
    EbmlRead::Ok((id, offset + len))
}

pub(super) fn read_ebml_size(bytes: &[u8], offset: usize) -> EbmlRead<(Option<usize>, usize)> {
    let Some(&first) = bytes.get(offset) else {
        return EbmlRead::Incomplete;
    };
    if first == 0 {
        return EbmlRead::Invalid("EBML VINT size cannot be 0x00".into());
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return EbmlRead::Invalid("EBML VINT exceeds 8 bytes".into());
    }
    if offset + len > bytes.len() {
        return EbmlRead::Incomplete;
    }
    let mask = if len == 8 { 0 } else { (1u8 << (8 - len)) - 1 };
    let mut val = (first & mask) as u64;
    let mut all_ones = (first & mask) == mask;
    for i in 1..len {
        let b = bytes[offset + i];
        if b != 0xFF {
            all_ones = false;
        }
        val = (val << 8) | b as u64;
    }
    if all_ones {
        return EbmlRead::Ok((None, offset + len));
    }
    match usize::try_from(val) {
        Ok(sz) => EbmlRead::Ok((Some(sz), offset + len)),
        Err(_) => EbmlRead::Invalid("EBML VINT size overflow".into()),
    }
}

pub(super) fn require_ebml_id(bytes: &[u8], offset: usize) -> Result<(u32, usize), ParseError> {
    match read_ebml_id(bytes, offset) {
        EbmlRead::Ok(v) => Ok(v),
        EbmlRead::Incomplete => Err(ParseError::Incomplete),
        EbmlRead::Invalid(m) => Err(ParseError::Corrupted(m)),
    }
}

pub(super) fn require_ebml_size(
    bytes: &[u8],
    offset: usize,
) -> Result<(Option<usize>, usize), ParseError> {
    match read_ebml_size(bytes, offset) {
        EbmlRead::Ok(v) => Ok(v),
        EbmlRead::Incomplete => Err(ParseError::Incomplete),
        EbmlRead::Invalid(m) => Err(ParseError::Corrupted(m)),
    }
}

pub(super) fn read_ebml_uint(slice: &[u8]) -> Option<u64> {
    if slice.is_empty() || slice.len() > 8 {
        return None;
    }
    let mut v = 0u64;
    for &b in slice {
        v = (v << 8) | b as u64;
    }
    Some(v)
}

pub(super) fn read_ebml_float(slice: &[u8]) -> Option<f64> {
    match slice.len() {
        4 => Some(f32::from_be_bytes(slice.try_into().ok()?) as f64),
        8 => Some(f64::from_be_bytes(slice.try_into().ok()?)),
        _ => None,
    }
}

pub(super) fn ticks_to_us(ticks: i64, scale_ns: u64) -> i64 {
    let scale = if scale_ns > 0 { scale_ns } else { 1_000_000 };
    ((ticks as i128 * scale as i128) / 1_000).clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

pub(super) fn iter_ebml_children<'a>(
    slice: &'a [u8],
    mut f: impl FnMut(u32, &'a [u8]) -> Result<(), ParseError>,
) -> Result<(), ParseError> {
    let mut off = 0usize;
    while off < slice.len() {
        let (id, after_id) = match read_ebml_id(slice, off) {
            EbmlRead::Ok(v) => v,
            EbmlRead::Incomplete => {
                return Err(ParseError::Corrupted(
                    "truncated child element in EBML".into(),
                ));
            }
            EbmlRead::Invalid(m) => return Err(ParseError::Corrupted(m)),
        };
        let (size_opt, payload_start) = match read_ebml_size(slice, after_id) {
            EbmlRead::Ok(v) => v,
            EbmlRead::Incomplete => {
                return Err(ParseError::Corrupted("truncated child size in EBML".into()));
            }
            EbmlRead::Invalid(m) => return Err(ParseError::Corrupted(m)),
        };
        let sz = size_opt.ok_or_else(|| {
            ParseError::Corrupted("unknown size inside bounded EBML child".into())
        })?;
        let end = payload_start
            .checked_add(sz)
            .ok_or_else(|| ParseError::Corrupted("EBML child overflow".into()))?;
        if end > slice.len() {
            return Err(ParseError::Corrupted(
                "EBML child extends past parent".into(),
            ));
        }
        f(id, &slice[payload_start..end])?;
        off = end;
    }
    Ok(())
}
