// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! ifcXML (ISO 10303-28) transcoded to the equivalent Part 21 data, which
//! then goes through every check of a STEP file.
//!
//! Two encodings are read, driven only by the EXPRESS schema:
//! - IFC2x2 / IFC2x3 (`iso_10303_28` root, `uos`): every attribute is a
//!   child element; entity values are wrapped in the attribute element;
//!   aggregates hold one element per item (`ex:double-wrapper`,
//!   `IfcLengthMeasure`, ...).
//! - IFC4 / IFC4.3 (`ifcXML` root): attributes of simple types, and lists
//!   of them, are XML attributes; an entity-valued attribute element is the
//!   instance itself (`xsi:type` gives its type); SELECT values are wrapped
//!   (`IfcLabel-wrapper`); some inverse attributes are written, with the
//!   relationship nested inside and its forward attribute left out.
//!
//! Both are accepted in either form, as real files mix them. The document is
//! read twice, streaming: the first pass numbers the instances, records the
//! `id` of each and which relationships nested in inverse attributes point
//! back to which instance; the second writes the instances. Both indexes
//! are sorted arrays kept within the memory budget.

use std::collections::{HashMap, HashSet};

use ifcforge_schema::{Bound, EntityId, SchemaIr, TypeId, TypeRef, Underlying};
use ifcforge_step::spill::{Stash, StoreSource};
use ifcforge_step::{ByteSource, Diagnostic, Diagnostics, Severity};

use crate::CheckOptions;
use crate::report::XmlInfo;
use crate::xml::{Attr, Event, XmlError, XmlReader, local};

/// The result of transcoding.
#[derive(Debug)]
pub struct Transcoded {
    /// The equivalent Part 21 data.
    pub source: StoreSource,
    pub info: XmlInfo,
    /// Problems of the document (offsets in the document).
    pub diagnostics: Diagnostics,
    /// Lines of the diagnostics, by offset.
    lines: Vec<(u64, u64)>,
    /// Line in the document of each instance (`#n` at index n - 1).
    instance_lines: Stash<u64>,
}

impl Transcoded {
    /// The line in the document of a diagnostic offset.
    pub fn line_of(&self, offset: u64) -> Option<u64> {
        self.lines
            .binary_search_by_key(&offset, |&(o, _)| o)
            .ok()
            .map(|i| self.lines[i].1)
    }

    /// The equivalent Part 21 data and the instance lines.
    pub fn into_parts(self) -> (StoreSource, Stash<u64>) {
        (self.source, self.instance_lines)
    }
}

/// The schema a document declares, as a FILE_SCHEMA name, from its root
/// namespace (or the `schema_name` of a `doc:express` element, the
/// `express` attribute or `xsi:schemaLocation`).
pub fn schema_of(_root: &str, namespace: &str, head: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(&head[..head.len().min(16 * 1024)]).to_ascii_uppercase();
    if let Some(at) = text.find("SCHEMA_NAME=\"") {
        let rest = &text[at + 13..];
        if let Some(end) = rest.find('"') {
            return Some(rest[..end].to_string());
        }
    }
    let candidates = [namespace.to_ascii_uppercase(), text];
    // `.../IFC/RELEASE/<FILE_SCHEMA name>` naming a registered release
    // exactly, as ifcforge writes for releases without a namespace.
    for c in &candidates {
        for (at, _) in c.match_indices("/RELEASE/") {
            let name: String = c[at + 9..]
                .chars()
                .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                .collect();
            // The last segment only (`.../RELEASE/IFC4/3/ADD2` is IFC4.3).
            let last = !c[at + 9 + name.len()..].starts_with('/');
            if let (true, Some((_, ifcforge_schema::registry::Match::Exact))) =
                (last, ifcforge_schema::registry::resolve_file_schema(&name))
            {
                return Some(name);
            }
        }
    }
    for c in &candidates {
        let found = if c.contains("IFC4/3/ADD2") || c.contains("IFC4X3_ADD2") {
            Some("IFC4X3_ADD2")
        } else if c.contains("IFC4/3") || c.contains("IFC4X3") {
            Some("IFC4X3")
        } else if c.contains("IFC4X1") || c.contains("IFC4_1") {
            Some("IFC4X1")
        } else if c.contains("IFCXML/IFC4/")
            || c.contains("IFC/IFC4/")
            || c.contains("RELEASE/IFC4/")
            || c.contains("MVD4/IFC4")
        {
            Some("IFC4")
        } else if c.contains("IFC2X3") {
            Some("IFC2X3")
        } else if c.contains("IFC2X2") {
            Some("IFC2X2_FINAL")
        } else if c.contains("IFC2X/IFC2X_FINAL") || c.contains("IFCXML/IFC2X/") {
            Some("IFC2X")
        } else {
            None
        };
        if let Some(f) = found {
            return Some(f.to_string());
        }
    }
    // `.../IFC/RELEASE/<schema>`, as ifcforge writes for other releases.
    let up = namespace.to_ascii_uppercase();
    let rest = &up[up.find("/RELEASE/")? + 9..];
    let name = rest.split('/').next()?;
    (name.starts_with("IFC") && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .then(|| name.to_string())
}

// ---------------------------------------------------------------------------
// Values.

/// A Part 21 string literal.
fn p21_string(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('\'');
    let mut wide: Vec<u16> = Vec::new();
    let flush = |o: &mut String, wide: &mut Vec<u16>| {
        if !wide.is_empty() {
            o.push_str("\\X2\\");
            for u in wide.iter() {
                o.push_str(&format!("{u:04X}"));
            }
            o.push_str("\\X0\\");
            wide.clear();
        }
    };
    for c in s.chars() {
        if (' '..='~').contains(&c) {
            flush(&mut o, &mut wide);
            match c {
                '\'' => o.push_str("''"),
                '\\' => o.push_str("\\\\"),
                c => o.push(c),
            }
        } else {
            let mut buf = [0u16; 2];
            wide.extend_from_slice(c.encode_utf16(&mut buf));
        }
    }
    flush(&mut o, &mut wide);
    o.push('\'');
    o
}

/// A Part 21 real from `xs:double` text (decimal comma tolerated, with a
/// warning through `fixed`).
fn p21_real(t: &str, fixed: &mut bool) -> Result<String, String> {
    let mut t = t.trim().to_string();
    if t.contains(',') && !t.contains('.') {
        t = t.replace(',', ".");
        *fixed = true;
    }
    let b = t.as_bytes();
    let mut i = 0;
    let mut out = String::with_capacity(t.len() + 2);
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        if b[i] == b'-' {
            out.push('-');
        }
        i += 1;
    }
    let s = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let int = &t[s..i];
    let mut frac = "";
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let f = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        frac = &t[f..i];
    }
    let mut exp = String::new();
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        let e = i;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let d = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if d == i {
            return Err(format!("'{t}' is not a number"));
        }
        exp = format!("E{}", &t[e..i]);
    }
    if i != b.len() || (int.is_empty() && frac.is_empty()) {
        return Err(format!(
            "'{t}' is not a number (Part 21 has no NaN or infinity)"
        ));
    }
    out.push_str(if int.is_empty() { "0" } else { int });
    out.push('.');
    out.push_str(frac);
    out.push_str(&exp);
    Ok(out)
}

