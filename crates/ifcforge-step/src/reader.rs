// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Opening a Part 21 file: one streaming pass splits it into statements,
//! parses the header and the small edition 3 sections, and builds a compact
//! index of the entity instances. Instances are decoded only on request.

use std::collections::HashMap;
use std::fmt;
use std::io;

use crate::header::Header;
use crate::lexer::Token;
use crate::scan::{Flow, HEAD_LEN, Scanner, Statement, Unterminated};
use crate::source::ByteSource;
use crate::spill::{Fixed, SpillFactory, SpillVec, Stash};
use crate::value::{DecodeError, Instance, Parser, Record, Value, decode_instance, upper};

/// How to read a file.
#[derive(Debug, Clone)]
pub struct ReadOptions {
    /// Reject any deviation from ISO 10303-21 instead of reporting it and
    /// reading what is possible.
    pub strict: bool,
    /// Bytes read at a time while scanning.
    pub chunk_size: usize,
    /// Longest statement accepted, in bytes.
    pub max_statement_len: u64,
    /// Diagnostics kept in memory; further ones are only counted.
    pub max_diagnostics: usize,
    /// Bytes of the instance index kept in memory (`None`: no limit). The
    /// rest goes to a store made by `spill`. The index takes 16 bytes per
    /// instance, plus 4 when the ids are not in ascending order.
    pub memory_budget: Option<usize>,
    /// Makes the store for the part of the index beyond the budget: a
    /// temporary file by default where there is a file system; in a browser,
    /// a store over an OPFS file given by the host.
    pub spill: Option<SpillFactory>,
    /// Called with the bytes scanned so far, after each chunk.
    pub progress: Option<crate::source::Progress>,
}

impl Default for ReadOptions {
    fn default() -> Self {
        Self {
            strict: false,
            chunk_size: 1 << 20,
            max_statement_len: 1 << 28,
            max_diagnostics: 1000,
            memory_budget: None,
            spill: default_spill(),
            progress: None,
        }
    }
}

/// Temporary files where the platform has a file system.
fn default_spill() -> Option<SpillFactory> {
    if cfg!(any(unix, windows)) {
        Some(SpillFactory::temp_files())
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Warning,
    Error,
}

/// A problem in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    /// Byte offset in the file.
    pub offset: u64,
    /// The entity instance concerned, if any.
    pub instance: Option<u64>,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sev = match self.severity {
            Severity::Warning => "warning",
            Severity::Error => "error",
        };
        match self.instance {
            Some(id) => write!(f, "{sev} at byte {} (#{id}): {}", self.offset, self.message),
            None => write!(f, "{sev} at byte {}: {}", self.offset, self.message),
        }
    }
}

/// Diagnostics, kept up to a limit and counted beyond it.
#[derive(Debug, Clone, Default)]
pub struct Diagnostics {
    pub list: Vec<Diagnostic>,
    pub errors: u64,
    pub warnings: u64,
    limit: usize,
}

impl Diagnostics {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            ..Self::default()
        }
    }

    pub fn push(&mut self, d: Diagnostic) {
        match d.severity {
            Severity::Error => self.errors += 1,
            Severity::Warning => self.warnings += 1,
        }
        if self.list.len() < self.limit {
            self.list.push(d);
        }
    }

    /// Diagnostics counted but not kept.
    pub fn dropped(&self) -> u64 {
        self.errors + self.warnings - self.list.len() as u64
    }
}

/// Why a file cannot be read at all.
#[derive(Debug)]
pub enum ReadError {
    Io(io::Error),
    /// Not a Part 21 file (the message says what it looks like).
    NotPart21(String),
    /// Strict mode: the first error found.
    Invalid(Diagnostic),
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::Io(e) => write!(f, "{e}"),
            ReadError::NotPart21(m) => write!(f, "{m}"),
            ReadError::Invalid(d) => write!(f, "{d}"),
        }
    }
}

impl std::error::Error for ReadError {}

impl From<io::Error> for ReadError {
    fn from(e: io::Error) -> Self {
        ReadError::Io(e)
    }
}

