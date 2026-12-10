// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Tokens of the Part 21 exchange structure (ISO 10303-21, clause 6).
//!
//! The lexer works on a byte slice holding one statement (an instance, a
//! header entity or a section keyword); it never allocates and never
//! panics. Offsets are relative to the slice.

/// A token. Byte slices borrow from the input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Token<'a> {
    /// Standard keyword (`IFCWALL`, `ISO-10303-21`) or user-defined
    /// keyword (`!NAME`, the `!` included).
    Keyword(&'a [u8]),
    /// `#123`
    InstanceName(u64),
    /// `#NAME`: constant entity name (edition 3).
    ConstantInstance(&'a [u8]),
    /// `@123`: value instance name (edition 3).
    ValueName(u64),
    /// `@NAME`: constant value name (edition 3).
    ConstantValue(&'a [u8]),
    Integer(i64),
    Real(f64),
    /// Raw bytes between the quotes, `''` and directives not yet decoded.
    String(&'a [u8]),
    /// Hex digits between the double quotes.
    Binary(&'a [u8]),
    /// `.NAME.` without the dots.
    Enumeration(&'a [u8]),
    /// `<uri>` resource reference (edition 3 REFERENCE section).
    Resource(&'a [u8]),
    Dollar,
    Star,
    LParen,
    RParen,
    Comma,
    Equals,
    Semicolon,
    Eof,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexError {
    pub offset: usize,
    pub message: String,
}

#[derive(Debug)]
pub struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
}

fn is_keyword_char(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-'
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a [u8]) -> Self {
        Self { src, pos: 0 }
    }

    /// Offset of the next unread byte.
    pub fn offset(&self) -> usize {
        self.pos
    }

    fn err<T>(&self, offset: usize, message: impl Into<String>) -> Result<T, LexError> {
        Err(LexError {
            offset,
            message: message.into(),
        })
    }

    /// Skips white space (space, tab, CR, LF) and `/* */` comments.
    fn skip_space(&mut self) -> Result<(), LexError> {
        loop {
            match self.src.get(self.pos) {
                Some(b' ' | b'\t' | b'\r' | b'\n') => self.pos += 1,
                Some(b'/') if self.src.get(self.pos + 1) == Some(&b'*') => {
                    let start = self.pos;
                    let rest = &self.src[self.pos + 2..];
                    match rest.windows(2).position(|w| w == b"*/") {
                        Some(i) => self.pos += 2 + i + 2,
                        None => return self.err(start, "unterminated comment"),
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn take_while(&mut self, f: impl Fn(u8) -> bool) -> &'a [u8] {
        let start = self.pos;
        while self.src.get(self.pos).is_some_and(|&b| f(b)) {
            self.pos += 1;
        }
        &self.src[start..self.pos]
    }

    pub fn next_token(&mut self) -> Result<(usize, Token<'a>), LexError> {
        self.skip_space()?;
        let start = self.pos;
        let Some(&b) = self.src.get(self.pos) else {
            return Ok((start, Token::Eof));
        };
        let simple = match b {
            b'$' => Some(Token::Dollar),
            b'*' => Some(Token::Star),
            b'(' => Some(Token::LParen),
            b')' => Some(Token::RParen),
            b',' => Some(Token::Comma),
            b'=' => Some(Token::Equals),
            b';' => Some(Token::Semicolon),
            _ => None,
        };
        if let Some(t) = simple {
            self.pos += 1;
            return Ok((start, t));
        }
        let token = match b {
            b'#' | b'@' => {
                self.pos += 1;
                let name = self.take_while(|c| c.is_ascii_alphanumeric() || c == b'_');
                if name.is_empty() {
                    return self.err(start, format!("'{}' without a name", b as char));
                }
                if name.iter().all(u8::is_ascii_digit) {
                    let Some(n) = parse_u64(name) else {
                        return self.err(start, "instance name too large");
                    };
                    if b == b'#' {
                        Token::InstanceName(n)
                    } else {
                        Token::ValueName(n)
                    }
                } else if name[0].is_ascii_digit() {
                    return self.err(start, "malformed instance name");
                } else if b == b'#' {
                    Token::ConstantInstance(name)
                } else {
                    Token::ConstantValue(name)
                }
            }
            b'\'' => {
                self.pos += 1;
                let body = self.pos;
                loop {
                    match self.src[self.pos..].iter().position(|&c| c == b'\'') {
                        None => return self.err(start, "unterminated string"),
                        Some(i) => {
                            self.pos += i + 1;
                            if self.src.get(self.pos) == Some(&b'\'') {
                                self.pos += 1;
                            } else {
                                break;
                            }
                        }
                    }
                }
                Token::String(&self.src[body..self.pos - 1])
            }
            b'"' => {
                self.pos += 1;
                let digits = self.take_while(|c| c.is_ascii_hexdigit());
                if self.src.get(self.pos) != Some(&b'"') {
                    return self.err(start, "malformed binary literal");
                }
                self.pos += 1;
                if digits.is_empty() || digits[0] > b'3' {
                    return self.err(start, "binary literal must start with 0, 1, 2 or 3");
                }
                Token::Binary(digits)
            }
            b'.' => {
                self.pos += 1;
                let name = self.take_while(|c| c.is_ascii_alphanumeric() || c == b'_');
                if name.is_empty()
                    || name[0].is_ascii_digit()
                    || self.src.get(self.pos) != Some(&b'.')
                {
                    return self.err(start, "malformed enumeration value");
                }
                self.pos += 1;
                Token::Enumeration(name)
            }
            b'<' => {
                self.pos += 1;
                let Some(i) = self.src[self.pos..].iter().position(|&c| c == b'>') else {
                    return self.err(start, "unterminated resource reference");
                };
                let uri = &self.src[self.pos..self.pos + i];
                self.pos += i + 1;
                Token::Resource(uri)
            }
            b'+' | b'-' | b'0'..=b'9' => self.number(start)?,
            b'!' => {
                self.pos += 1;
                let name = self.take_while(is_keyword_char);
                if name.is_empty() {
                    return self.err(start, "'!' without a keyword");
                }
                Token::Keyword(&self.src[start..self.pos])
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                Token::Keyword(self.take_while(is_keyword_char))
            }
            c => return self.err(start, format!("unexpected character 0x{c:02X}")),
        };
        Ok((start, token))
    }

    fn number(&mut self, start: usize) -> Result<Token<'a>, LexError> {
        if matches!(self.src[self.pos], b'+' | b'-') {
            self.pos += 1;
        }
        let int = self.take_while(|c| c.is_ascii_digit());
        if int.is_empty() {
            return self.err(start, "sign without a number");
        }
        if self.src.get(self.pos) != Some(&b'.') {
            let text = &self.src[start..self.pos];
            return match std::str::from_utf8(text)
                .ok()
                .and_then(|s| s.parse::<i64>().ok())
            {
                Some(v) => Ok(Token::Integer(v)),
                None => self.err(start, "integer out of range"),
            };
        }
        self.pos += 1;
        self.take_while(|c| c.is_ascii_digit());
        if matches!(self.src.get(self.pos), Some(b'E' | b'e')) {
            self.pos += 1;
            if matches!(self.src.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if self.take_while(|c| c.is_ascii_digit()).is_empty() {
                return self.err(start, "malformed exponent");
            }
        }
        match parse_real(&self.src[start..self.pos]) {
            Some(v) => Ok(Token::Real(v)),
            None => self.err(start, "malformed real"),
        }
    }
}

fn parse_u64(digits: &[u8]) -> Option<u64> {
    digits.iter().try_fold(0u64, |acc, &d| {
        acc.checked_mul(10)?.checked_add(u64::from(d - b'0'))
    })
}

/// Parses `[sign] digits . [digits] [E [sign] digits]`, which Rust's float
/// parser accepts once a digit follows the point.
fn parse_real(text: &[u8]) -> Option<f64> {
    let s = std::str::from_utf8(text).ok()?;
    let mut buf = [0u8; 64];
    let parsed = match s.find('.') {
        Some(dot) if !s[dot + 1..].starts_with(|c: char| c.is_ascii_digit()) && s.len() < 63 => {
            buf[..=dot].copy_from_slice(&text[..=dot]);
            buf[dot + 1] = b'0';
            buf[dot + 2..s.len() + 1].copy_from_slice(&text[dot + 1..]);
            std::str::from_utf8(&buf[..s.len() + 1])
                .ok()?
                .parse::<f64>()
        }
        _ => s.parse::<f64>(),
    };
    parsed.ok().filter(|v| v.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(src: &str) -> Vec<Token<'_>> {
        let mut l = Lexer::new(src.as_bytes());
        let mut out = Vec::new();
        loop {
            let (_, t) = l.next_token().unwrap();
            if t == Token::Eof {
                return out;
            }
            out.push(t);
        }
    }

    #[test]
    fn all_tokens() {
        use Token::*;
        assert_eq!(
            tokens("#12=IFCWALL('a''b',$,*,.T.,(1,-2.,3.5E-2),\"0F\",#7,IFCLABEL('x'));/*c*/"),
            vec![
                InstanceName(12),
                Equals,
                Keyword(b"IFCWALL"),
                LParen,
                String(b"a''b"),
                Comma,
                Dollar,
                Comma,
                Star,
                Comma,
                Enumeration(b"T"),
                Comma,
                LParen,
                Integer(1),
                Comma,
                Real(-2.0),
                Comma,
                Real(0.035),
                RParen,
                Comma,
                Binary(b"0F"),
                Comma,
                InstanceName(7),
                Comma,
                Keyword(b"IFCLABEL"),
                LParen,
                String(b"x"),
                RParen,
                RParen,
                Semicolon,
            ]
        );
        assert_eq!(
            tokens("ISO-10303-21; @3 #PI @E !USER <http://x> 1.E5 +7"),
            vec![
                Keyword(b"ISO-10303-21"),
                Semicolon,
                ValueName(3),
                ConstantInstance(b"PI"),
                ConstantValue(b"E"),
                Keyword(b"!USER"),
                Resource(b"http://x"),
                Real(100000.0),
                Integer(7)
            ]
        );
    }

    #[test]
    fn errors_do_not_panic() {
        for bad in [
            "'abc",
            "\"4F\"",
            "\"0G",
            ".T",
            "..",
            "#",
            "#99999999999999999999999",
            "1.E",
            "/* x",
            "+",
            "99999999999999999999",
            "<abc",
            "!",
            "#1A",
            "1.0E999",
            "\u{1}",
        ] {
            let mut l = Lexer::new(bad.as_bytes());
            let mut errored = false;
            for _ in 0..10 {
                match l.next_token() {
                    Err(_) => {
                        errored = true;
                        break;
                    }
                    Ok((_, Token::Eof)) => break,
                    Ok(_) => {}
                }
            }
            assert!(errored, "{bad}");
        }
    }
}
