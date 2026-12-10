// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Coverage of the official IFC schemas (IFC2X3 TC1, IFC4 ADD2 TC1,
//! IFC4X3 ADD2) in every format: a population with one instance of every
//! entity that can be instantiated, every explicit attribute given a value
//! of its type (simple values, enumerations, SELECT values typed or
//! referenced, nested aggregates, references), is written as STEP, ifcXML
//! and ifcZIP (holding either), read back, and compared value by value.
//! `IFCFORGE_PRINT_COVERAGE=1` prints the figures of docs/coverage.md.

use std::collections::HashMap;
use std::path::PathBuf;

use ifcforge_model::xml::{XmlEncoding, write_ifcxml_with};
use ifcforge_model::zipped::{Inner, write_ifczip};
use ifcforge_model::{Model, OpenOptions, SchemaIr, SchemaLibrary, Value};
use ifcforge_schema::ir::{Bound, TypeRef, Underlying};
use ifcforge_step::{Binary, InstanceBody, Population, Record};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn library() -> Option<SchemaLibrary> {
    let dir = root().join("schemas");
    let all = ["IFC2X3_TC1", "IFC4_ADD2_TC1", "IFC4X3_ADD2"];
    if all.iter().all(|id| dir.join(format!("{id}.exp")).exists()) {
        Some(SchemaLibrary::new(dir))
    } else {
        assert!(
            std::env::var("IFCFORGE_REQUIRE_SCHEMAS").as_deref() != Ok("1"),
            "schemas are missing"
        );
        None
    }
}

/// Builds the values of the population.
struct Gen<'a> {
    ir: &'a SchemaIr,
    /// Entity → the id of an instance of it or of a subtype.
    instance_of: HashMap<u32, u64>,
    /// What the values exercise, for the figures.
    seen: HashMap<&'static str, usize>,
}

impl Gen<'_> {
    fn count(&mut self, what: &'static str) {
        *self.seen.entry(what).or_default() += 1;
    }

    /// The number of choices of `ty`: items of the first enumeration or
    /// leaves of the first SELECT met, through aliases and aggregates.
    fn choices(&self, ty: &TypeRef, depth: u32) -> usize {
        if depth > 12 {
            return 1;
        }
        match ty {
            TypeRef::Aggregation(a) => self.choices(&a.element, depth + 1),
            TypeRef::Defined { id, .. } => match &self.ir.defined_type(*id).underlying {
                Underlying::Alias { ty, .. } => self.choices(ty, depth + 1),
                Underlying::Enumeration { all_items, .. } => all_items.len(),
                Underlying::Select { leaves, .. } => leaves.len(),
            },
            _ => 1,
        }
    }

    fn value(&mut self, ty: &TypeRef, depth: u32) -> Value {
        self.chosen(ty, depth, None)
    }

    /// A value of `ty`; `choice` picks the item or leaf of the first
    /// enumeration or SELECT met.
    fn chosen(&mut self, ty: &TypeRef, depth: u32, choice: Option<usize>) -> Value {
        if depth > 12 {
            return Value::Null;
        }
        match ty {
            TypeRef::Integer => {
                self.count("integer");
                Value::Integer(7)
            }
            TypeRef::Real { .. } | TypeRef::Number => {
                self.count("real");
                Value::Real(0.25)
            }
            TypeRef::String { .. } => {
                self.count("string");
                Value::String("Text é ü ' \\ <&> 中".into())
            }
            TypeRef::Boolean => {
                self.count("boolean");
                Value::Enumeration("T".into())
            }
            TypeRef::Logical => {
                self.count("logical");
                Value::Enumeration("U".into())
            }
            TypeRef::Binary { .. } => {
                self.count("binary");
                Value::Binary(Binary {
                    bits: 8,
                    bytes: vec![0xA5],
                })
            }
            TypeRef::Entity { id, .. } => match self.instance_of.get(id) {
                Some(&x) => {
                    self.count("reference");
                    Value::Ref(x)
                }
                None => Value::Null,
            },
            TypeRef::Aggregation(a) => {
                let lower = match a.lower {
                    Bound::Fixed(n) => n.max(1) as usize,
                    _ => 1,
                };
                let n = match a.upper {
                    Bound::Fixed(u) if (u as usize) < lower => u.max(1) as usize,
                    _ => lower,
                }
                .min(4);
                self.count("aggregate");
                let items: Vec<Value> = (0..n)
                    .map(|_| self.chosen(&a.element, depth + 1, choice))
                    .collect();
                if items.iter().any(|v| matches!(v, Value::Null)) {
                    return Value::Null;
                }
                Value::List(items)
            }
            TypeRef::Defined { id, .. } => {
                let t = self.ir.defined_type(*id);
                match &t.underlying {
                    Underlying::Alias { ty, .. } => {
                        let ty = ty.clone();
                        self.chosen(&ty, depth + 1, choice)
                    }
                    Underlying::Enumeration { all_items, .. } => {
                        self.count("enumeration");
                        let i = choice.unwrap_or(0).min(all_items.len() - 1);
                        Value::Enumeration(all_items[i].to_ascii_uppercase())
                    }
                    Underlying::Select { leaves, .. } => {
                        // A defined type is written typed; an entity is a
                        // reference. The chosen leaf, or the first that
                        // has a value.
                        let leaves: Vec<TypeRef> = match choice {
                            Some(i) => leaves.get(i).cloned().into_iter().collect(),
                            None => leaves.clone(),
                        };
                        for leaf in leaves {
                            match &leaf {
                                TypeRef::Defined { id, name } => {
                                    let lt = self.ir.defined_type(*id);
                                    let inner = match &lt.underlying {
                                        Underlying::Alias { ty, .. } => {
                                            let ty = ty.clone();
                                            self.value(&ty, depth + 1)
                                        }
                                        Underlying::Enumeration { all_items, .. } => {
                                            Value::Enumeration(all_items[0].to_ascii_uppercase())
                                        }
                                        Underlying::Select { .. } => Value::Null,
                                    };
                                    if !matches!(inner, Value::Null) {
                                        self.count("typed SELECT value");
                                        return Value::Typed(
                                            name.to_ascii_uppercase(),
                                            Box::new(inner),
                                        );
                                    }
                                }
                                TypeRef::Entity { .. } => {
                                    let v = self.value(&leaf, depth + 1);
                                    if !matches!(v, Value::Null) {
                                        self.count("SELECT reference");
                                        return v;
                                    }
                                }
                                _ => {}
                            }
                        }
                        Value::Null
                    }
                }
            }
            _ => Value::Null,
        }
    }
}

