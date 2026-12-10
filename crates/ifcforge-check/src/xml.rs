// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! A streaming XML 1.0 reader (with namespaces): start tags with their
//! attributes, end tags and text, read a buffer at a time from a byte
//! source, so that documents of any size use constant memory. It checks
//! well-formedness (matching tags, attribute syntax, references) and
//! reports the line of each problem; DOCTYPE declarations are skipped and
//! external entities are never loaded.

use std::fmt;

use ifcforge_step::ByteSource;

/// Deepest element nesting accepted.
pub const MAX_DEPTH: usize = 512;
/// Longest name, attribute value or text node accepted.
pub const MAX_TOKEN: usize = 1 << 28;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlError {
    pub offset: u64,
    pub line: u64,
    pub message: String,
}

impl fmt::Display for XmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attr {
    /// Qualified name, as written (`xsi:nil`).
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A start tag (`empty` for `<a/>`, which is followed by its `End`).
    Start {
        name: String,
        attrs: Vec<Attr>,
        empty: bool,
    },
    End {
        name: String,
    },
    /// Character data (entity references resolved, CDATA included);
    /// whitespace-only text between elements is reported too.
    Text(String),
    Eof,
}

/// The local part of a qualified name.
pub fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// The prefix of a qualified name (`""` when none).
pub fn prefix(name: &str) -> &str {
    match name.find(':') {
        Some(i) => &name[..i],
        None => "",
    }
}

pub struct XmlReader<'s, S: ?Sized> {
    src: &'s S,
    len: u64,
    buf: Vec<u8>,
    pos: usize,
    end: usize,
    /// Offset of `buf[0]` in the source.
    base: u64,
    line: u64,
    /// Open elements: name and how many namespace bindings they added.
    stack: Vec<(String, usize)>,
    /// Namespace bindings in scope: prefix (`""` for the default) and URI.
    ns: Vec<(String, String)>,
    /// `End` to report after an empty element.
    pending_end: Option<String>,
    seen_root: bool,
    done: bool,
}

impl<S: ?Sized> fmt::Debug for XmlReader<'_, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "XmlReader(line {})", self.line)
    }
}

impl<'s, S: ByteSource + ?Sized> XmlReader<'s, S> {
    pub fn new(src: &'s S) -> Self {
        // A UTF-8 byte order mark is not part of the document.
        let mut bom = [0u8; 3];
        let base = if src.len() >= 3
            && src.read_exact_at(0, &mut bom).is_ok()
            && bom == [0xEF, 0xBB, 0xBF]
        {
            3
        } else {
            0
        };
        Self {
            src,
            len: src.len(),
            buf: vec![0u8; 1 << 20],
            pos: 0,
            end: 0,
            base,
            line: 1,
            stack: Vec::new(),
            ns: vec![("xml".into(), "http://www.w3.org/XML/1998/namespace".into())],
            pending_end: None,
            seen_root: false,
            done: false,
        }
    }

    /// Byte offset of the next byte to read.
    pub fn offset(&self) -> u64 {
        self.base + self.pos as u64
    }

    pub fn line(&self) -> u64 {
        self.line
    }

    /// Depth of the open elements.
    pub fn depth(&self) -> usize {
        self.stack.len()
    }

    /// The namespace URI bound to `prefix` (`""`: the default namespace).
    pub fn namespace(&self, prefix: &str) -> Option<&str> {
        self.ns
            .iter()
            .rev()
            .find(|(p, _)| p == prefix)
            .map(|(_, u)| u.as_str())
    }

    fn error<T>(&self, message: impl Into<String>) -> Result<T, XmlError> {
        Err(XmlError {
            offset: self.offset(),
            line: self.line,
            message: message.into(),
        })
    }

    #[inline]
    fn fill(&mut self) -> Result<bool, XmlError> {
        if self.pos < self.end {
            return Ok(true);
        }
        self.base += self.end as u64;
        self.pos = 0;
        self.end = 0;
        if self.base >= self.len {
            return Ok(false);
        }
        let n = self.buf.len().min((self.len - self.base) as usize);
        match self.src.read_exact_at(self.base, &mut self.buf[..n]) {
            Ok(()) => {
                self.end = n;
                Ok(true)
            }
            Err(e) => self.error(format!("read error: {e}")),
        }
    }

