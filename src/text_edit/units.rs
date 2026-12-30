//! Script counts text in UTF-16 code units, Aurora in bytes.

/// The byte offset of the UTF-16 offset `units` in `text`, or its end. An
/// offset inside a character counts as the one before it.
pub(crate) fn byte_offset(text: &str, units: usize) -> usize {
    let mut seen = 0;
    for (at, c) in text.char_indices() {
        seen += c.len_utf16();
        if seen > units {
            return at;
        }
    }
    text.len()
}

/// The UTF-16 offset of the byte offset `bytes` in `text`.
pub(crate) fn utf16_offset(text: &str, bytes: usize) -> usize {
    text[..bytes].chars().map(char::len_utf16).sum()
}
