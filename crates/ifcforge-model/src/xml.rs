// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Writing a model as ifcXML (ISO 10303-28, buildingSMART configurations),
//! streaming: one element per instance, in file order, every instance at
//! the top level with an `id`, references written as `ref`. Two encodings,
//! chosen by the schema, both read back by `ifcforge-check`:
//!
//! - [`XmlEncoding::Ifc4`] (IFC4 and later, `ifcXML` root): simple values
//!   and lists of them are XML attributes; entity and SELECT values are
//!   child elements (`<OwnerHistory ref="i5" xsi:nil="true"/>`,
//!   `<NominalValue><IfcLabel-wrapper>a</IfcLabel-wrapper></NominalValue>`).
//! - [`XmlEncoding::Ifc2x3`] (IFC2x2 and IFC2x3, `iso_10303_28` root with a
//!   `uos`): every attribute is a child element and entity values are
//!   wrapped in it.
//!
//! Lists of lists are written row by row: flattened with `arraySize` when
//! the rows have the same length, else one `seq-` element per row.

use std::io::{self, Write};

use ifcforge_schema::{Bound, SchemaIr, TypeRef, Underlying};
use ifcforge_step::{COMPLEX, DELETED, InstanceBody, Population, Value};

use crate::Model;

/// How the document is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XmlEncoding {
    /// IFC4 and later: `ifcXML` root, simple values as XML attributes.
    Ifc4,
    /// IFC2x2 and IFC2x3: `iso_10303_28` root, every value an element.
    Ifc2x3,
}

impl XmlEncoding {
    /// The usual encoding for a schema.
    pub fn for_schema(name: &str) -> Self {
        if name.to_ascii_uppercase().starts_with("IFC2X") {
            XmlEncoding::Ifc2x3
        } else {
            XmlEncoding::Ifc4
        }
    }
}

/// The XML namespace for a schema.
pub fn namespace(schema: &str) -> String {
    let up = schema.to_ascii_uppercase();
    if up.starts_with("IFC2X") {
        format!("http://www.iai-international.org/ifcXML2/{up}")
    } else if up == "IFC4" || up.starts_with("IFC4_") {
        "http://www.buildingsmart-tech.org/ifcXML/IFC4/Add2".into()
    } else if up == "IFC4X3_ADD2" {
        "https://standards.buildingsmart.org/IFC/RELEASE/IFC4_3/IFC4X3_ADD2".into()
    } else {
        format!("https://standards.buildingsmart.org/IFC/RELEASE/{up}")
    }
}

/// The XML namespace for a model: the official one of its release, or
/// `.../IFC/RELEASE/<FILE_SCHEMA name>` for releases that have none (so
/// that the exact release is read back).
fn namespace_of(ir: &SchemaIr, header: &ifcforge_step::Header) -> String {
    let declared = header
        .entities
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case("FILE_SCHEMA"))
        .and_then(|r| match r.params.first() {
            Some(Value::List(items)) => items.iter().find_map(|x| match x {
                Value::String(s) => Some(s.clone()),
                _ => None,
            }),
            _ => None,
        });
    let entry = declared
        .as_deref()
        .and_then(ifcforge_schema::registry::resolve_file_schema)
        .filter(|(e, m)| {
            *m == ifcforge_schema::registry::Match::Exact
                && e.express.eq_ignore_ascii_case(&ir.name)
        })
        .map(|(e, _)| e);
    match entry {
        Some(e)
            if matches!(
                e.id,
                "IFC2X3_TC1" | "IFC4_ADD2_TC1" | "IFC4X3_ADD2" | "IFC2X2_ADD1"
            ) =>
        {
            namespace(&ir.name)
        }
        Some(e) => format!(
            "https://standards.buildingsmart.org/IFC/RELEASE/{}",
            e.identifiers.first().copied().unwrap_or(e.id)
        ),
        None => namespace(&ir.name),
    }
}

const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";

/// Writes `model` as ifcXML in the usual encoding of its schema.
pub fn write_ifcxml<W: Write>(model: &Model, out: W) -> io::Result<W> {
    write_ifcxml_with(model, out, XmlEncoding::for_schema(&model.schema().name))
}

