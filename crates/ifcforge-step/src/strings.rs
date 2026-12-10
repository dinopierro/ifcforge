// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Decoding of Part 21 string literals (ISO 10303-21, 6.4.3 and 7.3.3).
//!
//! Inside a string `''` stands for an apostrophe and `\\` for a backslash;
//! control directives encode everything outside the basic alphabet:
//!
//! - `\S\c`: character `c` + 128 of the current ISO 8859 code page;
//! - `\PA\` .. `\PI\`: selects ISO 8859-1 .. ISO 8859-9 for `\S\`;
//! - `\X\hh`: the ISO 8859-1 character `hh`;
//! - `\X2\hhhh...\X0\`: UCS-2 characters (UTF-16 surrogate pairs accepted);
//! - `\X4\hhhhhhhh...\X0\`: UCS-4 characters.
//!
//! Decoding is total: a malformed directive or a byte outside the basic
//! alphabet is kept as well as possible and reported as a problem, so the
//! caller can reject the string (strict mode) or keep it (tolerant mode).

use crate::codepages::UPPER;

/// A decoded string and the first problem met, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    pub text: String,
    pub problem: Option<String>,
}

/// Decodes the bytes between the quotes of a Part 21 string.
pub fn decode_string(raw: &[u8]) -> Decoded {
    let mut d = Decoder {
        raw,
        pos: 0,
        out: String::with_capacity(raw.len()),
        page: 0,
        problem: None,
    };
    d.run();
    Decoded {
        text: d.out,
        problem: d.problem,
    }
}

struct Decoder<'a> {
    raw: &'a [u8],
    pos: usize,
    out: String,
    /// 0 for ISO 8859-1, n for ISO 8859-(n+1).
    page: usize,
    problem: Option<String>,
}