/// The figures of one schema.
#[derive(Debug, Default)]
struct Figures {
    entities: usize,
    instantiable: usize,
    attributes: usize,
    filled: usize,
    types: usize,
    /// Instances giving another item or leaf to one attribute.
    variants: usize,
    /// Choices (items, leaves) that have no value to give.
    unfilled: usize,
    seen: Vec<(&'static str, usize)>,
}

/// The population: STEP text, and its figures.
fn population(ir: &SchemaIr, file_schema: &str) -> (Vec<u8>, Figures) {
    let instantiable: Vec<&ifcforge_schema::ir::Entity> =
        ir.entities.iter().filter(|e| !e.is_abstract).collect();
    let ids: HashMap<u32, u64> = instantiable
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id, i as u64 + 1))
        .collect();
    let mut instance_of = HashMap::new();
    for e in &ir.entities {
        if let Some(x) = instantiable
            .iter()
            .find(|x| x.id == e.id || ir.is_subtype_of(x.id, e.id))
        {
            instance_of.insert(e.id, ids[&x.id]);
        }
    }
    let mut g = Gen {
        ir,
        instance_of,
        seen: HashMap::new(),
    };
    let mut f = Figures {
        entities: ir.entities.len(),
        instantiable: instantiable.len(),
        types: ir.types.len(),
        ..Figures::default()
    };
    let mut text = format!(
        "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('ifcforge coverage'),'2;1');\n\
         FILE_NAME('coverage','2026-12-10T00:00:00',(''),(''),'','','');\n\
         FILE_SCHEMA(('{file_schema}'));\nENDSEC;\nDATA;\n"
    );
    let write = |id: u64, name: &str, params: Vec<Value>, text: &mut String| {
        let body = InstanceBody::Simple(Record {
            name: name.to_ascii_uppercase(),
            params,
        });
        ifcforge_step::encode_instance(id, &body, text).unwrap();
        text.push('\n');
    };
    let mut next = instantiable.len() as u64 + 1;
    for e in &instantiable {
        let mut params = Vec::new();
        for slot in &e.layout {
            if slot.derived {
                params.push(Value::Derived);
                continue;
            }
            f.attributes += 1;
            let v = g.value(&slot.ty, 0);
            if !matches!(v, Value::Null) {
                f.filled += 1;
            }
            params.push(v);
        }
        // Every other item or leaf of each attribute, one instance each.
        for (k, slot) in e.layout.iter().enumerate() {
            if slot.derived {
                continue;
            }
            for c in 1..g.choices(&slot.ty, 0) {
                let v = g.chosen(&slot.ty, 0, Some(c));
                if matches!(v, Value::Null) {
                    f.unfilled += 1;
                    continue;
                }
                let mut p = params.clone();
                p[k] = v;
                write(next, &e.name, p, &mut text);
                next += 1;
                f.variants += 1;
            }
        }
        // Optional attributes unset.
        if e.layout.iter().any(|s| s.optional && !s.derived) {
            let p = e
                .layout
                .iter()
                .zip(&params)
                .map(|(s, v)| {
                    if s.optional && !s.derived {
                        Value::Null
                    } else {
                        v.clone()
                    }
                })
                .collect();
            write(next, &e.name, p, &mut text);
            next += 1;
            f.variants += 1;
        }
        write(ids[&e.id], &e.name, params, &mut text);
    }
    text.push_str("ENDSEC;\nEND-ISO-10303-21;\n");
    let mut seen: Vec<_> = g.seen.into_iter().collect();
    seen.sort();
    f.seen = seen;
    (text.into_bytes(), f)
}