fn p21_integer(t: &str) -> Result<String, String> {
    let t = t.trim();
    let v: i64 = t
        .strip_prefix('+')
        .unwrap_or(t)
        .parse()
        .map_err(|_| format!("'{t}' is not an integer"))?;
    Ok(v.to_string())
}

fn p21_logical(t: &str, boolean: bool) -> Result<String, String> {
    match t.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Ok(".T.".into()),
        "false" | "0" => Ok(".F.".into()),
        "unknown" if !boolean => Ok(".U.".into()),
        o => Err(format!(
            "'{o}' is not a {}",
            if boolean { "BOOLEAN" } else { "LOGICAL" }
        )),
    }
}

fn p21_binary(t: &str) -> Result<String, String> {
    let t = t.trim();
    if !t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("'{t}' is not hexadecimal"));
    }
    Ok(format!("\"0{}\"", t.to_ascii_uppercase()))
}

fn p21_enum(t: &str) -> Result<String, String> {
    let t = t.trim();
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(format!("'{t}' is not an enumeration item"));
    }
    Ok(format!(".{}.", t.to_ascii_uppercase()))
}

/// A value inside an attribute element.
#[derive(Debug, Clone)]
enum XVal {
    /// An instance (`#n`), or `$` for an unresolved reference.
    Ref(Option<u64>),
    /// An element with text: its name (lower case, without `-wrapper` and
    /// prefix) and its text.
    Typed { name: String, text: String },
    /// A typed value already encoded (`NAME((#1,#2))`), or why it is not.
    Encoded(Result<String, String>),
}

#[derive(Debug, Clone)]
struct Item {
    val: XVal,
    pos: Option<String>,
}

/// The FNV-1a hash of an id, with a final mix.
fn id_hash(id: &str) -> u64 {
    let id = id.trim().trim_start_matches('#');
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in id.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^ (h >> 33)
}

const HASH_KEY: u64 = 1 << 63;

// ---------------------------------------------------------------------------
// The schema, as the transcoder needs it.

struct Lookup<'a> {
    ir: &'a SchemaIr,
    entities: HashMap<String, EntityId>,
    types: HashMap<String, TypeId>,
    /// Per entity (lazily): explicit attributes by lower-case name -> slot,
    /// and inverse attributes -> (declaring entity, index).
    attrs: HashMap<EntityId, HashMap<String, Member>>,
}

#[derive(Debug, Clone, Copy)]
enum Member {
    Slot(usize),
    Inverse(EntityId, usize),
    Derived,
}

impl<'a> Lookup<'a> {
    fn new(ir: &'a SchemaIr) -> Self {
        Self {
            ir,
            entities: ir
                .entities
                .iter()
                .map(|e| (e.name.to_ascii_lowercase(), e.id))
                .collect(),
            types: ir
                .types
                .iter()
                .map(|t| (t.name.to_ascii_lowercase(), t.id))
                .collect(),
            attrs: HashMap::new(),
        }
    }

    fn entity(&self, element: &str) -> Option<EntityId> {
        self.entities
            .get(&local(element).to_ascii_lowercase())
            .copied()
    }

    fn member(&mut self, e: EntityId, name: &str) -> Option<Member> {
        let ir = self.ir;
        let map = self.attrs.entry(e).or_insert_with(|| {
            let mut m = HashMap::new();
            let ent = ir.entity(e);
            for (i, s) in ent.layout.iter().enumerate() {
                m.insert(
                    s.name.to_ascii_lowercase(),
                    if s.derived {
                        Member::Derived
                    } else {
                        Member::Slot(i)
                    },
                );
            }
            for x in ir.supertype_closure(e) {
                for d in &ir.entity(x).derived {
                    m.entry(d.name.to_ascii_lowercase())
                        .or_insert(Member::Derived);
                }
                for (k, inv) in ir.entity(x).inverse.iter().enumerate() {
                    m.entry(inv.name.to_ascii_lowercase())
                        .or_insert(Member::Inverse(x, k));
                }
            }
            m
        });
        map.get(&local(name).to_ascii_lowercase()).copied()
    }

    /// `ty` through plain aliases (not enumerations or selects).
    fn resolve<'t>(&'t self, ty: &'t TypeRef) -> &'t TypeRef {
        let mut t = ty;
        for _ in 0..32 {
            match t {
                TypeRef::Defined { id, .. } => match &self.ir.defined_type(*id).underlying {
                    Underlying::Alias { ty, .. } => t = ty,
                    _ => return t,
                },
                _ => return t,
            }
        }
        t
    }

    fn is_entity_typed(&self, ty: &TypeRef) -> Option<EntityId> {
        match self.resolve(ty) {
            TypeRef::Entity { id, .. } => Some(*id),
            _ => None,
        }
    }

    /// Encodes text (an XML attribute value or element text) as `ty`.
    fn text(&self, ty: &TypeRef, t: &str, fixed: &mut bool, depth: u32) -> Result<String, String> {
        if depth > 16 {
            return Err("types nested too deeply".into());
        }
        match ty {
            TypeRef::Integer => p21_integer(t),
            TypeRef::Real { .. } | TypeRef::Number => p21_real(t, fixed),
            TypeRef::Boolean => p21_logical(t, true),
            TypeRef::Logical => p21_logical(t, false),
            TypeRef::String { .. } => Ok(p21_string(t)),
            TypeRef::Binary { .. } => p21_binary(t),
            TypeRef::Defined { id, .. } => match &self.ir.defined_type(*id).underlying {
                Underlying::Alias { ty, .. } => self.text(ty, t, fixed, depth + 1),
                Underlying::Enumeration { .. } => p21_enum(t),
                Underlying::Select { .. } => {
                    Err("a SELECT value needs an element naming its type".into())
                }
            },
            TypeRef::Aggregation(a) => {
                let tokens: Vec<&str> = t.split_ascii_whitespace().collect();
                self.list(&a.element, &tokens, fixed, depth + 1)
            }
            TypeRef::Entity { .. } => Err("an entity value given as text".into()),
            _ => Err("a generic type".into()),
        }
    }