    #[inline]
    fn peek(&mut self) -> Result<Option<u8>, XmlError> {
        if self.fill()? {
            Ok(Some(self.buf[self.pos]))
        } else {
            Ok(None)
        }
    }

    #[inline]
    fn bump(&mut self) -> Result<Option<u8>, XmlError> {
        if !self.fill()? {
            return Ok(None);
        }
        let b = self.buf[self.pos];
        self.pos += 1;
        if b == b'\n' {
            self.line += 1;
        }
        Ok(Some(b))
    }

    fn expect(&mut self, b: u8) -> Result<(), XmlError> {
        match self.bump()? {
            Some(x) if x == b => Ok(()),
            Some(x) => self.error(format!("expected '{}', found '{}'", b as char, x as char)),
            None => self.error(format!(
                "expected '{}' at the end of the document",
                b as char
            )),
        }
    }

    fn skip_space(&mut self) -> Result<(), XmlError> {
        while let Some(b) = self.peek()? {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.bump()?;
            } else {
                break;
            }
        }
        Ok(())
    }

    /// Skips up to and including `end`.
    fn skip_until(&mut self, end: &[u8], what: &str) -> Result<(), XmlError> {
        let mut matched = 0;
        loop {
            match self.bump()? {
                Some(b) => {
                    if b == end[matched] {
                        matched += 1;
                        if matched == end.len() {
                            return Ok(());
                        }
                    } else {
                        matched = usize::from(b == end[0]);
                    }
                }
                None => return self.error(format!("unterminated {what}")),
            }
        }
    }

    fn name(&mut self) -> Result<String, XmlError> {
        let mut out = Vec::new();
        while let Some(b) = self.peek()? {
            if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':') || b >= 0x80 {
                out.push(b);
                self.bump()?;
                if out.len() > 4096 {
                    return self.error("name too long");
                }
            } else {
                break;
            }
        }
        if out.is_empty() || out[0].is_ascii_digit() || matches!(out[0], b'-' | b'.') {
            return self.error("invalid name");
        }
        String::from_utf8(out).or_else(|_| self.error("name is not UTF-8"))
    }

    /// A reference after `&`, appended to `out`.
    fn reference(&mut self, out: &mut Vec<u8>) -> Result<(), XmlError> {
        let mut r = Vec::new();
        loop {
            match self.bump()? {
                Some(b';') => break,
                Some(b) if r.len() < 16 => r.push(b),
                _ => return self.error("invalid character or entity reference"),
            }
        }
        let c = match r.as_slice() {
            b"lt" => '<',
            b"gt" => '>',
            b"amp" => '&',
            b"quot" => '"',
            b"apos" => '\'',
            [b'#', b'x', hex @ ..] => std::str::from_utf8(hex)
                .ok()
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .and_then(char::from_u32)
                .map_or_else(|| self.error("invalid character reference"), Ok)?,
            [b'#', dec @ ..] => std::str::from_utf8(dec)
                .ok()
                .and_then(|d| d.parse().ok())
                .and_then(char::from_u32)
                .map_or_else(|| self.error("invalid character reference"), Ok)?,
            other => {
                return self.error(format!(
                    "unknown entity '&{};'",
                    String::from_utf8_lossy(other)
                ));
            }
        };
        let mut tmp = [0u8; 4];
        out.extend_from_slice(c.encode_utf8(&mut tmp).as_bytes());
        Ok(())
    }

    fn attr_value(&mut self) -> Result<String, XmlError> {
        let q = match self.bump()? {
            Some(q @ (b'"' | b'\'')) => q,
            _ => return self.error("attribute value without quotes"),
        };
        let mut out = Vec::new();
        loop {
            match self.bump()? {
                Some(b) if b == q => break,
                Some(b'&') => self.reference(&mut out)?,
                Some(b'<') => return self.error("'<' in an attribute value"),
                // Attribute value normalization (XML 1.0, 3.3.3).
                Some(b'\t' | b'\n' | b'\r') => out.push(b' '),
                Some(b) => out.push(b),
                None => return self.error("unterminated attribute value"),
            }
            if out.len() > MAX_TOKEN {
                return self.error("attribute value too long");
            }
        }
        String::from_utf8(out).or_else(|_| self.error("attribute value is not UTF-8"))
    }

    /// The next event.
    pub fn next_event(&mut self) -> Result<Event, XmlError> {
        if let Some(name) = self.pending_end.take() {
            self.close(&name)?;
            return Ok(Event::End { name });
        }
        if self.done {
            return Ok(Event::Eof);
        }
        loop {
            let Some(b) = self.peek()? else {
                if let Some((open, _)) = self.stack.last() {
                    return self.error(format!("the document ends inside <{open}>"));
                }
                if !self.seen_root {
                    return self.error("no root element");
                }
                self.done = true;
                return Ok(Event::Eof);
            };
            if b != b'<' {
                return self.text();
            }
            self.bump()?;
            match self.peek()? {
                Some(b'?') => self.skip_until(b"?>", "processing instruction")?,
                Some(b'!') => {
                    self.bump()?;
                    match self.peek()? {
                        Some(b'-') => {
                            self.expect(b'-')?;
                            self.expect(b'-')?;
                            self.skip_until(b"-->", "comment")?;
                        }
                        Some(b'[') => {
                            // CDATA.
                            for &c in b"[CDATA[" {
                                self.expect(c)?;
                            }
                            if self.stack.is_empty() {
                                return self.error("CDATA outside the root element");
                            }
                            let mut out = Vec::new();
                            let mut tail = 0;
                            loop {
                                let Some(c) = self.bump()? else {
                                    return self.error("unterminated CDATA section");
                                };
                                out.push(c);
                                tail = match (tail, c) {
                                    (_, b']') if tail < 2 => tail + 1,
                                    (2, b']') => 2,
                                    (2, b'>') => 3,
                                    _ => 0,
                                };
                                if tail == 3 {
                                    out.truncate(out.len() - 3);
                                    break;
                                }
                            }
                            return String::from_utf8(out)
                                .map(Event::Text)
                                .or_else(|_| self.error("CDATA is not UTF-8"));
                        }
                        _ => {
                            // DOCTYPE: skipped, with its internal subset.
                            let mut depth = 0i32;
                            loop {
                                match self.bump()? {
                                    Some(b'[') => depth += 1,
                                    Some(b']') => depth -= 1,
                                    Some(b'>') if depth <= 0 => break,
                                    Some(_) => {}
                                    None => return self.error("unterminated declaration"),
                                }
                            }
                        }
                    }
                }
                Some(b'/') => {
                    self.bump()?;
                    let name = self.name()?;
                    self.skip_space()?;
                    self.expect(b'>')?;
                    self.close(&name)?;
                    return Ok(Event::End { name });
                }
                _ => return self.start(),
            }
        }
    }

    fn close(&mut self, name: &str) -> Result<(), XmlError> {
        match self.stack.pop() {
            Some((open, bindings)) if open == name => {
                self.ns.truncate(self.ns.len() - bindings);
                Ok(())
            }
            Some((open, _)) => self.error(format!("</{name}> closes <{open}>")),
            None => self.error(format!("</{name}> without a start tag")),
        }
    }

    fn start(&mut self) -> Result<Event, XmlError> {
        if self.stack.is_empty() && self.seen_root {
            return self.error("content after the root element");
        }
        let name = self.name()?;
        let mut attrs = Vec::new();
        let empty;
        loop {
            let had_space = matches!(self.peek()?, Some(b' ' | b'\t' | b'\r' | b'\n'));
            self.skip_space()?;
            match self.peek()? {
                Some(b'/') => {
                    self.bump()?;
                    self.expect(b'>')?;
                    empty = true;
                    break;
                }
                Some(b'>') => {
                    self.bump()?;
                    empty = false;
                    break;
                }
                Some(_) => {
                    if !had_space {
                        return self.error("attributes must be separated by spaces");
                    }
                    let n = self.name()?;
                    self.skip_space()?;
                    self.expect(b'=')?;
                    self.skip_space()?;
                    let v = self.attr_value()?;
                    if attrs.iter().any(|a: &Attr| a.name == n) {
                        return self.error(format!("attribute '{n}' repeated"));
                    }
                    attrs.push(Attr { name: n, value: v });
                }
                None => return self.error("unterminated start tag"),
            }
        }
        let mut bindings = 0;
        for a in &attrs {
            if a.name == "xmlns" {
                self.ns.push((String::new(), a.value.clone()));
                bindings += 1;
            } else if let Some(p) = a.name.strip_prefix("xmlns:") {
                self.ns.push((p.to_string(), a.value.clone()));
                bindings += 1;
            }
        }
        let p = prefix(&name);
        if !p.is_empty() && self.namespace(p).is_none() {
            return self.error(format!("undeclared namespace prefix '{p}'"));
        }
        if self.stack.len() >= MAX_DEPTH {
            return self.error("elements nested too deeply");
        }
        self.seen_root = true;
        self.stack.push((name.clone(), bindings));
        if empty {
            self.pending_end = Some(name.clone());
        }
        Ok(Event::Start { name, attrs, empty })
    }

    fn text(&mut self) -> Result<Event, XmlError> {
        let mut out = Vec::new();
        while let Some(b) = self.peek()? {
            if b == b'<' {
                break;
            }
            self.bump()?;
            if b == b'&' {
                self.reference(&mut out)?;
            } else if b != b'\r' {
                out.push(b);
            }
            if out.len() > MAX_TOKEN {
                return self.error("text too long");
            }
        }
        if self.stack.is_empty() && out.iter().any(|b| !b.is_ascii_whitespace()) {
            return self.error("text outside the root element");
        }
        String::from_utf8(out)
            .map(Event::Text)
            .or_else(|_| self.error("text is not UTF-8"))
    }
}