/// Writes `model` as ifcXML in `encoding`.
pub fn write_ifcxml_with<W: Write>(model: &Model, out: W, encoding: XmlEncoding) -> io::Result<W> {
    let mut w = XmlWriter {
        ir: model.schema(),
        model,
        out,
        encoding,
        names: vec![None; Population::type_names(model).len()],
        line: String::with_capacity(1024),
        children: String::with_capacity(1024),
    };
    w.document()?;
    Ok(w.out)
}

/// What a type is, for the layout.
#[derive(Debug, Clone)]
enum Kind {
    /// Written as text; `true` for strings (which cannot go in a list
    /// separated by spaces).
    Scalar(bool),
    Entity,
    Select,
    Agg(Box<Kind>, Option<i64>),
}

fn kind(ir: &SchemaIr, ty: &TypeRef, depth: u32) -> Kind {
    if depth > 32 {
        return Kind::Scalar(false);
    }
    match ty {
        TypeRef::String { .. } => Kind::Scalar(true),
        TypeRef::Entity { .. } | TypeRef::GenericEntity { .. } => Kind::Entity,
        TypeRef::Defined { id, .. } => match &ir.defined_type(*id).underlying {
            Underlying::Alias { ty, .. } => kind(ir, ty, depth + 1),
            Underlying::Enumeration { .. } => Kind::Scalar(false),
            Underlying::Select { .. } => Kind::Select,
        },
        TypeRef::Aggregation(a) => {
            let fixed = match (&a.lower, &a.upper) {
                (Bound::Fixed(l), Bound::Fixed(u)) if l == u => Some(*l),
                _ => None,
            };
            Kind::Agg(Box::new(kind(ir, &a.element, depth + 1)), fixed)
        }
        TypeRef::Aggregate { of, .. } => Kind::Agg(Box::new(kind(ir, of, depth + 1)), None),
        _ => Kind::Scalar(false),
    }
}

/// The element type of an aggregate type, through aliases.
fn element_of<'t>(ir: &'t SchemaIr, ty: &'t TypeRef) -> Option<&'t TypeRef> {
    let mut t = ty;
    for _ in 0..32 {
        match t {
            TypeRef::Aggregation(a) => return Some(&a.element),
            TypeRef::Defined { id, .. } => match &ir.defined_type(*id).underlying {
                Underlying::Alias { ty, .. } => t = ty,
                _ => return None,
            },
            _ => return None,
        }
    }
    None
}

/// A wrapper element name for a value of `ty` in a list.
fn wrapper(ir: &SchemaIr, ty: &TypeRef, encoding: XmlEncoding) -> String {
    let base = match ty {
        TypeRef::Defined { id, .. } => ir.defined_type(*id).name.clone(),
        TypeRef::Integer => "ex:long".into(),
        TypeRef::Real { .. } | TypeRef::Number => "ex:double".into(),
        TypeRef::Boolean => "ex:boolean".into(),
        TypeRef::Logical => "ex:logical".into(),
        TypeRef::Binary { .. } => "ex:hexBinary".into(),
        _ => "ex:string".into(),
    };
    match encoding {
        XmlEncoding::Ifc4 => format!("{base}-wrapper"),
        XmlEncoding::Ifc2x3 => base,
    }
}

fn bad(m: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, m)
}

/// Escapes text for an attribute value (`attr`) or element content.
fn escape(s: &str, attr: bool, out: &mut String) -> io::Result<()> {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attr => out.push_str("&quot;"),
            '\t' if attr => out.push_str("&#9;"),
            '\n' if attr => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' | '\n' => out.push(c),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {
                return Err(bad(format!(
                    "the character U+{:04X} cannot be written in XML 1.0",
                    c as u32
                )));
            }
            c => out.push(c),
        }
    }
    Ok(())
}

/// `xs:double` text of a real.
fn real_text(x: f64) -> io::Result<String> {
    if !x.is_finite() {
        return Err(bad(format!(
            "{x} cannot be written (no NaN or infinity in IFC)"
        )));
    }
    Ok(format!("{x:?}"))
}