/// A DATA section (several in edition 3, each with its own schema).
#[derive(Debug, Clone, PartialEq)]
pub struct DataSection {
    /// Name given by `DATA('name', ...)` (edition 3).
    pub name: Option<String>,
    /// Schemas governing the section; empty for the default (FILE_SCHEMA).
    pub schemas: Vec<String>,
    /// Index of its first instance in file order.
    pub first: usize,
    /// Number of instances.
    pub count: usize,
}

/// `<name> = value;` in an ANCHOR section (edition 3).
#[derive(Debug, Clone, PartialEq)]
pub struct Anchor {
    pub name: String,
    pub value: Value,
}

/// `#12 = <uri>;` in a REFERENCE section (edition 3).
#[derive(Debug, Clone, PartialEq)]
pub struct ExternalReference {
    pub name: Value,
    pub uri: String,
}

/// Type index marking a complex instance.
pub const COMPLEX: u32 = 0xFF_FFFF;
const TYPE_BITS: u32 = 24;
const OFFSET_LIMIT: u64 = 1 << (64 - TYPE_BITS);
/// Id stored when the real id does not fit in 32 bits.
const BIG_ID: u32 = u32::MAX;

/// One indexed instance: 16 bytes.
#[derive(Debug, Clone, Copy, Default)]
struct Entry {
    /// Offset in the file (40 bits) and type index (24 bits).
    offset_type: u64,
    len: u32,
    id: u32,
}

impl Entry {
    fn offset(&self) -> u64 {
        self.offset_type >> TYPE_BITS
    }

    fn type_index(&self) -> u32 {
        (self.offset_type & u64::from(COMPLEX)) as u32
    }
}

impl Fixed for Entry {
    const SIZE: usize = 16;
    fn put(self, out: &mut [u8]) {
        self.offset_type.put(&mut out[..8]);
        self.len.put(&mut out[8..12]);
        self.id.put(&mut out[12..16]);
    }
    fn take(b: &[u8]) -> Self {
        Self {
            offset_type: u64::take(&b[..8]),
            len: u32::take(&b[8..12]),
            id: u32::take(&b[12..16]),
        }
    }
}

/// An opened Part 21 file.
#[derive(Debug)]
pub struct StepFile<S> {
    source: S,
    options: ReadOptions,
    pub header: Header,
    pub sections: Vec<DataSection>,
    pub anchors: Vec<Anchor>,
    pub references: Vec<ExternalReference>,
    /// Byte ranges of SIGNATURE sections.
    pub signatures: Vec<(u64, u64)>,
    pub diagnostics: Diagnostics,
    entries: SpillVec<Entry>,
    /// Ids that do not fit in 32 bits, by entry index.
    big_ids: HashMap<u32, u64>,
    /// Entry indices sorted by id; `None` when the file is already sorted.
    by_id: Option<Stash<u32>>,
    types: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Section {
    /// Before `ISO-10303-21;`.
    Start,
    /// After it, expecting `HEADER;`.
    Magic,
    Header,
    /// Between sections.
    Between,
    Data,
    Anchor,
    Reference,
    Signature,
    End,
}

/// What a statement head says.
enum Head<'a> {
    Instance { id: u64, name: Option<&'a [u8]> },
    Keyword { name: &'a [u8], open: bool },
    Other,
}

fn parse_head(head: &[u8]) -> Head<'_> {
    if let Some(rest) = head.strip_prefix(b"#") {
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 || rest.get(digits) != Some(&b'=') {
            return Head::Other;
        }
        let Some(id) = std::str::from_utf8(&rest[..digits])
            .ok()
            .and_then(|s| s.parse().ok())
        else {
            return Head::Other;
        };
        let body = &rest[digits + 1..];
        let name = match body.first() {
            Some(b'(') => None,
            _ => match body.iter().position(|&b| b == b'(') {
                Some(p) if p > 0 => Some(&body[..p]),
                _ => return Head::Other,
            },
        };
        return Head::Instance { id, name };
    }
    let n = head
        .iter()
        .take_while(|&&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'!')
        .count();
    match head.get(n) {
        Some(b'(') if n > 0 => Head::Keyword {
            name: &head[..n],
            open: true,
        },
        Some(b';') if n > 0 => Head::Keyword {
            name: &head[..n],
            open: false,
        },
        _ => Head::Other,
    }
}

/// FNV-1a: type names are short and trusted to be few, so a simple hash
/// beats SipHash on the per-instance lookup.
#[derive(Default)]
struct Fnv(u64);

impl std::hash::Hasher for Fnv {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        let mut h = if self.0 == 0 {
            0xcbf2_9ce4_8422_2325
        } else {
            self.0
        };
        for &b in bytes {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
        self.0 = h;
    }
}

type FnvMap<K, V> = HashMap<K, V, std::hash::BuildHasherDefault<Fnv>>;

/// State while opening.
struct Opening<'s, S: ByteSource> {
    file: &'s mut StepFile<S>,
    section: Section,
    type_lookup: FnvMap<Vec<u8>, u32>,
    last_id: Option<u64>,
    sorted: bool,
    fatal: Option<ReadError>,
}

