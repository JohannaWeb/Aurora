use crate::media::bytestream::ParseError;
use crate::media::coded_frame::US_PER_SEC;

/// Top-level boxes that W3C ISO BMFF MSE §3/§4 allows and ignores between segments.
pub(super) fn is_ignored_top_level_box(fourcc: &[u8; 4]) -> bool {
    matches!(
        fourcc,
        b"free"
            | b"skip"
            | b"pdin"
            | b"sidx"
            | b"ssix"
            | b"prft"
            | b"emsg"
            | b"meta"
            | b"uuid"
            | b"mfra"
    )
}

#[derive(Clone, Copy)]
pub(super) struct BoxSpan {
    pub(super) fourcc: [u8; 4],
    pub(super) start: usize,
    pub(super) payload_start: usize,
    pub(super) end: usize,
}

pub(super) enum BoxRead {
    Complete(BoxSpan),
    Incomplete,
}

pub(super) fn read_u16_be(s: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_be_bytes(s.get(off..off + 2)?.try_into().ok()?))
}

pub(super) fn read_u32_be(s: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_be_bytes(s.get(off..off + 4)?.try_into().ok()?))
}

pub(super) fn read_i32_be(s: &[u8], off: usize) -> Option<i32> {
    Some(i32::from_be_bytes(s.get(off..off + 4)?.try_into().ok()?))
}

pub(super) fn read_u64_be(s: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_be_bytes(s.get(off..off + 8)?.try_into().ok()?))
}

pub(super) fn fourcc_display(fourcc: &[u8; 4]) -> String {
    fourcc
        .iter()
        .map(|&b| if b.is_ascii_graphic() { b as char } else { '?' })
        .collect()
}

pub(super) fn read_box_header(slice: &[u8], offset: usize) -> Result<BoxRead, ParseError> {
    if offset + 8 > slice.len() {
        return Ok(BoxRead::Incomplete);
    }
    let size32 = read_u32_be(slice, offset).unwrap();
    let fourcc: [u8; 4] = slice[offset + 4..offset + 8].try_into().unwrap();
    let (header_len, end) = if size32 == 1 {
        if offset + 16 > slice.len() {
            return Ok(BoxRead::Incomplete);
        }
        let size64 = read_u64_be(slice, offset + 8).unwrap();
        let size = usize::try_from(size64)
            .map_err(|_| ParseError::Corrupted("ISO BMFF 64-bit box size overflow".into()))?;
        if size < 16 {
            return Err(ParseError::Corrupted(
                "ISO BMFF 64-bit box size smaller than header".into(),
            ));
        }
        let end = offset
            .checked_add(size)
            .ok_or_else(|| ParseError::Corrupted("ISO BMFF box end overflow".into()))?;
        if end > slice.len() {
            return Ok(BoxRead::Incomplete);
        }
        (16usize, end)
    } else if size32 == 0 {
        // Box extends to EOF — only valid inside bounded parent boxes, not top-level streaming.
        (8usize, slice.len())
    } else {
        let size = size32 as usize;
        if size < 8 {
            return Err(ParseError::Corrupted(format!(
                "ISO BMFF box '{}' has invalid size {size}",
                fourcc_display(&fourcc)
            )));
        }
        let end = offset
            .checked_add(size)
            .ok_or_else(|| ParseError::Corrupted("ISO BMFF box end overflow".into()))?;
        if end > slice.len() {
            return Ok(BoxRead::Incomplete);
        }
        (8usize, end)
    };

    let payload_start = if &fourcc == b"uuid" {
        let p = offset
            .checked_add(header_len + 16)
            .ok_or_else(|| ParseError::Corrupted("uuid box overflow".into()))?;
        if p > end {
            return Err(ParseError::Corrupted("truncated uuid box".into()));
        }
        p
    } else {
        offset + header_len
    };

    Ok(BoxRead::Complete(BoxSpan {
        fourcc,
        start: offset,
        payload_start,
        end,
    }))
}

pub(super) fn iter_complete_boxes(slice: &[u8]) -> Result<Vec<BoxSpan>, ParseError> {
    let mut out = Vec::new();
    let mut off = 0usize;
    while off < slice.len() {
        match read_box_header(slice, off)? {
            BoxRead::Complete(b) => {
                off = b.end;
                out.push(b);
            }
            BoxRead::Incomplete => {
                return Err(ParseError::Corrupted(
                    "truncated child box inside ISO BMFF container".into(),
                ));
            }
        }
    }
    Ok(out)
}

pub(super) fn scale_to_us(ticks: u64, timescale: u32) -> i64 {
    if timescale == 0 {
        return 0;
    }
    let ts = timescale as u128;
    ((ticks as u128 * US_PER_SEC as u128 + ts / 2) / ts).min(i64::MAX as u128) as i64
}

pub(super) fn scale_signed_to_us(ticks: i64, timescale: u32) -> i64 {
    if timescale == 0 {
        return 0;
    }
    let ts = timescale as i128;
    let num = ticks as i128 * US_PER_SEC as i128;
    let rounded = if num >= 0 {
        (num + ts / 2) / ts
    } else {
        (num - ts / 2) / ts
    };
    rounded.clamp(i64::MIN as i128, i64::MAX as i128) as i64
}