/// A value with references renumbered by `map` and numbers compared as
/// reals.
fn canonical(v: &Value, map: &HashMap<u64, u64>) -> Value {
    match v {
        Value::Ref(id) => Value::Ref(map.get(id).copied().unwrap_or(*id)),
        Value::Integer(i) => Value::Real(*i as f64),
        Value::Derived => Value::Null,
        Value::List(items) => Value::List(items.iter().map(|x| canonical(x, map)).collect()),
        Value::Typed(n, inner) => {
            Value::Typed(n.to_ascii_uppercase(), Box::new(canonical(inner, map)))
        }
        Value::Enumeration(e) => Value::Enumeration(e.to_ascii_uppercase()),
        other => other.clone(),
    }
}

/// The differences between two populations, by entity and attribute.
/// ifcXML numbers instances in document order: `renumbered` compares
/// them by position, references mapped.
fn differences(ir: &SchemaIr, a: &Model, b: &Model, renumbered: bool) -> Vec<String> {
    let mut out = Vec::new();
    if a.len() != b.len() {
        out.push(format!("{} instances, read back {}", a.len(), b.len()));
        return out;
    }
    let ident = HashMap::new();
    let map: HashMap<u64, u64> = if renumbered {
        (0..Population::len(a))
            .map(|p| (Population::id(a, p), Population::id(b, p)))
            .collect()
    } else {
        HashMap::new()
    };
    for pos in 0..Population::len(a) {
        let id = Population::id(a, pos);
        let pb = if renumbered {
            Some(pos)
        } else {
            Population::position(b, id)
        };
        let Some(pb) = pb else {
            out.push(format!("#{id} missing"));
            continue;
        };
        let (Ok(x), Ok(y)) = (a.decode_at(pos), b.decode_at(pb)) else {
            out.push(format!("#{id} not decoded"));
            continue;
        };
        let (InstanceBody::Simple(x), InstanceBody::Simple(y)) = (&x.body, &y.body) else {
            continue;
        };
        if !x.name.eq_ignore_ascii_case(&y.name) {
            out.push(format!("#{id} {} read back as {}", x.name, y.name));
            continue;
        }
        let layout = ir.entity_by_name(&x.name).map(|e| &e.layout);
        for (i, (p, q)) in x.params.iter().zip(&y.params).enumerate() {
            if canonical(p, &map) != canonical(q, &ident) {
                let attr = layout
                    .and_then(|l| l.get(i))
                    .map_or("?", |s| s.name.as_str());
                out.push(format!("{}.{attr}: {p:?} read back as {q:?}", x.name));
            }
        }
    }
    out
}

fn reopen(bytes: Vec<u8>, lib: &mut SchemaLibrary) -> Model {
    Model::open_source(Box::new(bytes), lib, OpenOptions::default()).unwrap()
}