impl<S: ByteSource> StepFile<S> {
    /// Opens a file: scans it once, keeping only the index in memory.
    pub fn open(source: S, options: ReadOptions) -> Result<Self, ReadError> {
        let entries = SpillVec::new(options.memory_budget, options.spill.clone());
        let mut file = StepFile {
            source,
            diagnostics: Diagnostics::new(options.max_diagnostics),
            options,
            header: Header::default(),
            sections: Vec::new(),
            anchors: Vec::new(),
            references: Vec::new(),
            signatures: Vec::new(),
            entries,
            big_ids: HashMap::new(),
            by_id: None,
            types: Vec::new(),
        };
        let mut o = Opening {
            file: &mut file,
            section: Section::Start,
            type_lookup: FnvMap::default(),
            last_id: None,
            sorted: true,
            fatal: None,
        };
        o.sniff()?;
        o.scan()?;
        if o.fatal.is_none() {
            o.finish();
        }
        match o.fatal.take() {
            Some(e) => Err(e),
            None => Ok(file),
        }
    }
}

impl<S: ByteSource> Opening<'_, S> {
    fn report(&mut self, severity: Severity, offset: u64, instance: Option<u64>, message: String) {
        let d = Diagnostic {
            severity,
            offset,
            instance,
            message,
        };
        if severity == Severity::Error && self.file.options.strict && self.fatal.is_none() {
            self.fatal = Some(ReadError::Invalid(d.clone()));
        }
        self.file.diagnostics.push(d);
    }

    /// Recognizes other formats before scanning.
    fn sniff(&mut self) -> Result<(), ReadError> {
        let mut buf = [0u8; 64];
        let n = self.file.source.read_at(0, &mut buf)?;
        let start = &buf[..n];
        let trimmed: &[u8] = {
            let skip = start
                .iter()
                .take_while(|b| {
                    b.is_ascii_whitespace() || **b == 0xEF || **b == 0xBB || **b == 0xBF
                })
                .count();
            &start[skip..]
        };
        let what = if start.starts_with(b"PK\x03\x04") {
            Some("a ZIP archive (ifcZIP): compressed files are not supported yet")
        } else if trimmed.starts_with(b"<") {
            Some("an XML document (ifcXML), not a Part 21 file")
        } else if trimmed.starts_with(b"{") || trimmed.starts_with(b"[") {
            Some(
                "a JSON document (IFC5/IFCX or ifcJSON), not a Part 21 file: IFCX is read by `convert`, the viewer and the APIs",
            )
        } else if n == 0 {
            Some("an empty file")
        } else {
            None
        };
        match what {
            Some(w) => Err(ReadError::NotPart21(format!("this is {w}"))),
            None => Ok(()),
        }
    }

    fn scan(&mut self) -> Result<(), ReadError> {
        let len = self.file.source.len();
        let chunk_size = self.file.options.chunk_size.max(1);
        let mut buf = vec![0u8; chunk_size];
        let mut scanner = Scanner::new();
        let mut offset = 0u64;
        while offset < len {
            let want = (len - offset).min(chunk_size as u64) as usize;
            self.file.source.read_exact_at(offset, &mut buf[..want])?;
            let go_on = scanner.feed(&buf[..want], offset, &mut |st| self.statement(st));
            if !go_on {
                return Ok(());
            }
            offset += want as u64;
            if let Some(p) = &self.file.options.progress {
                p.call(offset);
            }
        }
        if let Some(open) = scanner.finish() {
            let (at, what) = match open {
                Unterminated::Statement(a) => (a, "a statement (no ';')"),
                Unterminated::String(a) => (a, "a string"),
                Unterminated::Comment(a) => (a, "a comment"),
                Unterminated::Signature(a) => (a, "a SIGNATURE section (no ENDSEC)"),
            };
            self.report(
                Severity::Error,
                at,
                None,
                format!("the file ends inside {what}"),
            );
        }
        Ok(())
    }

    fn read_statement(&mut self, st: &Statement<'_>) -> Option<Vec<u8>> {
        let len = st.end - st.start;
        if len > self.file.options.max_statement_len {
            self.report(
                Severity::Error,
                st.start,
                None,
                format!("statement of {len} bytes exceeds the limit"),
            );
            return None;
        }
        let mut bytes = vec![0u8; len as usize];
        match self.file.source.read_exact_at(st.start, &mut bytes) {
            Ok(()) => Some(bytes),
            Err(e) => {
                self.fatal = Some(ReadError::Io(e));
                None
            }
        }
    }

    /// Handles one statement.
    fn statement(&mut self, st: Statement<'_>) -> Flow {
        if self.fatal.is_some() {
            return Flow::Stop;
        }
        let head = parse_head(st.head);
        let keyword = match &head {
            Head::Keyword { name, open } => Some((upper(name), *open)),
            _ => None,
        };
        let kw = keyword.as_ref().map(|(k, o)| (k.as_str(), *o));
        match (self.section, kw) {
            (Section::Start, Some(("ISO-10303-21", false))) => self.section = Section::Magic,
            (Section::Start, _) => {
                self.fatal = Some(ReadError::NotPart21(
                    "this is not a Part 21 file: it does not start with ISO-10303-21;".into(),
                ));
                return Flow::Stop;
            }
            (Section::Magic, Some(("HEADER", false))) => self.section = Section::Header,
            (Section::Magic, _) => {
                self.report(Severity::Error, st.start, None, "expected HEADER;".into());
                self.section = Section::Between;
                return self.statement(st);
            }
            (Section::Header, Some(("ENDSEC", false))) => {
                for p in self.file.header.problems() {
                    self.report(Severity::Error, st.start, None, p);
                }
                self.section = Section::Between;
            }
            (Section::Header, Some((_, true))) => self.header_entity(&st),
            (Section::Between, Some(("DATA", open))) => {
                let (name, schemas) = if open {
                    self.section_params(&st)
                } else {
                    (None, Vec::new())
                };
                self.file.sections.push(DataSection {
                    name,
                    schemas,
                    first: self.file.entries.len(),
                    count: 0,
                });
                self.section = Section::Data;
            }
            (Section::Between, Some(("ANCHOR", false))) => self.section = Section::Anchor,
            (Section::Between, Some(("REFERENCE", false))) => self.section = Section::Reference,
            (Section::Between, Some(("SIGNATURE", false))) => {
                self.file.signatures.push((st.end, st.end));
                self.section = Section::Signature;
                return Flow::Signature;
            }
            (Section::Signature, Some(("ENDSEC", false))) => {
                if let Some(s) = self.file.signatures.last_mut() {
                    s.1 = st.start;
                }
                self.section = Section::Between;
            }
            (Section::Between, Some(("END-ISO-10303-21", false))) => {
                if self.file.sections.is_empty() {
                    self.report(
                        Severity::Error,
                        st.start,
                        None,
                        "the file has no DATA section".into(),
                    );
                }
                self.section = Section::End;
                return Flow::Stop;
            }
            (Section::Data | Section::Anchor | Section::Reference, Some(("ENDSEC", false))) => {
                if let Some(s) = self.file.sections.last_mut() {
                    if self.section == Section::Data {
                        s.count = self.file.entries.len() - s.first;
                    }
                }
                self.section = Section::Between;
            }
            (Section::Data, _) => match head {
                Head::Instance { id, name } => self.instance(&st, id, name),
                _ if st.head.first() == Some(&b'@') => self.report(
                    Severity::Error,
                    st.start,
                    None,
                    "value instances (edition 3) are not supported yet".into(),
                ),
                _ => self.report(
                    Severity::Error,
                    st.start,
                    None,
                    "expected an entity instance or ENDSEC;".into(),
                ),
            },
            (Section::Anchor, _) => self.anchor(&st),
            (Section::Reference, _) => self.reference(&st),
            _ => {
                let what = String::from_utf8_lossy(&st.head[..st.head.len().min(40)]).into_owned();
                self.report(
                    Severity::Error,
                    st.start,
                    None,
                    format!("unexpected statement '{what}'"),
                );
            }
        }
        Flow::Continue
    }

    fn parse_error(&mut self, st: &Statement<'_>, e: DecodeError) {
        self.report(Severity::Error, st.start + e.offset as u64, None, e.message);
    }

    fn header_entity(&mut self, st: &Statement<'_>) {
        let Some(bytes) = self.read_statement(st) else {
            return;
        };
        let strict = self.file.options.strict;
        let mut p = Parser::new(&bytes, strict);
        let result = p.record().and_then(|r| {
            p.expect(Token::Semicolon, "';'")?;
            Ok(r)
        });
        let warnings = std::mem::take(&mut p.warnings);
        for w in warnings {
            self.report(
                Severity::Warning,
                st.start + w.offset as u64,
                None,
                w.message,
            );
        }
        match result {
            Ok(r) => self.file.header.entities.push(r),
            Err(e) => self.parse_error(st, e),
        }
    }

    /// `DATA('name', ('schema', ...));`
    fn section_params(&mut self, st: &Statement<'_>) -> (Option<String>, Vec<String>) {
        let Some(bytes) = self.read_statement(st) else {
            return (None, Vec::new());
        };
        let mut p = Parser::new(&bytes, self.file.options.strict);
        match p.record() {
            Ok(Record { params, .. }) => match params.as_slice() {
                [Value::String(name), Value::List(schemas)] => (
                    Some(name.clone()),
                    schemas
                        .iter()
                        .filter_map(|s| match s {
                            Value::String(s) => Some(s.clone()),
                            _ => None,
                        })
                        .collect(),
                ),
                _ => {
                    self.report(
                        Severity::Error,
                        st.start,
                        None,
                        "DATA parameters must be a name and a list of schemas".into(),
                    );
                    (None, Vec::new())
                }
            },
            Err(e) => {
                self.parse_error(st, e);
                (None, Vec::new())
            }
        }
    }

    fn anchor(&mut self, st: &Statement<'_>) {
        let Some(bytes) = self.read_statement(st) else {
            return;
        };
        let mut p = Parser::new(&bytes, self.file.options.strict);
        let result = (|| {
            let name = match p.next()? {
                (_, Token::Resource(n)) => String::from_utf8_lossy(n).into_owned(),
                _ => return p.error("expected <anchor name>"),
            };
            p.expect(Token::Equals, "'='")?;
            let value = p.value(0)?;
            p.expect(Token::Semicolon, "';'")?;
            Ok(Anchor { name, value })
        })();
        match result {
            Ok(a) => self.file.anchors.push(a),
            Err(e) => self.parse_error(st, e),
        }
    }

    fn reference(&mut self, st: &Statement<'_>) {
        let Some(bytes) = self.read_statement(st) else {
            return;
        };
        let mut p = Parser::new(&bytes, self.file.options.strict);
        let result = (|| {
            let name = match p.next()? {
                (_, Token::InstanceName(n)) => Value::Ref(n),
                (_, Token::ValueName(n)) => Value::ValueRef(n),
                _ => return p.error("expected #name or @name"),
            };
            p.expect(Token::Equals, "'='")?;
            let uri = match p.next()? {
                (_, Token::Resource(u)) => String::from_utf8_lossy(u).into_owned(),
                _ => return p.error("expected <uri>"),
            };
            p.expect(Token::Semicolon, "';'")?;
            Ok(ExternalReference { name, uri })
        })();
        match result {
            Ok(r) => self.file.references.push(r),
            Err(e) => self.parse_error(st, e),
        }
    }

    fn instance(&mut self, st: &Statement<'_>, id: u64, name: Option<&[u8]>) {
        let len = st.end - st.start;
        if len > self.file.options.max_statement_len || len > u64::from(u32::MAX) {
            self.report(
                Severity::Error,
                st.start,
                Some(id),
                format!("instance of {len} bytes exceeds the limit"),
            );
            return;
        }
        if st.start >= OFFSET_LIMIT {
            self.report(
                Severity::Error,
                st.start,
                Some(id),
                "files beyond 1 TiB are not supported".into(),
            );
            return;
        }
        let ty = match name {
            None => COMPLEX,
            Some(n) if n.len() + 2 >= HEAD_LEN => {
                self.report(
                    Severity::Error,
                    st.start,
                    Some(id),
                    "type name too long".into(),
                );
                return;
            }
            Some(n) => {
                if let Some(&t) = self.type_lookup.get(n) {
                    t
                } else {
                    let name = upper(n);
                    if n.iter().any(u8::is_ascii_lowercase) {
                        self.report(
                            Severity::Warning,
                            st.start,
                            Some(id),
                            format!(
                                "type name '{}' is not in upper case",
                                String::from_utf8_lossy(n)
                            ),
                        );
                    }
                    let t = match self.file.types.iter().position(|x| *x == name) {
                        Some(t) => t as u32,
                        None => {
                            if self.file.types.len() as u32 >= COMPLEX {
                                self.report(
                                    Severity::Error,
                                    st.start,
                                    Some(id),
                                    "too many type names".into(),
                                );
                                return;
                            }
                            self.file.types.push(name);
                            (self.file.types.len() - 1) as u32
                        }
                    };
                    self.type_lookup.insert(n.to_vec(), t);
                    t
                }
            }
        };
        if let Some(last) = self.last_id {
            if id <= last {
                self.sorted = false;
            }
        }
        self.last_id = Some(id);
        let index = self.file.entries.len();
        if index >= u32::MAX as usize {
            self.report(
                Severity::Error,
                st.start,
                Some(id),
                "too many instances".into(),
            );
            return;
        }
        let small = u32::try_from(id).ok().filter(|&i| i != BIG_ID);
        if small.is_none() {
            self.file.big_ids.insert(index as u32, id);
        }
        let pushed = self.file.entries.push(Entry {
            offset_type: st.start << TYPE_BITS | u64::from(ty),
            len: len as u32,
            id: small.unwrap_or(BIG_ID),
        });
        if let Err(e) = pushed {
            self.fatal = Some(ReadError::Io(e));
        }
    }

    /// The order of the instances by id, for files whose ids are not
    /// ascending: sorted in memory without a budget (4 bytes per instance);
    /// within one, sorted in spilled runs and merged, keeping a quarter of
    /// the budget for the result and the rest for the index.
    fn order_by_id(&mut self) -> io::Result<()> {
        let f = &self.file;
        let n = f.entries.len();
        let spill = f.options.spill.clone();
        let Some(budget) = f.options.memory_budget else {
            let mut order: Vec<u32> = (0..n as u32).collect();
            order.sort_by_key(|&i| f.id_at(i as usize));
            self.file.by_id = Some(Stash::Memory(order));
            return Ok(());
        };
        let mut pairs: Stash<(u64, u32)> = Stash::new(Some(budget / 4), spill.clone());
        for i in 0..n {
            pairs.push((f.id_at(i), i as u32))?;
        }
        let pairs = pairs.sorted(Some(budget / 2), spill.clone())?;
        let mut order: SpillVec<u32> = SpillVec::new(Some(budget / 4), spill);
        let mut buf = vec![(0u64, 0u32); 4096];
        let mut start = 0;
        while start < n {
            let len = buf.len().min(n - start);
            pairs.read_range(start, &mut buf[..len])?;
            for &(_, i) in &buf[..len] {
                order.push(i)?;
            }
            start += len;
        }
        if pairs.failed() {
            return Err(io::Error::other("reading the spilled order failed"));
        }
        drop(pairs);
        self.file.by_id = Some(Stash::Spilled(order));
        self.file.entries.set_budget(Some(budget - budget / 4))
    }

    fn finish(&mut self) {
        match self.section {
            Section::End => {}
            Section::Start | Section::Magic | Section::Header => {
                self.report(
                    Severity::Error,
                    self.file.source.len(),
                    None,
                    "the header is incomplete".into(),
                );
            }
            Section::Data => {
                if let Some(s) = self.file.sections.last_mut() {
                    s.count = self.file.entries.len() - s.first;
                }
                self.report(
                    Severity::Error,
                    self.file.source.len(),
                    None,
                    "the file ends without ENDSEC; and END-ISO-10303-21;".into(),
                );
            }
            _ => self.report(
                Severity::Error,
                self.file.source.len(),
                None,
                "the file ends without END-ISO-10303-21;".into(),
            ),
        }
        if !self.sorted {
            if let Err(e) = self.order_by_id() {
                self.fatal = Some(ReadError::Io(e));
                return;
            }
        }
        // Duplicate names.
        let n = self.file.entries.len();
        let mut dups = Vec::new();
        for k in 1..n {
            let (a, b) = (self.file.sorted_index(k - 1), self.file.sorted_index(k));
            if self.file.id_at(a) == self.file.id_at(b) {
                dups.push(b);
            }
        }
        for i in dups {
            let id = self.file.id_at(i);
            let offset = self.file.entries.get(i).offset();
            self.report(
                Severity::Error,
                offset,
                Some(id),
                format!("#{id} is defined more than once"),
            );
        }
    }
}