/// The root element of a document (local name and namespace URI), from
/// its first bytes.
pub fn root_of(head: &[u8]) -> Option<(String, String)> {
    let mut r = XmlReader::new(head);
    loop {
        match r.next_event() {
            Ok(Event::Start { name, .. }) => {
                let ns = r.namespace(prefix(&name)).unwrap_or("").to_string();
                return Some((local(&name).to_string(), ns));
            }
            Ok(Event::Text(_)) => {}
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(doc: &str) -> Result<Vec<Event>, XmlError> {
        let mut r = XmlReader::new(doc.as_bytes());
        let mut out = Vec::new();
        loop {
            let e = r.next_event()?;
            if e == Event::Eof {
                return Ok(out);
            }
            if !matches!(&e, Event::Text(t) if t.trim().is_empty()) {
                out.push(e);
            }
        }
    }

    #[test]
    fn reads_elements_attributes_and_text() {
        let doc = "<?xml version='1.0'?>\n<!-- c --><!DOCTYPE a [<!ENTITY x 'y'>]>\n<a xmlns='urn:a' k=\"1 &amp; 2\"><b/><c>x&lt;y&#65;<![CDATA[<z>]]></c></a>";
        let e = events(doc).unwrap();
        assert_eq!(e.len(), 8);
        assert!(
            matches!(&e[0], Event::Start { name, attrs, .. } if name == "a" && attrs[1].value == "1 & 2")
        );
        assert!(matches!(&e[1], Event::Start { name, empty: true, .. } if name == "b"));
        assert!(matches!(&e[2], Event::End { .. }));
        assert!(matches!(&e[4], Event::Text(t) if t == "x<yA"));
        assert!(matches!(&e[5], Event::Text(t) if t == "<z>"));
        assert_eq!(root_of(doc.as_bytes()), Some(("a".into(), "urn:a".into())));
        let bom = format!("\u{feff}{doc}");
        assert_eq!(root_of(bom.as_bytes()), Some(("a".into(), "urn:a".into())));
    }

    #[test]
    fn malformed_documents_are_errors() {
        for doc in [
            "",
            "<a>",
            "<a></b>",
            "<a b='1' b='2'/>",
            "<a b=1/>",
            "<a>&nope;</a>",
            "<x:a/>",
            "<a/><b/>",
            "<a/>text",
            "<a><![CDATA[x</a>",
        ] {
            assert!(events(doc).is_err(), "{doc}");
        }
        let deep = "<a>".repeat(MAX_DEPTH + 1);
        assert!(events(&deep).is_err());
    }
}