    /// A list of tokens as an aggregate of `element`, nested lists being
    /// flattened (rows given by the fixed bound of the inner aggregate).
    fn list(
        &self,
        element: &TypeRef,
        tokens: &[&str],
        fixed: &mut bool,
        depth: u32,
    ) -> Result<String, String> {
        if depth > 16 {
            return Err("types nested too deeply".into());
        }
        if let TypeRef::Aggregation(inner) = self.resolve(element) {
            let n = match (&inner.lower, &inner.upper) {
                (Bound::Fixed(l), Bound::Fixed(u)) if l == u && *l > 0 => *l as usize,
                _ => {
                    // Variable rows cannot be recovered from a flat list.
                    let one = self.list(&inner.element, tokens, fixed, depth + 1)?;
                    return Ok(format!("({one})"));
                }
            };
            let size = n * leaf_count(self, &inner.element, depth);
            let rows: Result<Vec<String>, String> = tokens
                .chunks(size.max(1))
                .map(|c| self.list(&inner.element, c, fixed, depth + 1))
                .collect();
            return Ok(format!("({})", rows?.join(",")));
        }
        let items: Result<Vec<String>, String> = tokens
            .iter()
            .map(|t| self.text(element, t, fixed, depth + 1))
            .collect();
        Ok(format!("({})", items?.join(",")))
    }

    /// A SELECT member given by an element name and its text.
    fn typed(&self, name: &str, text: &str, fixed: &mut bool) -> Result<String, String> {
        let Some(&t) = self.types.get(name) else {
            return Err(format!("'{name}' is not a defined type of the schema"));
        };
        let d = self.ir.defined_type(t);
        let inner = self.text(
            &TypeRef::Defined {
                id: t,
                name: d.name.clone(),
            },
            text,
            fixed,
            0,
        )?;
        Ok(format!("{}({inner})", d.name.to_ascii_uppercase()))
    }

    /// Encodes the items and text of an attribute element as `ty`.
    fn items(
        &self,
        ty: &TypeRef,
        items: &[Item],
        text: &str,
        array_size: Option<&str>,
        fixed: &mut bool,
        depth: u32,
    ) -> Result<String, String> {
        if depth > 16 {
            return Err("types nested too deeply".into());
        }
        let ty = self.resolve(ty);
        match ty {
            TypeRef::Aggregation(a) => {
                if items.is_empty() {
                    return self.text(ty, text, fixed, depth + 1);
                }
                let element = self.resolve(&a.element);
                if let TypeRef::Aggregation(inner) = element {
                    // Items of a nested aggregate: lists of their own, or
                    // flattened (rows from arraySize, pos or the bound).
                    let typed = items.iter().all(|i| matches!(&i.val, XVal::Typed { .. }));
                    let seq = items.iter().all(
                        |i| matches!(&i.val, XVal::Typed { name, .. } if name.starts_with("seq-")),
                    );
                    // One element per row: rows of SELECT or entity values,
                    // or `seq-` rows of any length.
                    if typed && (seq || !scalar(self, &inner.element)) {
                        let rows: Result<Vec<String>, String> = items
                            .iter()
                            .map(|i| self.item(element, i, fixed, depth + 1))
                            .collect();
                        return Ok(format!("({})", rows?.join(",")));
                    }
                    let n = row_length(items, array_size, inner);
                    let rows: Result<Vec<String>, String> = items
                        .chunks(n.max(1))
                        .map(|c| {
                            let v: Result<Vec<String>, String> = c
                                .iter()
                                .map(|i| self.item(&inner.element, i, fixed, depth + 1))
                                .collect();
                            v.map(|v| format!("({})", v.join(",")))
                        })
                        .collect();
                    return Ok(format!("({})", rows?.join(",")));
                }
                let v: Result<Vec<String>, String> = items
                    .iter()
                    .map(|i| self.item(&a.element, i, fixed, depth + 1))
                    .collect();
                Ok(format!("({})", v?.join(",")))
            }
            _ => match items {
                [] => {
                    if text.trim().is_empty() && !matches!(ty, TypeRef::String { .. }) {
                        return Ok("$".into());
                    }
                    self.text(ty, text, fixed, depth + 1)
                }
                [one] => self.item(ty, one, fixed, depth + 1),
                _ => Err(format!("{} values where one is expected", items.len())),
            },
        }
    }

    /// One item as a value of `ty`.
    fn item(&self, ty: &TypeRef, i: &Item, fixed: &mut bool, depth: u32) -> Result<String, String> {
        match &i.val {
            XVal::Ref(Some(n)) => Ok(format!("#{n}")),
            XVal::Ref(None) => Ok("$".into()),
            XVal::Encoded(v) => v.clone(),
            XVal::Typed { name, text } => {
                let resolved = self.resolve(ty);
                let is_select = matches!(resolved, TypeRef::Defined { id, .. }
                    if matches!(self.ir.defined_type(*id).underlying, Underlying::Select { .. }));
                if is_select {
                    if name.starts_with("seq-") {
                        return Err(format!("'{name}' is not a member of the SELECT"));
                    }
                    return self.typed(name, text, fixed);
                }
                if name.starts_with("seq-") {
                    // A hand-made list of a nested aggregate.
                    return self.text(ty, text, fixed, depth + 1);
                }
                self.text(ty, text, fixed, depth + 1)
            }
        }
    }
}

/// Whether `ty` is written as text (not an entity, select or aggregate).
fn scalar(l: &Lookup<'_>, ty: &TypeRef) -> bool {
    match l.resolve(ty) {
        TypeRef::Entity { .. } | TypeRef::Aggregation(_) => false,
        TypeRef::Defined { id, .. } => {
            !matches!(l.ir.defined_type(*id).underlying, Underlying::Select { .. })
        }
        _ => true,
    }
}

/// Leaves of one element of `ty` in a flattened list.
fn leaf_count(l: &Lookup<'_>, ty: &TypeRef, depth: u32) -> usize {
    if depth > 16 {
        return 1;
    }
    match l.resolve(ty) {
        TypeRef::Aggregation(a) => match (&a.lower, &a.upper) {
            (Bound::Fixed(x), Bound::Fixed(y)) if x == y && *x > 0 => {
                *x as usize * leaf_count(l, &a.element, depth + 1)
            }
            _ => 1,
        },
        _ => 1,
    }
}

/// Items per row of a flattened nested aggregate.
fn row_length(
    items: &[Item],
    array_size: Option<&str>,
    inner: &ifcforge_schema::Aggregation,
) -> usize {
    if let Some(n) = array_size
        .and_then(|s| s.split_ascii_whitespace().nth(1))
        .and_then(|s| s.parse::<usize>().ok())
    {
        return n;
    }
    // Multi-index positions: rows change with the first index.
    let firsts: Vec<Option<&str>> = items
        .iter()
        .map(|i| {
            i.pos.as_deref().and_then(|p| {
                let mut parts = p.split_ascii_whitespace();
                let a = parts.next();
                parts.next().and(a)
            })
        })
        .collect();
    if firsts.iter().all(Option::is_some) && !firsts.is_empty() {
        let first = firsts[0];
        return firsts.iter().take_while(|f| **f == first).count();
    }
    match (&inner.lower, &inner.upper) {
        (Bound::Fixed(a), Bound::Fixed(b)) if a == b && *a > 0 => *a as usize,
        _ => items.len(),
    }
}

