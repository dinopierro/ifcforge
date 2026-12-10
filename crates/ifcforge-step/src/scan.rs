// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Streaming statement splitter.
//!
//! A Part 21 file is a sequence of statements ended by `;`. The scanner
//! finds their boundaries chunk by chunk, skipping strings and comments,
//! and keeps only the first bytes of each statement (enough for `#id=NAME(`
//! or a section keyword). Its state is a few bytes, so a file of any size
//! is split with constant memory; chunk boundaries can fall anywhere.

/// Bytes of a statement kept to identify it (white space and comments
/// removed): `#` + 20 digits + `=` + a name of up to 230 characters + `(`.
pub(crate) const HEAD_LEN: usize = 256;

/// A complete statement.
#[derive(Debug, Clone)]
pub(crate) struct Statement<'a> {
    /// Offset of its first byte.
    pub start: u64,
    /// Offset just past its `;`.
    pub end: u64,
    /// First non-blank bytes, up to and including the first `(` (or `;`),
    /// at most [`HEAD_LEN`].
    pub head: &'a [u8],
}

/// What a scanner left open at the end of the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unterminated {
    Statement(u64),
    String(u64),
    Comment(u64),
    Signature(u64),
}

/// What to do after a statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flow {
    Continue,
    Stop,
    /// The statement opened a SIGNATURE section: skip raw bytes up to
    /// `ENDSEC;` (its content is not Part 21 syntax), then report that
    /// `ENDSEC;` as a statement.
    Signature,
}

#[derive(Debug)]
pub(crate) struct Scanner {
    in_statement: bool,
    start: u64,
    head: [u8; HEAD_LEN],
    head_len: usize,
    head_done: bool,
    in_string: bool,
    string_start: u64,
    in_comment: bool,
    comment_start: u64,
    /// The previous byte (inside a comment) was `*`.
    star: bool,
    /// A `/` outside strings and comments waits for the next byte.
    slash: Option<u64>,
    /// Raw signature content: looking for `ENDSEC;`.
    signature: Option<(u64, usize)>,
}

const ENDSEC: &[u8] = b"ENDSEC;";

impl Scanner {
    pub(crate) fn new() -> Self {
        Self {
            in_statement: false,
            start: 0,
            head: [0; HEAD_LEN],
            head_len: 0,
            head_done: false,
            in_string: false,
            string_start: 0,
            in_comment: false,
            comment_start: 0,
            star: false,
            slash: None,
            signature: None,
        }
    }