/// Writes and reads back the population of schema `id` in every format;
/// the differences go to `failures`.
fn cover(
    lib: &mut SchemaLibrary,
    id: &str,
    file_schema: &str,
    print: bool,
    failures: &mut Vec<String>,
) {
    let ir = lib.by_id(id).unwrap();
    let (step, figures) = population(&ir, file_schema);
    let model = reopen(step, lib);
    assert_eq!(model.len(), figures.instantiable + figures.variants, "{id}");
    let mut formats: Vec<(&str, Vec<u8>)> = Vec::new();
    formats.push(("STEP", model.write_step(Vec::new()).unwrap()));
    let xml = XmlEncoding::for_schema(&ir.name);
    formats.push((
        "ifcXML",
        write_ifcxml_with(&model, Vec::new(), xml).unwrap(),
    ));
    let other = match xml {
        XmlEncoding::Ifc4 => XmlEncoding::Ifc2x3,
        XmlEncoding::Ifc2x3 => XmlEncoding::Ifc4,
    };
    formats.push((
        "ifcXML (other encoding)",
        write_ifcxml_with(&model, Vec::new(), other).unwrap(),
    ));
    formats.push((
        "ifcZIP (STEP)",
        write_ifczip(&model, Vec::new(), "coverage.ifc", Inner::Step).unwrap(),
    ));
    formats.push((
        "ifcZIP (ifcXML)",
        write_ifczip(&model, Vec::new(), "coverage.ifcXML", Inner::Xml).unwrap(),
    ));
    let mut results = Vec::new();
    for (name, bytes) in formats {
        let size = bytes.len();
        let back = match Model::open_source(Box::new(bytes), lib, OpenOptions::default()) {
            Ok(m) => m,
            Err(e) => {
                failures.push(format!("{id} {name}: not read back: {e:?}"));
                continue;
            }
        };
        let diff = differences(&ir, &model, &back, name.contains("XML"));
        results.push((name, size, diff.len()));
        for d in diff.iter().take(20) {
            failures.push(format!("{id} {name}: {d}"));
        }
    }
    // Validation of the population runs to the end (the values are
    // not meant to satisfy the rules).
    let v = model.validate(true).unwrap();
    if print {
        println!(
            "{id}: {} entities, {} instantiable, {} defined types, {} explicit attributes, {} given a value",
            figures.entities,
            figures.instantiable,
            figures.types,
            figures.attributes,
            figures.filled
        );
        println!(
            "  {} more instances for every enumeration item, SELECT leaf and unset optional attribute ({} choices without a value)",
            figures.variants, figures.unfilled
        );
        println!("  values: {:?}", figures.seen);
        for (name, size, n) in &results {
            println!("  {name}: {size} bytes, {n} differences");
        }
        println!(
            "  validation ran: {} instances checked, rules evaluated: {}",
            v.instances.checked,
            v.rules.as_ref().map_or(0, |r| r.evaluations)
        );
    }
}

#[test]
fn every_entity_and_attribute_in_every_format() {
    let Some(mut lib) = library() else { return };
    let print = std::env::var("IFCFORGE_PRINT_COVERAGE").is_ok_and(|v| v == "1");
    let mut failures = Vec::new();
    for (id, file_schema) in [
        ("IFC2X3_TC1", "IFC2X3"),
        ("IFC4_ADD2_TC1", "IFC4"),
        ("IFC4X3_ADD2", "IFC4X3_ADD2"),
    ] {
        cover(&mut lib, id, file_schema, print, &mut failures);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The other registered schemas that a file can name (`FILE_SCHEMA`).
#[test]
fn every_other_registered_schema() {
    let Some(mut lib) = library() else { return };
    let print = std::env::var("IFCFORGE_PRINT_COVERAGE").is_ok_and(|v| v == "1");
    let mut failures = Vec::new();
    let mut covered = 0;
    for e in ifcforge_schema::registry::registry() {
        let official = ["IFC2X3_TC1", "IFC4_ADD2_TC1", "IFC4X3_ADD2"];
        let Some(name) = e.identifiers.first() else {
            continue;
        };
        if official.contains(&e.id) || !root().join("schemas").join(e.file_name()).is_file() {
            continue;
        }
        cover(&mut lib, e.id, name, print, &mut failures);
        covered += 1;
    }
    if print {
        println!("{covered} other schemas covered");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