// ---------------------------------------------------------------------------
// The two passes.

/// Where a finished instance goes.
#[derive(Debug, Clone, Copy)]
enum Target {
    /// An item of the attribute element at this frame.
    Item(usize),
    /// The value of a slot of the instance at this frame.
    Slot(usize, usize),
    /// A relationship nested in an inverse attribute of instance `parent`.
    Inverse { parent: u64, code: u32 },
    /// A top-level instance.
    Top,
}

#[derive(Debug)]
struct InstFrame {
    seq: u64,
    entity: EntityId,
    values: Vec<Option<String>>,
    target: Target,
}

#[derive(Debug)]
struct AttrFrame {
    /// Frame of the owning instance.
    owner: usize,
    /// Slot set at the end (`None` for an inverse attribute).
    slot: Option<usize>,
    ty: TypeRef,
    /// For an inverse: parent instance and inverse code.
    inverse: Option<(u64, u32)>,
    /// The element may turn out to be the instance itself (attribute-tag),
    /// decided by its first child element.
    undecided: Option<EntityId>,
    /// Attributes of the element, kept while undecided.
    attrs: Vec<Attr>,
    items: Vec<Item>,
    text: String,
    array_size: Option<String>,
    /// A typed value of an aggregate of entities inside the attribute
    /// (`<IfcPropertySetDefinitionSet-wrapper>`): its type name.
    typed: Option<String>,
}

#[derive(Debug)]
enum Frame {
    /// The root `iso_10303_28`.
    Envelope,
    /// `uos`, or the root `ifcXML`: holds instances.
    Container,
    Header,
    HeaderField(String, String),
    Skip,
    Instance(InstFrame),
    Attr(Box<AttrFrame>),
    /// A typed value inside an attribute element.
    Value {
        name: String,
        text: String,
        pos: Option<String>,
    },
}

struct Pass<'a, 'o> {
    second: bool,
    l: Lookup<'a>,
    stack: Vec<Frame>,
    seq: u64,
    /// Pass 1: (id hash, seq); sorted for pass 2.
    ids: Stash<(u64, u64)>,
    /// (relationship key, (parent seq, inverse code)); sorted, keys
    /// resolved to sequence numbers for pass 2.
    contributions: Stash<(u64, (u64, u32))>,
    out: Option<&'o mut StoreSource>,
    started: bool,
    header: Vec<(String, String)>,
    info: XmlInfo,
    diags: Diagnostics,
    lines: Vec<(u64, u64)>,
    instance_lines: Stash<u64>,
    warned: HashSet<String>,
    offset: u64,
    line: u64,
    io_error: Option<String>,
}

fn is_meta(name: &str) -> bool {
    name == "xmlns"
        || name.starts_with("xmlns:")
        || name.starts_with("xsi:")
        || name.starts_with("xlink:")
        || matches!(
            local(name),
            "id" | "ref"
                | "href"
                | "pos"
                | "path"
                | "proxy"
                | "edo"
                | "cType"
                | "itemType"
                | "arraySize"
                | "nil"
                | "type"
        )
}

fn attr<'v>(attrs: &'v [Attr], name: &str) -> Option<&'v str> {
    attrs
        .iter()
        .find(|a| local(&a.name) == name && !a.name.starts_with("xmlns"))
        .map(|a| a.value.as_str())
}

fn xsi_type(attrs: &[Attr]) -> Option<&str> {
    attrs
        .iter()
        .find(|a| a.name.ends_with(":type") && a.name.starts_with("xsi"))
        .map(|a| local(&a.value))
}

fn is_nil(attrs: &[Attr]) -> bool {
    attrs
        .iter()
        .any(|a| local(&a.name) == "nil" && a.value.trim() == "true")
}