impl<S: ByteSource> StepFile<S> {
    fn id_at(&self, index: usize) -> u64 {
        let e = self.entries.get(index);
        if e.id == BIG_ID {
            self.big_ids
                .get(&(index as u32))
                .copied()
                .unwrap_or(u64::from(BIG_ID))
        } else {
            u64::from(e.id)
        }
    }

    fn sorted_index(&self, k: usize) -> usize {
        match &self.by_id {
            Some(order) => order.get(k) as usize,
            None => k,
        }
    }

    pub fn options(&self) -> &ReadOptions {
        &self.options
    }

    pub fn source(&self) -> &S {
        &self.source
    }

    /// Number of entity instances.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Bytes used by the index.
    pub fn index_bytes(&self) -> usize {
        self.entries.resident_bytes()
            + self.by_id.as_ref().map_or(0, Stash::resident_bytes)
            + self.big_ids.len() * 24
            + self.types.iter().map(|t| t.len() + 24).sum::<usize>()
    }

    /// Bytes of the index written to the spill store.
    pub fn spilled_bytes(&self) -> u64 {
        self.entries.spilled_bytes() + self.by_id.as_ref().map_or(0, Stash::spilled_bytes)
    }

    /// Whether reading the spilled index back failed: lookups since then
    /// may have missed instances.
    pub fn spill_failed(&self) -> bool {
        self.entries.failed() || self.by_id.as_ref().is_some_and(Stash::failed)
    }

