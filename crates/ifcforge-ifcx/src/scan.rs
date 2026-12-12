// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! A streaming reader of IFCX documents: it goes through a layer once,
//! from a [`ByteSource`], through a window of 64 KiB, and keeps of each
//! attribute value only where it is (offset and length), so that memory
//! does not grow with the size of the values (meshes above all). Values
//! are read back from the source when needed.
//!
//! The structure (header, schemas, the nodes of `data`) is checked as JSON;
//! the attribute values are only delimited here, and checked as JSON when
//! read.

use std::io;

use ifcforge_step::ByteSource;

/// Where a value is: its layer, offset and length in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loc {
    pub layer: u32,
    pub start: u64,
    pub len: u64,
}

/// One entry of `children` or `inherits`: a name and a path (`None`:
/// deleted).
pub type Link = (String, Option<String>);

/// A node of `data` as one layer gives it.
#[derive(Debug, Default)]
pub struct RawNode {
    pub path: String,
    pub children: Vec<Link>,
    pub inherits: Vec<Link>,
    /// Name and value (`None`: `null`, deleted).
    pub attributes: Vec<(String, Option<Loc>)>,
}

/// What a layer says besides its nodes.
#[derive(Debug)]
pub enum Event {
    /// The header (JSON text).
    Header(String),
    /// A value description: name and the JSON text of the schema entry.
    Schema(String, String),
    Node(RawNode),
}

/// Strings longer than this (paths, names, a header) are refused: they
/// would be read into memory whole.
const MAX_STRING: usize = 1 << 20;
/// Nesting deeper than this, in a value, is refused.
const MAX_DEPTH: usize = 512;
const WINDOW: usize = 64 << 10;

/// Reads one layer, giving each part of it to `f` as it comes.
pub fn scan(
    source: &dyn ByteSource,
    layer: u32,
    f: &mut dyn FnMut(Event) -> Result<(), String>,
) -> Result<(), String> {
    let mut s = Scanner::new(source, layer);
    s.document(f)
        .map_err(|e| format!("{e} (at byte {})", s.pos))
}

/// Reads the value at `loc` from `source` as text.
pub fn text_at(source: &dyn ByteSource, loc: Loc) -> io::Result<String> {
    let len = usize::try_from(loc.len)
        .map_err(|_| io::Error::other("a value too large for this platform"))?;
    let mut buf = Vec::new();
    buf.try_reserve_exact(len)
        .map_err(|_| io::Error::other("a value too large for the memory available"))?;
    buf.resize(len, 0);
    source.read_exact_at(loc.start, &mut buf)?;
    String::from_utf8(buf).map_err(|_| io::Error::other("a value that is not UTF-8"))
}

struct Scanner<'s> {
    src: &'s dyn ByteSource,
    layer: u32,
    len: u64,
    buf: Vec<u8>,
    /// Offset of `buf[0]` in the source.
    base: u64,
    pos: u64,
}

type R<T> = Result<T, String>;

impl<'s> Scanner<'s> {
    fn new(src: &'s dyn ByteSource, layer: u32) -> Self {
        Scanner {
            src,
            layer,
            len: src.len(),
            buf: Vec::new(),
            base: 0,
            pos: 0,
        }
    }

    fn peek(&mut self) -> R<Option<u8>> {
        if self.pos >= self.len {
            return Ok(None);
        }
        let end = self.base + self.buf.len() as u64;
        if self.pos < self.base || self.pos >= end {
            let n = (self.len - self.pos).min(WINDOW as u64) as usize;
            self.buf.resize(n, 0);
            self.src
                .read_exact_at(self.pos, &mut self.buf)
                .map_err(|e| format!("cannot read the file: {e}"))?;
            self.base = self.pos;
        }
        Ok(Some(self.buf[(self.pos - self.base) as usize]))
    }

    fn next(&mut self) -> R<u8> {
        let b = self.peek()?.ok_or("the document ends too early")?;
        self.pos += 1;
        Ok(b)
    }