impl<'a> Pass<'a, '_> {
    fn diag(&mut self, severity: Severity, instance: Option<u64>, message: String) {
        if !self.second {
            return;
        }
        if self.diags.list.len() < self.diags_limit() {
            self.lines.push((self.offset, self.line));
        }
        self.diags.push(Diagnostic {
            severity,
            offset: self.offset,
            instance,
            message,
        });
    }

    fn diags_limit(&self) -> usize {
        1000
    }

    /// A warning given once per distinct `key`.
    fn warn_once(&mut self, key: String, instance: Option<u64>, message: String) {
        if self.second && self.warned.len() < 10_000 && self.warned.insert(key) {
            self.diag(Severity::Warning, instance, message);
        }
    }

    fn write(&mut self, s: &str) {
        if let Some(out) = self.out.as_deref_mut() {
            if let Err(e) = out.append(s.as_bytes()) {
                self.io_error.get_or_insert(e.to_string());
            }
        }
    }

    fn start_data(&mut self) {
        if self.started || !self.second {
            return;
        }
        self.started = true;
        let get = |k: &str| {
            self.header
                .iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let list = |v: String| {
            if v.is_empty() {
                "('')".to_string()
            } else {
                format!("({})", p21_string(&v))
            }
        };
        let s = format!(
            "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION({},'2;1');\nFILE_NAME({},{},{},{},{},{},{});\nFILE_SCHEMA(({}));\nENDSEC;\nDATA;\n",
            list(get("documentation")),
            p21_string(&get("name")),
            p21_string(&get("time_stamp")),
            list(get("author")),
            list(get("organization")),
            p21_string(&get("preprocessor_version")),
            p21_string(&get("originating_system")),
            p21_string(&get("authorization")),
            p21_string(&self.l.ir.name.to_ascii_uppercase()),
        );
        self.write(&s);
    }

    /// The sequence number of an id (pass 2).
    fn lookup(&self, id: &str) -> Option<u64> {
        let h = id_hash(id);
        let (mut lo, mut hi) = (0usize, self.ids.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            let (k, s) = self.ids.get(mid);
            if k == h {
                return Some(s);
            }
            if k < h {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        None
    }

    /// Contributions to relationship `seq` (pass 2).
    fn contributions_of(&self, seq: u64) -> Vec<(u64, u32)> {
        let (mut lo, mut hi) = (0usize, self.contributions.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.contributions.get(mid).0 < seq {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let mut out = Vec::new();
        while lo < self.contributions.len() {
            let (k, v) = self.contributions.get(lo);
            if k != seq {
                break;
            }
            out.push(v);
            lo += 1;
        }
        out
    }

    fn record_contribution(&mut self, key: u64, parent: u64, code: u32) {
        if self.second {
            return;
        }
        if let Err(e) = self.contributions.push((key, (parent, code))) {
            self.io_error.get_or_insert(e.to_string());
        }
    }

    /// A reference element (`ref` or `href`): the instance it names.
    fn reference(&mut self, value: &str) -> Option<u64> {
        let v = value.trim().trim_start_matches('#');
        if v.contains("://") || v.contains('#') {
            self.diag(
                Severity::Warning,
                None,
                format!("reference to another document '{value}' is not followed"),
            );
            return None;
        }
        if !self.second {
            return None;
        }
        let found = self.lookup(v);
        if found.is_none() {
            self.diag(
                Severity::Error,
                None,
                format!("reference to an unknown id '{v}'"),
            );
        }
        found
    }

    fn new_instance(&mut self, entity: EntityId, attrs: &[Attr], target: Target) -> InstFrame {
        self.seq += 1;
        let seq = self.seq;
        self.info.instances += 1;
        if let Some(id) = attr(attrs, "id") {
            if !self.second {
                if let Err(e) = self.ids.push((id_hash(id), seq)) {
                    self.io_error.get_or_insert(e.to_string());
                }
            }
        }
        if let Target::Inverse { parent, code } = target {
            self.record_contribution(seq, parent, code);
        }
        if self.second {
            if let Err(e) = self.instance_lines.push(self.line) {
                self.io_error.get_or_insert(e.to_string());
            }
        }
        let n = self.l.ir.entity(entity).layout.len();
        let mut f = InstFrame {
            seq,
            entity,
            values: vec![None; n],
            target,
        };
        if self.second {
            for a in attrs.iter().filter(|a| !is_meta(&a.name)) {
                self.simple_attribute(&mut f, a);
            }
        }
        f
    }

    /// An XML attribute of an instance element: a simple value or list.
    fn simple_attribute(&mut self, f: &mut InstFrame, a: &Attr) {
        let ename = self.l.ir.entity(f.entity).name.clone();
        match self.l.member(f.entity, &a.name) {
            Some(Member::Slot(i)) => {
                let slot = &self.l.ir.entity(f.entity).layout[i];
                let ty = slot.ty.clone();
                if a.value.trim().is_empty()
                    && slot.optional
                    && matches!(self.l.resolve(&ty), TypeRef::Aggregation(_))
                {
                    // Writers put `Attr=""` for an unset list.
                    self.warn_once(
                        format!("empty {ename}.{}", a.name),
                        Some(f.seq),
                        format!("{ename}.{}: an empty list is read as unset (a list cannot be empty here)", a.name),
                    );
                    return;
                }
                let mut fixed = false;
                match self.l.text(&ty, &a.value, &mut fixed, 0) {
                    Ok(v) => f.values[i] = Some(v),
                    Err(e) => self.diag(
                        Severity::Error,
                        Some(f.seq),
                        format!("{ename}.{}: {e}", a.name),
                    ),
                }
                if fixed {
                    self.warn_once(
                        format!("comma {ename}.{}", a.name),
                        Some(f.seq),
                        format!("{ename}.{}: decimal comma read as a point", a.name),
                    );
                }
            }
            Some(Member::Derived) => self.warn_once(
                format!("derived {ename}.{}", a.name),
                Some(f.seq),
                format!("{ename}.{} is derived: the value given is ignored", a.name),
            ),
            Some(Member::Inverse(..)) | None => self.warn_once(
                format!("unknown {ename}.{}", a.name),
                Some(f.seq),
                format!("{ename} has no explicit attribute '{}': ignored", a.name),
            ),
        }
    }

    fn top(&mut self) -> Option<&mut Frame> {
        self.stack.last_mut()
    }

    fn start(&mut self, name: String, attrs: Vec<Attr>) {
        self.info.elements += 1;
        let ln = local(&name).to_string();
        let lower = ln.to_ascii_lowercase();
        let parent = self.stack.len().checked_sub(1);
        let frame = match parent.map(|p| &self.stack[p]) {
            None => match lower.as_str() {
                "iso_10303_28" => Frame::Envelope,
                "ifcxml" | "uos" => Frame::Container,
                _ => {
                    self.diag(
                        Severity::Error,
                        None,
                        format!("<{name}> is not an ifcXML root element"),
                    );
                    Frame::Skip
                }
            },
            Some(Frame::Envelope) | Some(Frame::Container) => {
                if lower == "uos" {
                    Frame::Container
                } else if lower.ends_with("header") {
                    Frame::Header
                } else if let Some(e) = self.l.entity(&name) {
                    if attr(&attrs, "ref").or(attr(&attrs, "href")).is_some() {
                        Frame::Skip
                    } else {
                        let e = self.entity_of(&attrs, e);
                        Frame::Instance(self.new_instance(e, &attrs, Target::Top))
                    }
                } else {
                    if !lower.starts_with("express") && lower != "schema_population" {
                        self.warn_once(
                            format!("top {lower}"),
                            None,
                            format!("<{name}> is not an entity of the schema: ignored"),
                        );
                    }
                    Frame::Skip
                }
            }
            Some(Frame::Header) => Frame::HeaderField(lower, String::new()),
            Some(Frame::HeaderField(..)) | Some(Frame::Skip) | Some(Frame::Value { .. }) => {
                Frame::Skip
            }
            Some(Frame::Instance(_)) => self.member_element(parent.unwrap_or(0), &name, attrs),
            Some(Frame::Attr(_)) => self.attr_child(parent.unwrap_or(0), &name, attrs),
        };
        self.stack.push(frame);
    }

    /// The entity of an instance element: `xsi:type` when given.
    fn entity_of(&mut self, attrs: &[Attr], declared: EntityId) -> EntityId {
        match xsi_type(attrs) {
            Some(t) => match self.l.entity(t) {
                Some(e) => e,
                None => {
                    let t = t.to_string();
                    self.diag(
                        Severity::Error,
                        None,
                        format!("xsi:type '{t}' is not an entity of the schema"),
                    );
                    declared
                }
            },
            None => declared,
        }
    }

    /// A child element of an instance: an explicit or inverse attribute.
    fn member_element(&mut self, owner: usize, name: &str, attrs: Vec<Attr>) -> Frame {
        let Frame::Instance(inst) = &self.stack[owner] else {
            return Frame::Skip;
        };
        let (entity, seq) = (inst.entity, inst.seq);
        let ename = self.l.ir.entity(entity).name.clone();
        match self.l.member(entity, name) {
            Some(Member::Slot(i)) => {
                let ty = self.l.ir.entity(entity).layout[i].ty.clone();
                if let Some(target) = self.l.is_entity_typed(&ty) {
                    return self.entity_element(owner, Some(i), None, target, attrs);
                }
                // A SELECT written as the instance itself (attribute-tag
                // with xsi:type) or as a reference.
                let named = xsi_type(&attrs).and_then(|t| self.l.entity(t));
                if let Some(e) = named {
                    return self.entity_element(owner, Some(i), None, e, attrs);
                }
                let array_size = attr(&attrs, "arraySize").map(str::to_string);
                Frame::Attr(Box::new(AttrFrame {
                    owner,
                    slot: Some(i),
                    ty,
                    inverse: None,
                    undecided: None,
                    attrs: Vec::new(),
                    items: Vec::new(),
                    text: String::new(),
                    array_size,
                    typed: None,
                }))
            }
            Some(Member::Inverse(x, k)) => {
                let inv = &self.l.ir.entity(x).inverse[k];
                let target = inv.entity.id;
                let code = (x << 8) | k as u32;
                self.entity_element(owner, None, Some((seq, code)), target, attrs)
            }
            Some(Member::Derived) => {
                self.warn_once(
                    format!("derived {ename}.{name}"),
                    Some(seq),
                    format!("{ename}.{name} is derived: the value given is ignored"),
                );
                Frame::Skip
            }
            None => {
                self.warn_once(
                    format!("unknown {ename}.{name}"),
                    Some(seq),
                    format!("{ename} has no attribute '{name}': ignored"),
                );
                Frame::Skip
            }
        }
    }

    /// An attribute element whose value is an entity (or an inverse
    /// attribute): the instance itself, a reference, or a wrapper.
    fn entity_element(
        &mut self,
        owner: usize,
        slot: Option<usize>,
        inverse: Option<(u64, u32)>,
        declared: EntityId,
        attrs: Vec<Attr>,
    ) -> Frame {
        let target = match (slot, inverse) {
            (Some(i), _) => Target::Slot(owner, i),
            (None, Some((parent, code))) => Target::Inverse { parent, code },
            _ => Target::Top,
        };
        if let Some(r) = attr(&attrs, "ref")
            .or(attr(&attrs, "href"))
            .map(str::to_string)
        {
            let found = self.reference(&r);
            self.finish_ref(target, found, &r);
            return Frame::Skip;
        }
        let own = attrs.iter().any(|a| !is_meta(&a.name))
            || xsi_type(&attrs).is_some()
            || attr(&attrs, "id").is_some();
        if own {
            let e = self.entity_of(&attrs, declared);
            return Frame::Instance(self.new_instance(e, &attrs, target));
        }
        if is_nil(&attrs) {
            return Frame::Skip;
        }
        Frame::Attr(Box::new(AttrFrame {
            owner,
            slot,
            ty: TypeRef::Entity {
                id: declared,
                name: self.l.ir.entity(declared).name.clone(),
            },
            inverse,
            undecided: Some(declared),
            attrs,
            items: Vec::new(),
            text: String::new(),
            array_size: None,
            typed: None,
        }))
    }

    /// A reference resolved to `found`, given to `target`.
    fn finish_ref(&mut self, target: Target, found: Option<u64>, id: &str) {
        match target {
            Target::Slot(owner, i) => {
                if let Some(Frame::Instance(f)) = self.stack.get_mut(owner) {
                    f.values[i] = Some(found.map_or("$".into(), |n| format!("#{n}")));
                }
            }
            Target::Item(at) => {
                if let Some(Frame::Attr(a)) = self.stack.get_mut(at) {
                    a.items.push(Item {
                        val: XVal::Ref(found),
                        pos: None,
                    });
                }
            }
            Target::Inverse { parent, code } => {
                if !self.second {
                    self.record_contribution(HASH_KEY | (id_hash(id) >> 1), parent, code);
                }
            }
            Target::Top => {}
        }
    }

    /// A child element of an attribute element.
    fn attr_child(&mut self, at: usize, name: &str, attrs: Vec<Attr>) -> Frame {
        // An undecided element whose first child is not an instance is the
        // instance itself: turn it into one.
        let decide = match &self.stack[at] {
            Frame::Attr(a) => a.undecided.filter(|_| self.l.entity(name).is_none()),
            _ => None,
        };
        if let Some(declared) = decide {
            let Frame::Attr(a) = std::mem::replace(&mut self.stack[at], Frame::Skip) else {
                return Frame::Skip;
            };
            let target = match (a.slot, a.inverse) {
                (Some(i), _) => Target::Slot(a.owner, i),
                (None, Some((parent, code))) => Target::Inverse { parent, code },
                _ => Target::Top,
            };
            let e = self.entity_of(&a.attrs, declared);
            let inst = self.new_instance(e, &a.attrs, target);
            self.stack[at] = Frame::Instance(inst);
            return self.member_element(at, name, attrs);
        }
        if let Frame::Attr(a) = &mut self.stack[at] {
            a.undecided = None;
            a.attrs.clear();
        }
        let pos = attrs
            .iter()
            .find(|a| local(&a.name) == "pos")
            .map(|a| a.value.clone());
        if let Some(e) = self.l.entity(name) {
            let inverse = match &self.stack[at] {
                Frame::Attr(a) => a.inverse,
                _ => None,
            };
            let target = match inverse {
                Some((parent, code)) => Target::Inverse { parent, code },
                None => Target::Item(at),
            };
            if let Some(r) = attr(&attrs, "ref")
                .or(attr(&attrs, "href"))
                .map(str::to_string)
            {
                let found = self.reference(&r);
                self.finish_ref(target, found, &r);
                if let (Target::Item(at), Some(p)) = (target, pos) {
                    if let Some(Frame::Attr(a)) = self.stack.get_mut(at) {
                        if let Some(last) = a.items.last_mut() {
                            last.pos = Some(p);
                        }
                    }
                }
                return Frame::Skip;
            }
            let e = self.entity_of(&attrs, e);
            return Frame::Instance(self.new_instance(e, &attrs, target));
        }
        let mut n = local(name).to_ascii_lowercase();
        if let Some(s) = n.strip_suffix("-wrapper") {
            n = s.to_string();
        }
        if let Some(&t) = self.l.types.get(&n) {
            let ty = TypeRef::Defined {
                id: t,
                name: self.l.ir.defined_type(t).name.clone(),
            };
            if let TypeRef::Aggregation(a) = self.l.resolve(&ty) {
                if !scalar(&self.l, &a.element) {
                    let owner = match &self.stack[at] {
                        Frame::Attr(a) => a.owner,
                        _ => 0,
                    };
                    return Frame::Attr(Box::new(AttrFrame {
                        owner,
                        slot: None,
                        ty,
                        inverse: None,
                        undecided: None,
                        attrs: Vec::new(),
                        items: Vec::new(),
                        text: String::new(),
                        array_size: None,
                        typed: Some(n),
                    }));
                }
            }
        }
        Frame::Value {
            name: n,
            text: String::new(),
            pos,
        }
    }

    fn text(&mut self, t: String) {
        match self.top() {
            Some(Frame::HeaderField(_, v)) => v.push_str(&t),
            Some(Frame::Value { text, .. }) => text.push_str(&t),
            Some(Frame::Attr(a)) if a.text.len() < (1 << 28) => a.text.push_str(&t),
            _ => {}
        }
    }

    fn end(&mut self) {
        let Some(frame) = self.stack.pop() else {
            return;
        };
        match frame {
            Frame::HeaderField(name, value) => {
                let key = name.trim_start_matches("ex:").to_string();
                self.info
                    .header
                    .push((key.clone(), value.trim().to_string()));
                self.header.push((key, value.trim().to_string()));
            }
            Frame::Value { name, text, pos } => {
                if let Some(Frame::Attr(a)) = self.top() {
                    a.items.push(Item {
                        val: XVal::Typed { name, text },
                        pos,
                    });
                }
            }
            Frame::Attr(a) => self.end_attr(*a),
            Frame::Instance(f) => self.end_instance(f),
            _ => {}
        }
    }

    fn end_attr(&mut self, a: AttrFrame) {
        if !self.second {
            return;
        }
        if let Some(name) = &a.typed {
            let mut fixed = false;
            let v = self
                .l
                .items(&a.ty, &a.items, &a.text, None, &mut fixed, 0)
                .map(|v| format!("{}({v})", name.to_ascii_uppercase()));
            if let Some(Frame::Attr(p)) = self.stack.last_mut() {
                p.items.push(Item {
                    val: XVal::Encoded(v),
                    pos: None,
                });
            }
            return;
        }
        let Some(slot) = a.slot else {
            return;
        };
        let (seq, entity) = match self.stack.get(a.owner) {
            Some(Frame::Instance(f)) => (f.seq, f.entity),
            _ => return,
        };
        let value = if a.undecided.is_some() && a.items.is_empty() && a.text.trim().is_empty() {
            Ok("$".to_string())
        } else {
            let mut fixed = false;
            let r = self.l.items(
                &a.ty,
                &a.items,
                &a.text,
                a.array_size.as_deref(),
                &mut fixed,
                0,
            );
            if fixed {
                let ename = self.l.ir.entity(entity).name.clone();
                self.warn_once(
                    format!("comma {ename}.{slot}"),
                    Some(seq),
                    format!("{ename}: decimal comma read as a point"),
                );
            }
            r
        };
        match value {
            Ok(v) => {
                if let Some(Frame::Instance(f)) = self.stack.get_mut(a.owner) {
                    f.values[slot] = Some(v);
                }
            }
            Err(e) => {
                let ent = self.l.ir.entity(entity);
                let msg = format!("{}.{}: {e}", ent.name, ent.layout[slot].name);
                self.diag(Severity::Error, Some(seq), msg);
            }
        }
    }

    fn end_instance(&mut self, mut f: InstFrame) {
        match f.target {
            Target::Item(at) => {
                if let Some(Frame::Attr(a)) = self.stack.get_mut(at) {
                    a.items.push(Item {
                        val: XVal::Ref(Some(f.seq)),
                        pos: None,
                    });
                }
            }
            Target::Slot(owner, i) => {
                if let Some(Frame::Instance(o)) = self.stack.get_mut(owner) {
                    o.values[i] = Some(format!("#{}", f.seq));
                }
            }
            _ => {}
        }
        if !self.second {
            return;
        }
        // Forward attributes left out because the instance is nested in an
        // inverse attribute of its parents.
        for (parent, code) in self.contributions_of(f.seq) {
            let (x, k) = (code >> 8, (code & 0xff) as usize);
            let Some(inv) = self
                .l
                .ir
                .entities
                .get(x as usize)
                .and_then(|e| e.inverse.get(k))
            else {
                continue;
            };
            let forward = inv.for_attribute.clone();
            let Some(Member::Slot(i)) = self.l.member(f.entity, &forward) else {
                let ename = self.l.ir.entity(f.entity).name.clone();
                self.diag(
                    Severity::Error,
                    Some(f.seq),
                    format!(
                        "{ename} nested in inverse attribute {} has no attribute {forward}",
                        inv.name
                    ),
                );
                continue;
            };
            let r = format!("#{parent}");
            let ty = self.l.ir.entity(f.entity).layout[i].ty.clone();
            if matches!(self.l.resolve(&ty), TypeRef::Aggregation(_)) {
                let v = match f.values[i].take() {
                    Some(old) if old.len() > 2 && old.starts_with('(') => {
                        if old[1..old.len() - 1].split(',').any(|x| x == r) {
                            old
                        } else {
                            format!("{},{r})", &old[..old.len() - 1])
                        }
                    }
                    _ => format!("({r})"),
                };
                f.values[i] = Some(v);
            } else {
                match &f.values[i] {
                    Some(old) if *old != r && old != "$" => {
                        let ename = self.l.ir.entity(f.entity).name.clone();
                        self.diag(
                            Severity::Warning,
                            Some(f.seq),
                            format!(
                                "{ename}.{forward} is {old} but the instance is nested in #{parent}"
                            ),
                        );
                    }
                    _ => f.values[i] = Some(r),
                }
            }
        }
        let ent = self.l.ir.entity(f.entity);
        let mut s = String::with_capacity(64);
        s.push('#');
        s.push_str(&f.seq.to_string());
        s.push('=');
        s.push_str(&ent.name.to_ascii_uppercase());
        s.push('(');
        for (i, (slot, v)) in ent.layout.iter().zip(&f.values).enumerate() {
            if i > 0 {
                s.push(',');
            }
            if slot.derived {
                s.push('*');
            } else {
                s.push_str(v.as_deref().unwrap_or("$"));
            }
        }
        s.push_str(");\n");
        self.start_data();
        self.write(&s);
    }

    /// Reads the document once.
    fn run<S: ByteSource + ?Sized>(
        &mut self,
        src: &S,
        progress: Option<&PassProgress<'_>>,
        detail: &str,
    ) -> Result<(), XmlError> {
        let mut r = XmlReader::new(src);
        let total = src.len();
        let mut next_progress = 0u64;
        loop {
            self.offset = r.offset();
            self.line = r.line();
            match r.next_event()? {
                Event::Start { name, attrs, .. } => self.start(name, attrs),
                Event::End { .. } => self.end(),
                Event::Text(t) => self.text(t),
                Event::Eof => break,
            }
            if r.offset() >= next_progress {
                next_progress = r.offset() + (1 << 18);
                if let Some(p) = progress {
                    p(r.offset(), total, detail);
                }
            }
        }
        if let Some(p) = progress {
            p(total, total, detail);
        }
        Ok(())
    }
}

/// Told `(done, total, detail)` in bytes of the document, for each pass.
pub type PassProgress<'a> = dyn Fn(u64, u64, &str) + 'a;

/// Transcodes an ifcXML document to Part 21.
pub fn transcode<S: ByteSource + ?Sized>(
    src: &S,
    ir: &SchemaIr,
    options: &CheckOptions,
    progress: Option<&PassProgress<'_>>,
) -> Result<Transcoded, String> {
    let root = {
        let n = (src.len() as usize).min(1 << 16);
        let mut head = vec![0u8; n];
        src.read_exact_at(0, &mut head).map_err(|e| e.to_string())?;
        crate::xml::root_of(&head).unwrap_or_default()
    };
    if root.0.eq_ignore_ascii_case("ifcXML") && root.1.to_ascii_lowercase().contains("ifc2x/") {
        return Err("ifcXML 1 (IFC2x) is not supported".into());
    }
    let budget = options.memory_budget.map(|b| b / 4);
    let spill = options.spill.clone();
    let mut out = crate::input::new_store(options, "transcoded data")?;
    let mut pass = Pass {
        second: false,
        l: Lookup::new(ir),
        stack: Vec::new(),
        seq: 0,
        ids: Stash::new(budget, spill.clone()),
        contributions: Stash::new(budget, spill.clone()),
        out: None,
        started: false,
        header: Vec::new(),
        info: XmlInfo {
            root: root.0.clone(),
            namespace: root.1.clone(),
            ..XmlInfo::default()
        },
        diags: Diagnostics::new(options.max_items),
        lines: Vec::new(),
        instance_lines: Stash::new(budget, spill.clone()),
        warned: HashSet::new(),
        offset: 0,
        line: 1,
        io_error: None,
    };
    pass.run(
        src,
        progress,
        "pass 1 of 2: numbering the instances, recording ids and nested relationships",
    )
    .map_err(|e| format!("XML error at {e}"))?;
    if let Some(e) = pass.io_error.take() {
        return Err(e);
    }
    if let Some(p) = progress {
        p(
            src.len(),
            src.len(),
            "sorting the ids and the nested relationships",
        );
    }
    // Sort the ids; report duplicates.
    let ids = std::mem::replace(&mut pass.ids, Stash::new(None, None));
    pass.ids = ids
        .sorted(budget, spill.clone())
        .map_err(|e| e.to_string())?;
    let mut duplicates = 0u64;
    for i in 1..pass.ids.len() {
        if pass.ids.get(i).0 == pass.ids.get(i - 1).0 {
            duplicates += 1;
        }
    }
    // Resolve the references in inverse attributes to sequence numbers.
    let raw = std::mem::replace(&mut pass.contributions, Stash::new(None, None));
    let mut resolved: Stash<(u64, (u64, u32))> = Stash::new(budget, spill.clone());
    let mut unresolved = 0u64;
    for i in 0..raw.len() {
        let (k, v) = raw.get(i);
        let key = if k & HASH_KEY != 0 {
            let h = (k & !HASH_KEY) << 1;
            // The low bit of the hash was dropped: try both.
            let find = |h: u64| {
                let (mut lo, mut hi) = (0usize, pass.ids.len());
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    let (x, s) = pass.ids.get(mid);
                    if x == h {
                        return Some(s);
                    }
                    if x < h {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                None
            };
            match find(h).or_else(|| find(h | 1)) {
                Some(s) => s,
                None => {
                    unresolved += 1;
                    continue;
                }
            }
        } else {
            k
        };
        resolved.push((key, v)).map_err(|e| e.to_string())?;
    }
    drop(raw);
    pass.contributions = resolved.sorted(budget, spill).map_err(|e| e.to_string())?;
    // Second pass: write.
    pass.second = true;
    pass.stack.clear();
    pass.seq = 0;
    pass.info.elements = 0;
    pass.info.instances = 0;
    pass.info.header.clear();
    pass.header.clear();
    pass.out = Some(&mut out);
    pass.run(
        src,
        progress,
        "pass 2 of 2: writing the equivalent STEP data",
    )
    .map_err(|e| format!("XML error at {e}"))?;
    if duplicates > 0 {
        pass.diag(
            Severity::Error,
            None,
            format!("{duplicates} ids are used by more than one element"),
        );
    }
    if unresolved > 0 {
        pass.diag(
            Severity::Error,
            None,
            format!("{unresolved} references in inverse attributes name unknown ids"),
        );
    }
    pass.start_data();
    pass.write("ENDSEC;\nEND-ISO-10303-21;\n");
    if let Some(e) = pass.io_error.take() {
        return Err(format!("writing the transcoded data failed: {e}"));
    }
    let Pass {
        info,
        diags,
        lines,
        instance_lines,
        ..
    } = pass;
    out.finish().map_err(|e| e.to_string())?;
    Ok(Transcoded {
        source: out,
        info,
        diagnostics: diags,
        lines,
        instance_lines,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values() {
        let mut f = false;
        assert_eq!(p21_real("1E-05", &mut f).unwrap(), "1.E-05");
        assert_eq!(p21_real("-.5", &mut f).unwrap(), "-0.5");
        assert_eq!(p21_real("100.0E-3", &mut f).unwrap(), "100.0E-3");
        assert_eq!(p21_real("0", &mut f).unwrap(), "0.");
        assert!(!f);
        assert_eq!(p21_real("0,0254", &mut f).unwrap(), "0.0254");
        assert!(f);
        assert!(p21_real("NAN(SNAN)", &mut f).is_err());
        assert!(p21_real("INF", &mut f).is_err());
        assert_eq!(p21_string("it's \\ é"), "'it''s \\\\ \\X2\\00E9\\X0\\'");
        assert_eq!(p21_logical("unknown", false).unwrap(), ".U.");
        assert!(p21_logical("unknown", true).is_err());
        assert_eq!(p21_enum("notdefined").unwrap(), ".NOTDEFINED.");
    }

    #[test]
    fn schemas_from_namespaces() {
        let s = |ns: &str| schema_of("ifcXML", ns, b"");
        assert_eq!(
            s("http://www.buildingsmart-tech.org/ifcXML/IFC4/Add2").as_deref(),
            Some("IFC4")
        );
        assert_eq!(
            s("https://standards.buildingsmart.org/IFC/RELEASE/IFC4/3/ADD2").as_deref(),
            Some("IFC4X3_ADD2")
        );
        assert_eq!(
            s("https://standards.buildingsmart.org/IFC/RELEASE/IFC4_ADD1").as_deref(),
            Some("IFC4_ADD1")
        );
        assert_eq!(
            s("https://standards.buildingsmart.org/IFC/RELEASE/IFC4X3_RC2").as_deref(),
            Some("IFC4X3_RC2")
        );
        assert_eq!(
            s("http://www.iai-tech.org/ifcXML/IFC2x3/FINAL").as_deref(),
            Some("IFC2X3")
        );
        assert_eq!(
            s("http://www.buildingsmart-tech.org/ifc/IFC4x1/final").as_deref(),
            Some("IFC4X1")
        );
    }
}
