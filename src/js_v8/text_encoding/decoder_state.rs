const WINDOWS_1252_C1: [char; 32] = [
    '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}', '\u{017D}', '\u{008F}',
    '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EncodingKind {
    Utf8,
    Utf16Le,
    Utf16Be,
    Windows1252,
}

impl EncodingKind {
    pub(super) fn from_label(raw: &str) -> Option<Self> {
        let label = raw.trim().to_ascii_lowercase();
        match label.as_str() {
            "utf-8" | "utf8" | "unicode-1-1-utf-8" | "unicode11utf8" | "unicode20utf8"
            | "x-unicode20utf8" => Some(Self::Utf8),
            "utf-16" | "utf-16le" | "ucs-2" | "iso-10646-ucs-2" | "unicode" | "unicodefeff"
            | "csunicode" => Some(Self::Utf16Le),
            "utf-16be" | "unicodefffe" => Some(Self::Utf16Be),
            "windows-1252" | "latin1" | "iso-8859-1" | "iso_8859-1" | "iso8859-1" | "iso88591"
            | "iso_8859-1:1987" | "iso-ir-100" | "l1" | "csisolatin1" | "cp1252" | "x-cp1252"
            | "ascii" | "us-ascii" | "ansi_x3.4-1968" | "ansi_x3.4-1986" | "iso646-us"
            | "iso-ir-6" | "us" | "csascii" | "cp367" | "ibm367" | "cp819" | "ibm819" => {
                Some(Self::Windows1252)
            }
            _ => None,
        }
    }

    pub(super) fn canonical_name(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf16Le => "utf-16le",
            Self::Utf16Be => "utf-16be",
            Self::Windows1252 => "windows-1252",
        }
    }
}

pub(in crate::js_v8) struct DecoderState {
    pub(super) encoding: EncodingKind,
    pub(super) fatal: bool,
    pub(super) ignore_bom: bool,
    bom_seen: bool,
    pending: [u8; 4],
    pending_len: usize,
    utf8_needed: usize,
    utf8_lower_bound: u8,
    utf8_upper_bound: u8,
    utf16_lead_surrogate: Option<u16>,
}

impl DecoderState {
    pub(super) fn new(encoding: EncodingKind, fatal: bool, ignore_bom: bool) -> Self {
        Self {
            encoding,
            fatal,
            ignore_bom,
            bom_seen: false,
            pending: [0; 4],
            pending_len: 0,
            utf8_needed: 0,
            utf8_lower_bound: 0x80,
            utf8_upper_bound: 0xBF,
            utf16_lead_surrogate: None,
        }
    }

    fn reset(&mut self) {
        self.bom_seen = false;
        self.pending_len = 0;
        self.utf8_needed = 0;
        self.utf8_lower_bound = 0x80;
        self.utf8_upper_bound = 0xBF;
        self.utf16_lead_surrogate = None;
    }

    fn push_pending(&mut self, byte: u8) {
        self.pending[self.pending_len] = byte;
        self.pending_len += 1;
    }