struct XmlWriter<'m, W: Write> {
    ir: &'m SchemaIr,
    model: &'m Model,
    out: W,
    encoding: XmlEncoding,
    /// Entity names by type index (the schema's spelling).
    names: Vec<Option<String>>,
    /// The start tag being built.
    line: String,
    /// The child elements of the instance being built.
    children: String,
}

impl<W: Write> XmlWriter<'_, W> {
    fn document(&mut self) -> io::Result<()> {
        let ns = namespace_of(self.ir, &self.model.header);
        let configuration = format!("i_{}", self.ir.name.to_ascii_lowercase());
        let mut head = String::new();
        head.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        let fields = self.header_fields();
        match self.encoding {
            XmlEncoding::Ifc4 => {
                head.push_str(&format!(
                    "<ifcXML xmlns=\"{ns}\" xmlns:ifc=\"{ns}\" xmlns:xsi=\"{XSI}\" xmlns:ex=\"urn:iso.org:standard:10303:part(28):version(2):xmlschema:common\">\n<header>\n"
                ));
                for (k, v) in &fields {
                    head.push_str(&format!("<{k}>"));
                    escape(v, false, &mut head)?;
                    head.push_str(&format!("</{k}>\n"));
                }
                head.push_str("</header>\n");
            }
            XmlEncoding::Ifc2x3 => {
                head.push_str(&format!(
                    "<ex:iso_10303_28 xmlns:ex=\"urn:iso.org:standard:10303:part(28):version(2):xmlschema:common\" xmlns:xsi=\"{XSI}\" version=\"2.0\">\n<ex:iso_10303_28_header>\n"
                ));
                for (k, v) in &fields {
                    head.push_str(&format!("<ex:{k}>"));
                    escape(v, false, &mut head)?;
                    head.push_str(&format!("</ex:{k}>\n"));
                }
                head.push_str(&format!(
                    "</ex:iso_10303_28_header>\n<uos id=\"uos_1\" description=\"\" configuration=\"{configuration}\" edo=\"\" xmlns=\"{ns}\" xmlns:ifc=\"{ns}\">\n"
                ));
            }
        }
        self.out.write_all(head.as_bytes())?;
        let mut err: Option<io::Error> = None;
        let model = self.model;
        let mut written = 0u64;
        model.wrote(0);
        model.for_each_instance(&mut |_, decoded| {
            written += 1;
            if written & 0x3ff == 0 {
                model.wrote(written);
            }
            let r = match decoded {
                Ok(inst) => self.instance(inst.id, &inst.body),
                Err(e) => Err(bad(format!("an instance cannot be decoded: {}", e.message))),
            };
            match r {
                Ok(()) => true,
                Err(e) => {
                    err = Some(e);
                    false
                }
            }
        })?;
        if let Some(e) = err {
            return Err(e);
        }
        model.wrote(written);
        let tail = match self.encoding {
            XmlEncoding::Ifc4 => "</ifcXML>\n",
            XmlEncoding::Ifc2x3 => "</uos>\n</ex:iso_10303_28>\n",
        };
        self.out.write_all(tail.as_bytes())?;
        self.out.flush()
    }

    /// The header of ISO 10303-28 from the Part 21 header.
    fn header_fields(&self) -> Vec<(&'static str, String)> {
        let h = &self.model.header;
        let record = |name: &str| {
            h.entities
                .iter()
                .find(|r| r.name.eq_ignore_ascii_case(name))
        };
        let text = |v: Option<&Value>| match v {
            Some(Value::String(s)) => s.clone(),
            Some(Value::List(items)) => items
                .iter()
                .filter_map(|x| match x {
                    Value::String(s) if !s.is_empty() => Some(s.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(", "),
            _ => String::new(),
        };
        let name = record("FILE_NAME");
        let p = |i: usize| text(name.and_then(|r| r.params.get(i)));
        let doc = text(record("FILE_DESCRIPTION").and_then(|r| r.params.first()));
        vec![
            ("name", p(0)),
            ("time_stamp", p(1)),
            ("author", p(2)),
            ("organization", p(3)),
            ("preprocessor_version", p(4)),
            ("originating_system", p(5)),
            ("authorization", p(6)),
            ("documentation", doc),
        ]
    }

    /// The entity name (schema spelling) of instance `#id`.
    fn entity_of(&mut self, id: u64) -> io::Result<String> {
        let pos = self
            .model
            .position(id)
            .ok_or_else(|| bad(format!("#{id} is referenced but does not exist")))?;
        let t = self.model.type_index(pos);
        let raw = match t {
            DELETED => return Err(bad(format!("#{id} is referenced but was deleted"))),
            COMPLEX => match self.model.decode_at(pos) {
                Ok(inst) => inst.body.records()[0].name.clone(),
                Err(e) => return Err(bad(format!("#{id}: {}", e.message))),
            },
            t => {
                if let Some(Some(n)) = self.names.get(t as usize) {
                    return Ok(n.clone());
                }
                Population::type_names(self.model)[t as usize].clone()
            }
        };
        let name = self
            .ir
            .entity_by_name(&raw)
            .map_or(raw.clone(), |e| e.name.clone());
        if t != COMPLEX {
            if let Some(slot) = self.names.get_mut(t as usize) {
                *slot = Some(name.clone());
            }
        }
        Ok(name)
    }

    fn instance(&mut self, id: u64, body: &InstanceBody) -> io::Result<()> {
        let InstanceBody::Simple(r) = body else {
            return Err(bad(format!(
                "#{id} is a complex instance, which ifcXML cannot express"
            )));
        };
        let ir = self.ir;
        let e = ir
            .entity_by_name(&r.name)
            .ok_or_else(|| bad(format!("#{id}: {} is not an entity of {}", r.name, ir.name)))?;
        self.line.clear();
        self.children.clear();
        self.line.push('<');
        self.line.push_str(&e.name);
        self.line.push_str(&format!(" id=\"i{id}\""));
        for (slot, v) in e.layout.iter().zip(&r.params) {
            if slot.derived || matches!(v, Value::Null | Value::Derived) {
                continue;
            }
            self.attribute(id, &slot.name, &slot.ty, v)
                .map_err(|err| bad(format!("#{id} {}.{}: {err}", e.name, slot.name)))?;
        }
        if self.children.is_empty() {
            self.line.push_str("/>\n");
        } else {
            self.line.push_str(">\n");
            let close = format!("</{}>\n", e.name);
            self.line.push_str(&self.children);
            self.line.push_str(&close);
        }
        self.out.write_all(self.line.as_bytes())
    }

    /// The text of a scalar value.
    fn scalar(&self, v: &Value, ty: &TypeRef, out: &mut String) -> io::Result<()> {
        match v {
            Value::Integer(i) => out.push_str(&i.to_string()),
            Value::Real(x) => out.push_str(&real_text(*x)?),
            Value::String(s) => escape(s, true, out)?,
            Value::Enumeration(e) => {
                let logical = matches!(self.resolve(ty), TypeRef::Boolean | TypeRef::Logical);
                match (logical, e.as_str()) {
                    (true, "T") => out.push_str("true"),
                    (true, "F") => out.push_str("false"),
                    (true, "U") => out.push_str("unknown"),
                    _ => out.push_str(&e.to_ascii_lowercase()),
                }
            }
            Value::Binary(b) => {
                if b.bits % 4 != 0 {
                    return Err(bad(format!(
                        "a binary of {} bits cannot be written as hexadecimal",
                        b.bits
                    )));
                }
                let nibbles = b.bits / 4;
                let hex: String = b.bytes.iter().map(|x| format!("{x:02X}")).collect();
                out.push_str(&hex[hex.len() - nibbles..]);
            }
            Value::Typed(_, inner) => self.scalar(inner, ty, out)?,
            Value::List(items) => {
                let element = element_of(self.ir, ty).unwrap_or(ty);
                for (k, x) in items.iter().enumerate() {
                    if k > 0 {
                        out.push(' ');
                    }
                    self.scalar(x, element, out)?;
                }
            }
            other => return Err(bad(format!("{other:?} is not a simple value"))),
        }
        Ok(())
    }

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

    /// `<name ...>` text for a reference to `#id` (the element name given).
    fn reference(
        &mut self,
        element: &str,
        id: u64,
        typed: bool,
        out: &mut String,
    ) -> io::Result<()> {
        out.push('<');
        out.push_str(element);
        if typed {
            let e = self.entity_of(id)?;
            out.push_str(&format!(" xsi:type=\"{e}\""));
        }
        out.push_str(&format!(" ref=\"i{id}\" xsi:nil=\"true\"/>"));
        Ok(())
    }

    /// A SELECT value of a defined type, as a wrapper element.
    fn typed(&mut self, name: &str, inner: &Value, out: &mut String) -> io::Result<()> {
        let t = self
            .ir
            .types
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| bad(format!("{name} is not a type of {}", self.ir.name)))?;
        let tag = match self.encoding {
            XmlEncoding::Ifc4 => format!("{}-wrapper", t.name),
            XmlEncoding::Ifc2x3 => t.name.clone(),
        };
        let ty = TypeRef::Defined {
            id: t.id,
            name: t.name.clone(),
        };
        out.push_str(&format!("<{tag}>"));
        // An aggregate of entities (IfcPropertySetDefinitionSet): one
        // reference per item.
        if let Kind::Agg(k, _) = kind(self.ir, &ty, 0) {
            if matches!(*k, Kind::Entity | Kind::Select) {
                let Value::List(items) = inner else {
                    return Err(bad(format!("{inner:?} is not a list")));
                };
                let element = element_of(self.ir, &ty).unwrap_or(&ty).clone();
                for x in items {
                    self.item(x, &element, &k, out)?;
                }
                out.push_str(&format!("</{tag}>"));
                return Ok(());
            }
        }
        let mut text = String::new();
        self.scalar(inner, &ty, &mut text)?;
        out.push_str(&text);
        out.push_str(&format!("</{tag}>"));
        Ok(())
    }

    /// One item of a list of entities or SELECT values.
    fn item(&mut self, v: &Value, element: &TypeRef, k: &Kind, out: &mut String) -> io::Result<()> {
        match (v, k) {
            (Value::Ref(id), Kind::Entity | Kind::Select) => {
                let e = self.entity_of(*id)?;
                self.reference(&e, *id, false, out)
            }
            (Value::Typed(name, inner), Kind::Select) => self.typed(name, inner, out),
            (v, Kind::Scalar(_)) => {
                let tag = wrapper(self.ir, element, self.encoding);
                out.push_str(&format!("<{tag}>"));
                self.scalar(v, element, out)?;
                out.push_str(&format!("</{tag}>"));
                Ok(())
            }
            (Value::Null, _) => Err(bad("an unset item ($) in a list cannot be written".into())),
            (v, _) => Err(bad(format!("{v:?} does not fit the list"))),
        }
    }

    fn attribute(&mut self, _id: u64, name: &str, ty: &TypeRef, v: &Value) -> io::Result<()> {
        let k = kind(self.ir, ty, 0);
        let v = match (v, &k) {
            (Value::Typed(_, inner), k) if !matches!(k, Kind::Select) => inner.as_ref(),
            _ => v,
        };
        let mut c = String::new();
        let ifc4 = self.encoding == XmlEncoding::Ifc4;
        match &k {
            Kind::Scalar(_) => {
                let mut text = String::new();
                self.scalar(v, ty, &mut text)?;
                if ifc4 {
                    self.line.push_str(&format!(" {name}=\"{text}\""));
                    return Ok(());
                }
                c.push_str(&format!("<{name}>{text}</{name}>"));
            }
            Kind::Entity | Kind::Select => match v {
                Value::Ref(id) => {
                    if ifc4 {
                        self.reference(name, *id, matches!(k, Kind::Select), &mut c)?;
                    } else {
                        c.push_str(&format!("<{name}>"));
                        let e = self.entity_of(*id)?;
                        self.reference(&e, *id, false, &mut c)?;
                        c.push_str(&format!("</{name}>"));
                    }
                }
                Value::Typed(t, inner) if matches!(k, Kind::Select) => {
                    c.push_str(&format!("<{name}>"));
                    self.typed(t, inner, &mut c)?;
                    c.push_str(&format!("</{name}>"));
                }
                other => {
                    return Err(bad(format!(
                        "{other:?} is not a reference{}",
                        if matches!(k, Kind::Select) {
                            " or a typed value"
                        } else {
                            ""
                        }
                    )));
                }
            },
            Kind::Agg(inner, _) => {
                let Value::List(items) = v else {
                    return Err(bad(format!("{v:?} is not a list")));
                };
                let element = element_of(self.ir, ty).unwrap_or(ty).clone();
                match inner.as_ref() {
                    Kind::Scalar(false) if ifc4 && !items.is_empty() => {
                        let mut text = String::new();
                        self.scalar(v, ty, &mut text)?;
                        self.line.push_str(&format!(" {name}=\"{text}\""));
                        return Ok(());
                    }
                    Kind::Agg(leaf, fixed) => {
                        self.rows(name, items, &element, leaf, *fixed, &mut c)?;
                    }
                    k => {
                        c.push_str(&format!("<{name}>"));
                        for x in items {
                            self.item(x, &element, k, &mut c)?;
                        }
                        c.push_str(&format!("</{name}>"));
                    }
                }
            }
        }
        self.children.push_str(&c);
        self.children.push('\n');
        Ok(())
    }

    /// A list of lists.
    fn rows(
        &mut self,
        name: &str,
        rows: &[Value],
        row_ty: &TypeRef,
        leaf: &Kind,
        fixed: Option<i64>,
        c: &mut String,
    ) -> io::Result<()> {
        let mut lists: Vec<&[Value]> = Vec::with_capacity(rows.len());
        for r in rows {
            match r {
                Value::List(x) => lists.push(x),
                other => return Err(bad(format!("{other:?} is not a row"))),
            }
        }
        let width = lists.first().map_or(0, |r| r.len());
        let uniform = lists.iter().all(|r| r.len() == width) && width > 0;
        let leaf_ty = element_of(self.ir, row_ty).unwrap_or(row_ty).clone();
        if matches!(leaf, Kind::Agg(..)) || matches!(leaf, Kind::Scalar(true)) && !uniform {
            return Err(bad(
                "this nesting of lists cannot be written as ifcXML".into()
            ));
        }
        // Fixed-length rows of numbers: one flat XML attribute (IFC4).
        if self.encoding == XmlEncoding::Ifc4
            && matches!(leaf, Kind::Scalar(false))
            && uniform
            && fixed == Some(width as i64)
        {
            let mut text = String::new();
            for (k, r) in lists.iter().enumerate() {
                for (j, x) in r.iter().enumerate() {
                    if k + j > 0 {
                        text.push(' ');
                    }
                    self.scalar(x, &leaf_ty, &mut text)?;
                }
            }
            self.line.push_str(&format!(" {name}=\"{text}\""));
            return Ok(());
        }
        if uniform {
            c.push_str(&format!(
                "<{name} ex:arraySize=\"{} {width}\">",
                lists.len()
            ));
            for r in &lists {
                for x in r.iter() {
                    self.item(x, &leaf_ty, leaf, c)?;
                }
            }
        } else {
            if !matches!(leaf, Kind::Scalar(false)) {
                return Err(bad(
                    "rows of different lengths of entities or SELECT values cannot be written as ifcXML".into(),
                ));
            }
            c.push_str(&format!("<{name}>"));
            let tag = format!(
                "seq-{}",
                wrapper(self.ir, &leaf_ty, XmlEncoding::Ifc2x3).replace("ex:", "")
            );
            for r in &lists {
                let mut text = String::new();
                for (j, x) in r.iter().enumerate() {
                    if j > 0 {
                        text.push(' ');
                    }
                    self.scalar(x, &leaf_ty, &mut text)?;
                }
                c.push_str(&format!("<{tag}>{text}</{tag}>"));
            }
        }
        c.push_str(&format!("</{name}>"));
        Ok(())
    }
}