    fn ws(&mut self) -> R<()> {
        while let Some(b) = self.peek()? {
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
        Ok(())
    }

    /// The next byte after white space, not consumed.
    fn look(&mut self) -> R<u8> {
        self.ws()?;
        self.peek()?
            .ok_or_else(|| "the document ends too early".into())
    }

    fn expect(&mut self, c: u8) -> R<()> {
        let b = self.look()?;
        if b != c {
            return Err(format!("'{}' expected, '{}' found", c as char, b as char));
        }
        self.pos += 1;
        Ok(())
    }

    fn literal(&mut self, word: &[u8]) -> R<()> {
        for &w in word {
            if self.next()? != w {
                return Err("a literal (true, false, null) expected".into());
            }
        }
        Ok(())
    }

    fn document(&mut self, f: &mut dyn FnMut(Event) -> R<()>) -> R<()> {
        // A byte order mark.
        if self.peek()? == Some(0xEF) {
            self.literal(b"\xEF\xBB\xBF")?;
        }
        self.object(&mut |s, key| match key.as_str() {
            "header" => {
                let loc = s.value()?;
                let text = s.small(loc)?;
                f(Event::Header(text))
            }
            "schemas" => s.object(&mut |s, name| {
                let loc = s.value()?;
                let text = s.small(loc)?;
                f(Event::Schema(name, text))
            }),
            "data" => s.array(&mut |s| {
                let node = s.node()?;
                f(Event::Node(node))
            }),
            _ => s.value().map(|_| ()),
        })?;
        self.ws()?;
        match self.peek()? {
            None => Ok(()),
            Some(_) => Err("text after the document".into()),
        }
    }

    fn node(&mut self) -> R<RawNode> {
        let mut n = RawNode::default();
        let mut has_path = false;
        self.object(&mut |s, key| {
            match key.as_str() {
                "path" => {
                    n.path = s.string()?;
                    has_path = true;
                }
                "children" => n.children = s.links()?,
                "inherits" => n.inherits = s.links()?,
                "attributes" => {
                    if s.null()? {
                        return Ok(());
                    }
                    s.object(&mut |s, name| {
                        let loc = s.value()?;
                        let deleted = loc.len == 4 && s.is_null_at(loc)?;
                        n.attributes.push((name, (!deleted).then_some(loc)));
                        Ok(())
                    })?
                }
                _ => {
                    s.value()?;
                }
            }
            Ok(())
        })?;
        if !has_path {
            return Err("a node without a path".into());
        }
        Ok(n)
    }

    fn links(&mut self) -> R<Vec<Link>> {
        let mut out = Vec::new();
        if self.null()? {
            return Ok(out);
        }
        self.object(&mut |s, name| {
            let path = if s.null()? { None } else { Some(s.string()?) };
            out.push((name, path));
            Ok(())
        })?;
        Ok(out)
    }

    /// Consumes `null` when it comes next.
    fn null(&mut self) -> R<bool> {
        if self.look()? == b'n' {
            self.literal(b"null")?;
            return Ok(true);
        }
        Ok(false)
    }

    fn is_null_at(&mut self, loc: Loc) -> R<bool> {
        let mut b = [0u8; 4];
        self.src
            .read_exact_at(loc.start, &mut b)
            .map_err(|e| format!("cannot read the file: {e}"))?;
        Ok(&b == b"null")
    }

    /// An object, giving each key to `f`, which reads its value.
    fn object(&mut self, f: &mut dyn FnMut(&mut Self, String) -> R<()>) -> R<()> {
        self.expect(b'{')?;
        if self.look()? == b'}' {
            self.pos += 1;
            return Ok(());
        }
        loop {
            if self.look()? != b'"' {
                return Err("a key expected".into());
            }
            let key = self.string()?;
            self.expect(b':')?;
            f(self, key)?;
            match self.look()? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    return Ok(());
                }
                b => return Err(format!("',' or '}}' expected, '{}' found", b as char)),
            }
        }
    }

    fn array(&mut self, f: &mut dyn FnMut(&mut Self) -> R<()>) -> R<()> {
        self.expect(b'[')?;
        if self.look()? == b']' {
            self.pos += 1;
            return Ok(());
        }
        loop {
            f(self)?;
            match self.look()? {
                b',' => self.pos += 1,
                b']' => {
                    self.pos += 1;
                    return Ok(());
                }
                b => return Err(format!("',' or ']' expected, '{}' found", b as char)),
            }
        }
    }

    /// A string, decoded.
    fn string(&mut self) -> R<String> {
        self.expect(b'"')?;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let b = self.next()?;
            match b {
                b'"' => break,
                b'\\' => {
                    let e = self.next()?;
                    let c = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let hi = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&hi) {
                                self.literal(b"\\u")?;
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return Err("an unpaired surrogate in a string".into());
                                }
                                0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                            } else {
                                hi
                            };
                            char::from_u32(code).ok_or("an invalid escape in a string")?
                        }
                        _ => return Err("an invalid escape in a string".into()),
                    };
                    let mut tmp = [0u8; 4];
                    out.extend_from_slice(c.encode_utf8(&mut tmp).as_bytes());
                }
                0..=0x1F => return Err("a control character in a string".into()),
                _ => out.push(b),
            }
            if out.len() > MAX_STRING {
                return Err("a string longer than 1 MiB".into());
            }
        }
        String::from_utf8(out).map_err(|_| "a string that is not UTF-8".into())
    }

    fn hex4(&mut self) -> R<u32> {
        let mut v = 0u32;
        for _ in 0..4 {
            let d = (self.next()? as char)
                .to_digit(16)
                .ok_or("an invalid \\u escape")?;
            v = v * 16 + d;
        }
        Ok(v)
    }

    /// Passes over one value, giving where it is.
    fn value(&mut self) -> R<Loc> {
        self.ws()?;
        let start = self.pos;
        let mut depth: Vec<u8> = Vec::new();
        loop {
            let b = self.next()?;
            match b {
                b'"' => {
                    // To the closing quote.
                    loop {
                        match self.next()? {
                            b'"' => break,
                            b'\\' => {
                                self.next()?;
                            }
                            _ => {}
                        }
                    }
                }
                b'{' | b'[' => {
                    if depth.len() >= MAX_DEPTH {
                        return Err("a value nested more than 512 levels deep".into());
                    }
                    depth.push(if b == b'{' { b'}' } else { b']' });
                }
                b'}' | b']' => {
                    if depth.pop() != Some(b) {
                        return Err(format!("an unexpected '{}'", b as char));
                    }
                }
                b' ' | b'\t' | b'\n' | b'\r' | b',' | b':' if !depth.is_empty() => {}
                _ if depth.is_empty() => {
                    // A number or literal: to its end.
                    if !(b == b'-' || b.is_ascii_alphanumeric()) {
                        return Err(format!("a value expected, '{}' found", b as char));
                    }
                    while let Some(c) = self.peek()? {
                        if c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'+') {
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                }
                _ => {}
            }
            if depth.is_empty() {
                return Ok(Loc {
                    layer: self.layer,
                    start,
                    len: self.pos - start,
                });
            }
        }
    }

    /// A small value (header, schema entry) read as text.
    fn small(&mut self, loc: Loc) -> R<String> {
        if loc.len > MAX_STRING as u64 {
            return Err("a header or schema entry longer than 1 MiB".into());
        }
        text_at(self.src, loc).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(text: &str) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        let bytes = text.as_bytes().to_vec();
        scan(&bytes, 0, &mut |e| {
            out.push(match e {
                Event::Header(h) => format!("header {h}"),
                Event::Schema(n, t) => format!("schema {n} {t}"),
                Event::Node(n) => {
                    let attrs: Vec<String> = n
                        .attributes
                        .iter()
                        .map(|(k, l)| match l {
                            Some(l) => format!(
                                "{k}={}",
                                &text[l.start as usize..(l.start + l.len) as usize]
                            ),
                            None => format!("{k}=null"),
                        })
                        .collect();
                    format!(
                        "node {} {:?} {:?} {}",
                        n.path,
                        n.children,
                        n.inherits,
                        attrs.join(",")
                    )
                }
            });
            Ok(())
        })?;
        Ok(out)
    }

    #[test]
    fn reads_the_structure_and_delimits_values() {
        let t = "\u{FEFF}{\"header\":{\"id\":\"a\"},\"imports\":[{\"uri\":\"x\"}],\"schemas\":{\"k::a\":{\"value\":{\"dataType\":\"Real\"}}},\n\"data\":[{\"attributes\":{\"k::a\":-1.5e3,\"k::b\":\"t\\\"]}\",\"k::c\":null,\"k::d\":{\"x\":[1,{\"y\":\"}\"}]}},\"path\":\"p\\u00e8\",\"children\":{\"c\":\"q\",\"d\":null}}]}";
        let e = events(t).unwrap();
        assert_eq!(e[0], "header {\"id\":\"a\"}");
        assert_eq!(e[1], "schema k::a {\"value\":{\"dataType\":\"Real\"}}");
        assert_eq!(
            e[2],
            "node pè [(\"c\", Some(\"q\")), (\"d\", None)] [] k::a=-1.5e3,k::b=\"t\\\"]}\",k::c=null,k::d={\"x\":[1,{\"y\":\"}\"}]}"
        );
    }

    #[test]
    fn malformed_documents_fail() {
        for t in [
            "",
            "[1,2",
            "{\"data\":[{\"path\":\"a\"}]",
            "{\"data\":[{\"attributes\":{}}]}",
            "{\"data\":[{\"path\":\"a\",\"attributes\":{\"x\":[1,2}}]}",
            "{\"data\":[]} x",
            "{\"data\":[{\"path\":\"\\ud800\"}]}",
        ] {
            assert!(events(t).is_err(), "{t}");
        }
        let deep = format!(
            "{{\"data\":[{{\"path\":\"a\",\"attributes\":{{\"x\":{}}}}}]}}",
            "[".repeat(600)
        );
        assert!(events(&deep).is_err());
    }
}