    fn fail_or_replace(&self, out: &mut String) -> Result<(), &'static str> {
        if self.fatal {
            Err("The encoded data was not valid.")
        } else {
            out.push('\u{FFFD}');
            Ok(())
        }
    }

    pub(super) fn decode(&mut self, input: &[u8], stream: bool) -> Result<String, &'static str> {
        let mut out = String::new();
        match self.encoding {
            EncodingKind::Windows1252 => {
                for &b in input {
                    if b < 0x80 {
                        out.push(b as char);
                    } else if b < 0xA0 {
                        out.push(WINDOWS_1252_C1[(b - 0x80) as usize]);
                    } else {
                        out.push(char::from(b));
                    }
                }
            }
            EncodingKind::Utf8 => self.decode_utf8(input, stream, &mut out)?,
            EncodingKind::Utf16Le => self.decode_utf16(input, stream, true, &mut out)?,
            EncodingKind::Utf16Be => self.decode_utf16(input, stream, false, &mut out)?,
        }
        if !stream {
            self.reset();
        }
        Ok(out)
    }

    fn decode_utf8(
        &mut self,
        input: &[u8],
        stream: bool,
        out: &mut String,
    ) -> Result<(), &'static str> {
        for &b in input {
            self.push_utf8_byte(b, out)?;
        }
        if !stream && self.utf8_needed != 0 {
            self.pending_len = 0;
            self.utf8_needed = 0;
            self.utf8_lower_bound = 0x80;
            self.utf8_upper_bound = 0xBF;
            self.fail_or_replace(out)?;
        }
        if !self.ignore_bom && !self.bom_seen && !out.is_empty() {
            if let Some(rest) = out.strip_prefix('\u{FEFF}') {
                *out = rest.to_owned();
            }
            self.bom_seen = true;
        }
        Ok(())
    }

    fn push_utf8_byte(&mut self, b: u8, out: &mut String) -> Result<(), &'static str> {
        if self.utf8_needed == 0 {
            match b {
                0x00..=0x7F => {
                    out.push(b as char);
                }
                0xC2..=0xDF => {
                    self.utf8_needed = 1;
                    self.push_pending(b);
                }
                0xE0..=0xEF => {
                    self.utf8_needed = 2;
                    self.utf8_lower_bound = if b == 0xE0 { 0xA0 } else { 0x80 };
                    self.utf8_upper_bound = if b == 0xED { 0x9F } else { 0xBF };
                    self.push_pending(b);
                }
                0xF0..=0xF4 => {
                    self.utf8_needed = 3;
                    self.utf8_lower_bound = if b == 0xF0 { 0x90 } else { 0x80 };
                    self.utf8_upper_bound = if b == 0xF4 { 0x8F } else { 0xBF };
                    self.push_pending(b);
                }
                _ => self.fail_or_replace(out)?,
            }
            return Ok(());
        }

        if b < self.utf8_lower_bound || b > self.utf8_upper_bound {
            self.pending_len = 0;
            self.utf8_needed = 0;
            self.utf8_lower_bound = 0x80;
            self.utf8_upper_bound = 0xBF;
            self.fail_or_replace(out)?;
            // Reprocess the current byte as a fresh lead byte (maximal subpart).
            return self.push_utf8_byte(b, out);
        }

        self.utf8_lower_bound = 0x80;
        self.utf8_upper_bound = 0xBF;
        self.push_pending(b);
        if self.pending_len <= self.utf8_needed {
            return Ok(());
        }

        let s = std::str::from_utf8(&self.pending[..self.pending_len])
            .map_err(|_| "The encoded data was not valid.")?;
        out.push_str(s);
        self.pending_len = 0;
        self.utf8_needed = 0;
        Ok(())
    }

    fn decode_utf16(
        &mut self,
        input: &[u8],
        stream: bool,
        little_endian: bool,
        out: &mut String,
    ) -> Result<(), &'static str> {
        for &b in input {
            self.push_pending(b);
            if self.pending_len < 2 {
                continue;
            }
            let unit = if little_endian {
                u16::from_le_bytes([self.pending[0], self.pending[1]])
            } else {
                u16::from_be_bytes([self.pending[0], self.pending[1]])
            };
            self.pending_len = 0;

            if let Some(lead) = self.utf16_lead_surrogate.take() {
                if (0xDC00..=0xDFFF).contains(&unit) {
                    let cp = 0x10000 + (((lead as u32 - 0xD800) << 10) | (unit as u32 - 0xDC00));
                    if let Some(ch) = char::from_u32(cp) {
                        self.push_utf16_char(ch, out);
                    }
                    continue;
                }
                self.fail_or_replace(out)?;
            }

            if (0xD800..=0xDBFF).contains(&unit) {
                self.utf16_lead_surrogate = Some(unit);
            } else if (0xDC00..=0xDFFF).contains(&unit) {
                self.fail_or_replace(out)?;
            } else if let Some(ch) = char::from_u32(unit as u32) {
                self.push_utf16_char(ch, out);
            }
        }

        if !stream {
            if self.pending_len > 0 {
                self.pending_len = 0;
                self.fail_or_replace(out)?;
            }
            if self.utf16_lead_surrogate.take().is_some() {
                self.fail_or_replace(out)?;
            }
        }
        Ok(())
    }

    fn push_utf16_char(&mut self, ch: char, out: &mut String) {
        if !self.bom_seen {
            self.bom_seen = true;
            if !self.ignore_bom && ch == '\u{FEFF}' {
                return;
            }
        }
        out.push(ch);
    }
}