    /// Distinct type names of simple instances (upper case).
    pub fn type_names(&self) -> &[String] {
        &self.types
    }

    /// Position (in file order) of instance `#id`.
    pub fn position(&self, id: u64) -> Option<usize> {
        let n = self.entries.len();
        if n == 0 {
            return None;
        }
        let key = |k: usize| self.id_at(self.sorted_index(k));
        // Ids ascend through `by_id` and are usually close to evenly
        // spread: a few interpolation probes, then bisection (which also
        // bounds the cost on adversarial numbering).
        let (mut lo, mut hi) = (0usize, n - 1);
        let (mut id_lo, mut id_hi) = (key(lo), key(hi));
        if id < id_lo || id > id_hi {
            return None;
        }
        for _ in 0..4 {
            if id_lo == id {
                return Some(self.sorted_index(lo));
            }
            if id_hi == id {
                return Some(self.sorted_index(hi));
            }
            if hi <= lo + 1 {
                return None;
            }
            let span = (id_hi - id_lo) as u128;
            let off = ((id - id_lo) as u128 * (hi - lo) as u128 / span) as usize;
            let mid = (lo + off).clamp(lo + 1, hi - 1);
            let m = key(mid);
            if m == id {
                return Some(self.sorted_index(mid));
            }
            if m < id {
                (lo, id_lo) = (mid, m);
            } else {
                (hi, id_hi) = (mid, m);
            }
        }
        // key(lo) < id < key(hi).
        let (mut lo, mut hi) = (lo + 1, hi);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if key(mid) < id {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        (key(lo) == id).then(|| self.sorted_index(lo))
    }

    pub fn contains(&self, id: u64) -> bool {
        self.position(id).is_some()
    }

    /// Id of the instance at `position` (file order).
    pub fn id(&self, position: usize) -> u64 {
        self.id_at(position)
    }

    /// Type name of the instance at `position`; `None` for a complex one.
    pub fn type_name(&self, position: usize) -> Option<&str> {
        let t = self.entries.get(position).type_index();
        self.types.get(t as usize).map(String::as_str)
    }

    /// Type index of the instance at `position` ([`COMPLEX`] if complex).
    pub fn type_index(&self, position: usize) -> u32 {
        self.entries.get(position).type_index()
    }

    /// Byte range of the instance at `position`.
    pub fn span(&self, position: usize) -> (u64, u64) {
        let e = self.entries.get(position);
        (e.offset(), e.offset() + u64::from(e.len))
    }

    /// Instances per type index (the last slot counts complex instances).
    pub fn counts(&self) -> Vec<u64> {
        let mut out = vec![0u64; self.types.len() + 1];
        for e in self.entries.iter() {
            let t = e.type_index();
            let slot = if t == COMPLEX {
                self.types.len()
            } else {
                t as usize
            };
            out[slot] += 1;
        }
        out
    }

    /// Decodes the instance at `position`.
    pub fn decode_at(&self, position: usize) -> Result<Instance, DecodeError> {
        let (start, end) = self.span(position);
        let mut bytes = vec![0u8; (end - start) as usize];
        self.source
            .read_exact_at(start, &mut bytes)
            .map_err(|e| DecodeError {
                offset: 0,
                message: e.to_string(),
            })?;
        decode_instance(&bytes, self.options.strict)
    }

    /// Decodes instance `#id`; `None` if there is no such instance.
    pub fn get(&self, id: u64) -> Option<Result<Instance, DecodeError>> {
        self.position(id).map(|p| self.decode_at(p))
    }

    /// Decodes every instance in file order, reading the file in large
    /// blocks; `f` receives the position and the result. Returning `false`
    /// stops early.
    pub fn for_each(
        &self,
        mut f: impl FnMut(usize, Result<Instance, DecodeError>) -> bool,
    ) -> io::Result<()> {
        let strict = self.options.strict;
        self.for_each_raw(|k, bytes| f(k, decode_instance(bytes, strict)))
    }

    /// Like [`StepFile::for_each`], but gives the bytes of each instance
    /// (from its name to the closing `;`) without decoding them.
    pub fn for_each_raw(&self, mut f: impl FnMut(usize, &[u8]) -> bool) -> io::Result<()> {
        let block = self.options.chunk_size.max(1 << 16) as u64;
        let mut buf = Vec::new();
        let mut i = 0;
        let n = self.entries.len();
        while i < n {
            let (start, mut end) = self.span(i);
            let mut j = i + 1;
            // Group following instances whose bytes come right after.
            while j < n {
                let (s, e) = self.span(j);
                if s < end || e - start > block {
                    break;
                }
                end = e;
                j += 1;
            }
            buf.resize((end - start) as usize, 0);
            self.source.read_exact_at(start, &mut buf)?;
            for k in i..j {
                let (s, e) = self.span(k);
                let bytes = &buf[(s - start) as usize..(e - start) as usize];
                if !f(k, bytes) {
                    return Ok(());
                }
            }
            i = j;
        }
        Ok(())
    }
}