impl Decoder<'_> {
    fn report(&mut self, message: impl FnOnce() -> String) {
        if self.problem.is_none() {
            self.problem = Some(message());
        }
    }

    fn at(&self, offset: usize) -> Option<u8> {
        self.raw.get(self.pos + offset).copied()
    }

    fn starts_with(&self, s: &[u8]) -> bool {
        self.raw[self.pos..].starts_with(s)
    }

    fn run(&mut self) {
        while let Some(b) = self.at(0) {
            match b {
                b'\'' => {
                    if self.at(1) != Some(b'\'') {
                        self.report(|| "single apostrophe inside a string".into());
                        self.pos += 1;
                    } else {
                        self.pos += 2;
                    }
                    self.out.push('\'');
                }
                b'\\' => self.directive(),
                0x20..=0x7E => {
                    // Copy the run of plain characters at once.
                    let start = self.pos;
                    while matches!(self.at(0), Some(c @ 0x20..=0x7E) if c != b'\'' && c != b'\\') {
                        self.pos += 1;
                    }
                    // The run is ASCII, so it is valid UTF-8.
                    self.out
                        .push_str(std::str::from_utf8(&self.raw[start..self.pos]).unwrap_or(""));
                }
                _ => self.outside_alphabet(),
            }
        }
    }

    /// Bytes outside the basic alphabet: control characters, or 8-bit text
    /// written directly (often UTF-8, sometimes ISO 8859-1).
    fn outside_alphabet(&mut self) {
        let b = self.raw[self.pos];
        if b < 0x80 {
            self.report(|| format!("control character 0x{b:02X} inside a string"));
            self.out.push(b as char);
            self.pos += 1;
            return;
        }
        let len = match b {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => 0,
        };
        if len > 0 {
            if let Some(Ok(s)) = self
                .raw
                .get(self.pos..self.pos + len)
                .map(std::str::from_utf8)
            {
                self.report(|| "non-ASCII characters inside a string (read as UTF-8)".into());
                self.out.push_str(s);
                self.pos += len;
                return;
            }
        }
        self.report(|| format!("byte 0x{b:02X} inside a string (read as ISO 8859-1)"));
        self.out.push(b as char);
        self.pos += 1;
    }

    fn hex(&self, offset: usize, digits: usize) -> Option<u32> {
        let s = self
            .raw
            .get(self.pos + offset..self.pos + offset + digits)?;
        let mut v = 0u32;
        for &c in s {
            v = v * 16 + (c as char).to_digit(16)?;
        }
        Some(v)
    }

    fn push_code(&mut self, code: u32) {
        match char::from_u32(code) {
            Some(c) => self.out.push(c),
            None => {
                self.report(|| format!("invalid character code 0x{code:X}"));
                self.out.push(char::REPLACEMENT_CHARACTER);
            }
        }
    }

    fn directive(&mut self) {
        if self.starts_with(b"\\\\") {
            self.out.push('\\');
            self.pos += 2;
        } else if self.starts_with(b"\\S\\") {
            match self.at(3) {
                Some(c @ 0x20..=0x7E) => {
                    let code = c as usize + 128;
                    let ch = if self.page == 0 {
                        code as u32
                    } else {
                        UPPER[self.page - 1][code - 0xA0] as u32
                    };
                    if ch == 0 {
                        self.report(|| "\\S\\ selects an unassigned character".into());
                        self.out.push(char::REPLACEMENT_CHARACTER);
                    } else {
                        self.push_code(ch);
                    }
                    self.pos += 4;
                }
                _ => self.malformed(3),
            }
        } else if self.starts_with(b"\\P") {
            match (self.at(2), self.at(3)) {
                (Some(p @ b'A'..=b'I'), Some(b'\\')) => {
                    self.page = (p - b'A') as usize;
                    self.pos += 4;
                }
                _ => self.malformed(2),
            }
        } else if self.starts_with(b"\\X\\") {
            match self.hex(3, 2) {
                Some(v) => {
                    self.push_code(v);
                    self.pos += 5;
                }
                None => self.malformed(3),
            }
        } else if self.starts_with(b"\\X2\\") {
            self.pos += 4;
            self.wide(4);
        } else if self.starts_with(b"\\X4\\") {
            self.pos += 4;
            self.wide(8);
        } else {
            self.malformed(1);
        }
    }

    /// Hex groups of `digits` digits up to `\X0\`.
    fn wide(&mut self, digits: usize) {
        let mut pending_high: Option<u32> = None;
        loop {
            if self.starts_with(b"\\X0\\") {
                self.pos += 4;
                break;
            }
            let Some(v) = self.hex(0, digits) else {
                self.report(|| "unterminated \\X2\\ or \\X4\\ directive".into());
                break;
            };
            self.pos += digits;
            if digits == 4 && (0xD800..0xDC00).contains(&v) {
                if pending_high.replace(v).is_some() {
                    self.push_code(0xD800);
                }
                continue;
            }
            match pending_high.take() {
                Some(h) if (0xDC00..0xE000).contains(&v) => {
                    self.push_code(0x10000 + ((h - 0xD800) << 10) + (v - 0xDC00));
                }
                Some(h) => {
                    self.push_code(h);
                    self.push_code(v);
                }
                None => self.push_code(v),
            }
        }
        if let Some(h) = pending_high {
            self.push_code(h);
        }
    }

    /// Keeps a malformed directive literally.
    fn malformed(&mut self, len: usize) {
        let end = (self.pos + len).min(self.raw.len());
        let text = String::from_utf8_lossy(&self.raw[self.pos..end]).into_owned();
        self.report(|| format!("malformed control directive '{text}'"));
        self.out.push_str(&text);
        self.pos = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(raw: &str) -> String {
        let d = decode_string(raw.as_bytes());
        assert_eq!(d.problem, None, "{raw}");
        d.text
    }

    #[test]
    fn directives() {
        assert_eq!(ok("It''s"), "It's");
        assert_eq!(ok("a\\\\b"), "a\\b");
        assert_eq!(ok("\\S\\D"), "Ä");
        assert_eq!(ok("\\PE\\\\S\\G"), "Ч"); // ISO 8859-5 0xC7
        assert_eq!(ok("\\PB\\\\S\\#\\PA\\\\S\\#"), "Ł£");
        assert_eq!(ok("\\X\\E9t\\X\\E9"), "été");
        assert_eq!(ok("\\X2\\00E900E8\\X0\\!"), "éè!");
        assert_eq!(ok("\\X2\\D83DDE00\\X0\\"), "😀");
        assert_eq!(ok("\\X4\\0001F600\\X0\\"), "😀");
        assert_eq!(ok(""), "");
    }

    #[test]
    fn problems_are_reported_and_text_kept() {
        let d = decode_string("caf\u{e9}".as_bytes());
        assert_eq!(d.text, "café");
        assert!(d.problem.unwrap().contains("UTF-8"));
        let d = decode_string(b"caf\xE9");
        assert_eq!(d.text, "café");
        assert!(d.problem.unwrap().contains("8859-1"));
        for bad in [
            "\\Q\\",
            "\\X\\G1",
            "\\X2\\00E",
            "\\S\\",
            "\\P",
            "a'b",
            "\\X4\\FFFFFFFF\\X0\\",
        ] {
            assert!(decode_string(bad.as_bytes()).problem.is_some(), "{bad}");
        }
    }
}