    /// Feeds `chunk`, which starts at `offset`. `emit` is called for each
    /// complete statement and says how to go on.
    pub(crate) fn feed(
        &mut self,
        chunk: &[u8],
        offset: u64,
        emit: &mut dyn FnMut(Statement<'_>) -> Flow,
    ) -> bool {
        let mut i = 0;
        while i < chunk.len() {
            if let Some((start, matched)) = self.signature {
                let b = chunk[i];
                let m = if b == ENDSEC[matched] {
                    matched + 1
                } else {
                    usize::from(b == ENDSEC[0])
                };
                i += 1;
                if m == ENDSEC.len() {
                    self.signature = None;
                    let end = offset + i as u64;
                    let st = Statement {
                        start: end - ENDSEC.len() as u64,
                        end,
                        head: ENDSEC,
                    };
                    if !self.after(emit(st), end) {
                        return false;
                    }
                } else {
                    self.signature = Some((start, m));
                }
                continue;
            }
            if self.in_comment {
                let b = chunk[i];
                if self.star && b == b'/' {
                    self.in_comment = false;
                    self.star = false;
                } else {
                    self.star = b == b'*';
                }
                i += 1;
                continue;
            }
            if self.in_string {
                match chunk[i..].iter().position(|&b| b == b'\'') {
                    Some(p) => {
                        i += p + 1;
                        self.in_string = false;
                    }
                    None => i = chunk.len(),
                }
                continue;
            }
            if let Some(slash_at) = self.slash.take() {
                if chunk[i] == b'*' {
                    self.in_comment = true;
                    self.comment_start = slash_at;
                    self.star = false;
                    i += 1;
                    continue;
                }
                self.plain(b'/', slash_at);
            }
            // Tight loops over ordinary bytes; they stop at `;`, `'` and `/`.
            let rest = &chunk[i..];
            let mut k = 0;
            while k < rest.len() && !(self.in_statement && self.head_done) {
                let b = rest[k];
                match b {
                    b';' | b'\'' | b'/' => break,
                    b' ' | b'\t' | b'\r' | b'\n' => {}
                    _ => self.plain(b, offset + (i + k) as u64),
                }
                k += 1;
            }
            if self.in_statement && self.head_done {
                k += rest[k..]
                    .iter()
                    .position(|&b| matches!(b, b';' | b'\'' | b'/'))
                    .unwrap_or(rest.len() - k);
            }
            i += k;
            if i == chunk.len() {
                break;
            }
            let b = chunk[i];
            let at = offset + i as u64;
            i += 1;
            match b {
                b'/' => self.slash = Some(at),
                b'\'' => {
                    self.plain(b, at);
                    self.in_string = true;
                    self.string_start = at;
                }
                _ => {
                    // `;`
                    self.plain(b, at);
                    self.in_statement = false;
                    let st = Statement {
                        start: self.start,
                        end: at + 1,
                        head: &self.head[..self.head_len],
                    };
                    let flow = emit(st);
                    if !self.after(flow, at + 1) {
                        return false;
                    }
                }
            }
        }
        true
    }

    fn after(&mut self, flow: Flow, end: u64) -> bool {
        match flow {
            Flow::Continue => true,
            Flow::Stop => false,
            Flow::Signature => {
                self.signature = Some((end, 0));
                true
            }
        }
    }

    /// A byte outside strings and comments that is not white space.
    #[inline(always)]
    fn plain(&mut self, b: u8, at: u64) {
        if !self.in_statement {
            self.in_statement = true;
            self.start = at;
            self.head_len = 0;
            self.head_done = false;
        }
        if !self.head_done {
            self.head[self.head_len] = b;
            self.head_len += 1;
            if b == b'(' || b == b';' || b == b'\'' || self.head_len == HEAD_LEN {
                self.head_done = true;
            }
        }
    }

    /// What is still open once the input has ended.
    pub(crate) fn finish(&self) -> Option<Unterminated> {
        if let Some((start, _)) = self.signature {
            Some(Unterminated::Signature(start))
        } else if self.in_string {
            Some(Unterminated::String(self.string_start))
        } else if self.in_comment {
            Some(Unterminated::Comment(self.comment_start))
        } else if self.in_statement {
            Some(Unterminated::Statement(self.start))
        } else {
            self.slash.map(Unterminated::Statement)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(src: &[u8], chunk: usize) -> (Vec<(u64, u64, String)>, Option<Unterminated>) {
        let mut s = Scanner::new();
        let mut out = Vec::new();
        for (n, c) in src.chunks(chunk).enumerate() {
            s.feed(c, (n * chunk) as u64, &mut |st| {
                let flow = if st.head == b"SIGNATURE;" {
                    Flow::Signature
                } else {
                    Flow::Continue
                };
                out.push((
                    st.start,
                    st.end,
                    String::from_utf8_lossy(st.head).into_owned(),
                ));
                flow
            });
        }
        (out, s.finish())
    }

    #[test]
    fn boundaries_survive_any_chunking() {
        let src = b"ISO-10303-21;\n/* a; 'b' */ HEADER ;\n#1 = IFCX ( 'a;'';' , /*;*/ (1,2) ) ;\
#2=(A()B('x'));SIGNATURE;raw ; ' text ENDSE ENDSEC;END-ISO-10303-21;";
        let (whole, rest) = split(src, src.len());
        assert_eq!(rest, None);
        let heads: Vec<&str> = whole.iter().map(|s| s.2.as_str()).collect();
        assert_eq!(
            heads,
            [
                "ISO-10303-21;",
                "HEADER;",
                "#1=IFCX(",
                "#2=(",
                "SIGNATURE;",
                "ENDSEC;",
                "END-ISO-10303-21;"
            ]
        );
        assert_eq!(
            &src[whole[2].0 as usize..whole[2].1 as usize],
            b"#1 = IFCX ( 'a;'';' , /*;*/ (1,2) ) ;"
        );
        for chunk in 1..40 {
            assert_eq!(split(src, chunk).0, whole, "chunk {chunk}");
        }
    }

    #[test]
    fn unterminated_input() {
        assert_eq!(split(b"#1=X('ab", 3).1, Some(Unterminated::String(5)));
        assert_eq!(split(b"#1=X(1) /* x", 3).1, Some(Unterminated::Comment(8)));
        assert_eq!(split(b"#1=X(1)", 3).1, Some(Unterminated::Statement(0)));
        assert_eq!(
            split(b"SIGNATURE; abc", 4).1,
            Some(Unterminated::Signature(10))
        );
        // A `;` ends a statement even with unbalanced parentheses: decoding
        // reports them, and the next statement is still found.
        assert_eq!(split(b"#1=X((1);#2=Y();", 5).0.len(), 2);
    }
}
