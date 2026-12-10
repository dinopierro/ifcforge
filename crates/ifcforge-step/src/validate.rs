// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Checking instances against a compiled schema.
//!
//! This covers what ISO 10303-21 (clauses 11 and 12) and the schema's
//! declarations say about each instance on its own: known and instantiable
//! entity types, valid complex combinations (ISO 10303-11, Annex B),
//! parameter count, `$` only for OPTIONAL attributes, `*` exactly for
//! attributes redeclared as derived, value kinds, enumeration items, SELECT
//! members, aggregate sizes, string and binary widths, and references to
//! existing instances of a compatible type. Rules that need the expression
//! evaluator (WHERE, UNIQUE, inverse cardinalities, global rules) are not
//! part of this pass.
//!
//! Instances are decoded one at a time in file order, so memory stays at
//! the index plus one read block.

use std::collections::HashMap;
use std::io;

use ifcforge_express::ast::AggregationKind;
use ifcforge_schema::{Bound, EntityId, SchemaIr, Slot, TypeRef, Underlying};

use crate::population::Population;
use crate::reader::{COMPLEX, Diagnostic, Diagnostics, Severity};
use crate::value::{InstanceBody, MAX_DEPTH, Record, Value};

/// Result of [`validate`].
#[derive(Debug, Clone)]
pub struct Validation {
    pub diagnostics: Diagnostics,
    /// Instances decoded and checked.
    pub checked: u64,
    /// Instances whose type the schema does not know, by type name.
    pub unknown_types: Vec<(String, u64)>,
}

/// Checks every instance of `file` (a Part 21 file, or any other
/// [`Population`]) against `schema`.
pub fn validate<P: Population + ?Sized>(file: &P, schema: &SchemaIr) -> io::Result<Validation> {
    validate_with(file, schema, None)
}

/// [`validate`], calling `progress` now and then with the instances
/// checked so far.
pub fn validate_with<P: Population + ?Sized>(
    file: &P,
    schema: &SchemaIr,
    progress: Option<&crate::source::Progress>,
) -> io::Result<Validation> {
    let mut v = Validator::new(file, schema);
    file.for_each_instance(&mut |pos, decoded| {
        v.checked += 1;
        if v.checked & 0xffff == 0 {
            if let Some(p) = progress {
                p.call(v.checked);
            }
        }
        let id = file.id(pos);
        let offset = file.span(pos).0;
        match decoded {
            Err(e) => v.report(Severity::Error, offset + e.offset as u64, id, e.message),
            Ok(inst) => {
                for w in inst.warnings {
                    v.report(Severity::Warning, offset + w.offset as u64, id, w.message);
                }
                v.instance(pos, offset, id, &inst.body);
            }
        }
        true
    })?;
    let mut unknown: Vec<(String, u64)> = v
        .unknown
        .iter()
        .map(|(&t, &n)| (file.type_names()[t as usize].clone(), n))
        .collect();
    unknown.sort();
    Ok(Validation {
        diagnostics: v.diags,
        checked: v.checked,
        unknown_types: unknown,
    })
}

/// Checks instance `#id` alone against `schema`, as [`validate`] checks
/// each instance (`None` when there is no such instance).
pub fn validate_instance<P: Population + ?Sized>(
    file: &P,
    schema: &SchemaIr,
    id: u64,
) -> Option<Validation> {
    let pos = file.position(id)?;
    let mut v = Validator::new(file, schema);
    v.checked = 1;
    let offset = file.span(pos).0;
    match file.decode_at(pos) {
        Err(e) => v.report(Severity::Error, offset + e.offset as u64, id, e.message),
        Ok(inst) => {
            for w in inst.warnings {
                v.report(Severity::Warning, offset + w.offset as u64, id, w.message);
            }
            v.instance(pos, offset, id, &inst.body);
        }
    }
    let unknown = v
        .unknown
        .iter()
        .map(|(&t, &n)| (file.type_names()[t as usize].clone(), n))
        .collect();
    Some(Validation {
        diagnostics: v.diags,
        checked: 1,
        unknown_types: unknown,
    })
}

/// Checks one value against a type of the schema, as validation checks
/// attribute values: kinds, enumeration items, SELECT members, aggregate
/// sizes, widths, and references to existing instances of `population` of
/// a compatible type. `$` and `*` are not values: the caller decides
/// where they are allowed.
pub fn check_value<P: Population + ?Sized>(
    population: &P,
    schema: &SchemaIr,
    value: &Value,
    ty: &TypeRef,
) -> Result<(), String> {
    Validator::new(population, schema).value(value, ty, 0)
}

struct Validator<'a, P: ?Sized> {
    file: &'a P,
    ir: &'a SchemaIr,
    /// Entity of each type name of the file.
    entity_of: Vec<Option<EntityId>>,
    /// Why an entity cannot be instantiated on its own (`None`: it can).
    instantiable: HashMap<EntityId, Option<String>>,
    /// Whether instances of a file type are valid values of an entity type.
    compatible: HashMap<(u32, EntityId), bool>,
    unknown: HashMap<u32, u64>,
    diags: Diagnostics,
    checked: u64,
    /// Problems of the instance being checked.
    problems: Vec<(Severity, String)>,
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "'$'",
        Value::Derived => "'*'",
        Value::Integer(_) => "an integer",
        Value::Real(_) => "a real",
        Value::String(_) => "a string",
        Value::Binary(_) => "a binary",
        Value::Enumeration(_) => "an enumeration",
        Value::Ref(_) | Value::ConstantRef(_) => "a reference",
        Value::ValueRef(_) | Value::ConstantValueRef(_) => "a value reference",
        Value::Typed(..) => "a typed value",
        Value::List(_) => "a list",
    }
}

fn fixed(b: &Bound) -> Option<i64> {
    match b {
        Bound::Fixed(n) => Some(*n),
        _ => None,
    }
}

impl<'a, P: Population + ?Sized> Validator<'a, P> {
    fn new(file: &'a P, ir: &'a SchemaIr) -> Self {
        let entity_of = file
            .type_names()
            .iter()
            .map(|n| ir.entity_by_name(n).map(|e| e.id))
            .collect();
        Self {
            file,
            ir,
            entity_of,
            instantiable: HashMap::new(),
            compatible: HashMap::new(),
            unknown: HashMap::new(),
            diags: Diagnostics::new(file.options().max_diagnostics),
            checked: 0,
            problems: Vec::new(),
        }
    }

    fn report(&mut self, severity: Severity, offset: u64, id: u64, message: String) {
        let severity = if self.file.options().strict {
            Severity::Error
        } else {
            severity
        };
        self.diags.push(Diagnostic {
            severity,
            offset,
            instance: Some(id),
            message,
        });
    }

    fn problem(&mut self, message: String) {
        self.problems.push((Severity::Error, message));
    }

    fn instance(&mut self, pos: usize, offset: u64, id: u64, body: &InstanceBody) {
        match body {
            InstanceBody::Simple(r) => self.simple(pos, r),
            InstanceBody::Complex(records) => self.complex(records),
        }
        for (severity, message) in std::mem::take(&mut self.problems) {
            self.report(severity, offset, id, message);
        }
    }

    fn simple(&mut self, pos: usize, r: &Record) {
        let t = self.file.type_index(pos);
        let Some(entity) = self.entity_of.get(t as usize).copied().flatten() else {
            *self.unknown.entry(t).or_default() += 1;
            return;
        };
        let ir = self.ir;
        let e = ir.entity(entity);
        let why = self
            .instantiable
            .entry(entity)
            .or_insert_with(|| {
                if e.referenced_only {
                    Some(format!(
                        "'{}' is only referenced, not used, by the schema",
                        e.name
                    ))
                } else {
                    ir.check_combination(&ir.supertype_closure(entity)).err()
                }
            })
            .clone();
        if let Some(why) = why {
            self.problem(format!("{} cannot be instantiated: {why}", r.name));
        }
        if r.params.len() != e.layout.len() {
            self.problem(format!(
                "{} has {} attributes, {} given",
                r.name,
                e.layout.len(),
                r.params.len()
            ));
            return;
        }
        for (slot, v) in e.layout.iter().zip(&r.params) {
            self.slot(&r.name, slot, v);
        }
    }

    fn slot(&mut self, entity: &str, slot: &Slot, v: &Value) {
        let msg = match v {
            Value::Derived if slot.derived => None,
            Value::Derived => {
                Some("'*' is only allowed for attributes redeclared as derived".into())
            }
            _ if slot.derived => Some("must be '*': the attribute is derived".into()),
            Value::Null if slot.optional => None,
            Value::Null => Some("'$' for an attribute that is not OPTIONAL".into()),
            _ => self.value(v, &slot.ty, 0).err(),
        };
        if let Some(m) = msg {
            self.problem(format!("{entity}.{}: {m}", slot.name));
        }
    }

    fn complex(&mut self, records: &[Record]) {
        let ir = self.ir;
        let mut ids = Vec::new();
        for (i, r) in records.iter().enumerate() {
            if i > 0 && records[i - 1].name >= r.name {
                self.problem(format!(
                    "partial entities must be in alphabetical order, without repetition ('{}' after '{}')",
                    r.name,
                    records[i - 1].name
                ));
            }
            match ir.entity_by_name(&r.name) {
                Some(e) => ids.push(e.id),
                None => self.problem(format!("unknown entity '{}'", r.name)),
            }
        }
        if ids.len() != records.len() {
            return;
        }
        if let Err(why) = ir.check_combination(&ids) {
            self.problem(format!("invalid complex instance: {why}"));
        }
        for (r, &id) in records.iter().zip(&ids) {
            let e = ir.entity(id);
            let own: Vec<_> = e
                .explicit
                .iter()
                .filter(|a| a.redeclares.is_none())
                .collect();
            if own.len() != r.params.len() {
                self.problem(format!(
                    "partial entity {} has {} attributes, {} given",
                    r.name,
                    own.len(),
                    r.params.len()
                ));
                continue;
            }
            for (a, v) in own.iter().zip(&r.params) {
                // Derived when a subtype in the combination redeclares it so.
                let derived = ids.iter().any(|&s| {
                    ir.entity(s).derived.iter().any(|d| {
                        d.redeclares.as_ref().is_some_and(|o| {
                            o.entity == id && o.attribute.eq_ignore_ascii_case(&a.name)
                        })
                    })
                });
                let slot = Slot {
                    name: a.name.clone(),
                    origin: ifcforge_schema::AttributeOrigin {
                        entity: id,
                        attribute: a.name.clone(),
                    },
                    ty: a.ty.clone(),
                    optional: a.optional,
                    derived,
                };
                self.slot(&r.name, &slot, v);
            }
        }
    }

    /// Whether `#target` may be a value of entity type `entity`.
    fn reference(&mut self, target: u64, entity: EntityId) -> Result<(), String> {
        let Some(pos) = self.file.position(target) else {
            let external = self
                .file
                .references()
                .iter()
                .any(|r| r.name == Value::Ref(target));
            return if external {
                Ok(())
            } else {
                Err(format!("#{target} does not exist"))
            };
        };
        let t = self.file.type_index(pos);
        if t == COMPLEX {
            // Checking it needs the target decoded; its own check covers it.
            return Ok(());
        }
        let Some(actual) = self.entity_of.get(t as usize).copied().flatten() else {
            return Ok(()); // Unknown type, reported on its own.
        };
        let ir = self.ir;
        let ok = *self
            .compatible
            .entry((t, entity))
            .or_insert_with(|| ir.is_subtype_of(actual, entity));
        if ok {
            Ok(())
        } else {
            Err(format!(
                "#{target} is {}, not {}",
                ir.entity(actual).name,
                ir.entity(entity).name
            ))
        }
    }

    fn value(&mut self, v: &Value, ty: &TypeRef, depth: u32) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err("type nested too deeply".into());
        }
        // Edition 3 references: an external value declared in the
        // REFERENCE section, or a constant of the schema.
        match v {
            Value::ValueRef(n) => {
                let declared = self.file.references().iter().any(|r| r.name == *v);
                return if declared {
                    Ok(())
                } else {
                    Err(format!("@{n} is not declared in the REFERENCE section"))
                };
            }
            Value::ConstantRef(name) | Value::ConstantValueRef(name) => {
                let known = self
                    .ir
                    .constants
                    .iter()
                    .any(|c| c.name.name.eq_ignore_ascii_case(name));
                return if known {
                    Ok(())
                } else {
                    Err(format!("the schema has no constant {name}"))
                };
            }
            _ => {}
        }
        let expected = |what: &str| Err(format!("expected {what}, found {}", kind(v)));
        match ty {
            TypeRef::Integer => match v {
                Value::Integer(_) => Ok(()),
                _ => expected("an INTEGER"),
            },
            TypeRef::Real { .. } => match v {
                Value::Real(_) => Ok(()),
                Value::Integer(_) => {
                    self.problems.push((
                        Severity::Warning,
                        "a REAL written as an integer (it needs a decimal point)".into(),
                    ));
                    Ok(())
                }
                _ => expected("a REAL"),
            },
            TypeRef::Number => match v {
                Value::Integer(_) | Value::Real(_) => Ok(()),
                _ => expected("a NUMBER"),
            },
            TypeRef::Boolean => match v {
                Value::Enumeration(e) if e == "T" || e == "F" => Ok(()),
                _ => expected("a BOOLEAN (.T. or .F.)"),
            },
            TypeRef::Logical => match v {
                Value::Enumeration(e) if e == "T" || e == "F" || e == "U" => Ok(()),
                _ => expected("a LOGICAL (.T., .F. or .U.)"),
            },
            TypeRef::String { width } => match v {
                Value::String(s) => {
                    if let Some(w) = width {
                        if let Some(n) = fixed(&w.width) {
                            let len = s.chars().count() as i64;
                            if (w.fixed && len != n) || len > n {
                                return Err(format!("string of {len} characters, width {n}"));
                            }
                        }
                    }
                    Ok(())
                }
                _ => expected("a STRING"),
            },
            TypeRef::Binary { width } => match v {
                Value::Binary(b) => {
                    if let Some(w) = width {
                        if let Some(n) = fixed(&w.width) {
                            let len = b.bits as i64;
                            if (w.fixed && len != n) || len > n {
                                return Err(format!("binary of {len} bits, width {n}"));
                            }
                        }
                    }
                    Ok(())
                }
                _ => expected("a BINARY"),
            },
            TypeRef::Entity { id, name } => match v {
                Value::Ref(n) => self.reference(*n, *id),
                Value::ConstantRef(_) => Ok(()),
                _ => expected(&format!("a reference to {name}")),
            },
            TypeRef::Defined { id, name } => {
                let ir = self.ir;
                match &ir.defined_type(*id).underlying {
                    Underlying::Alias { ty, .. } => self.value(v, ty, depth + 1),
                    Underlying::Enumeration { all_items, .. } => match v {
                        Value::Enumeration(e) => {
                            if all_items.iter().any(|i| i.eq_ignore_ascii_case(e)) {
                                Ok(())
                            } else {
                                Err(format!("'.{e}.' is not an item of {name}"))
                            }
                        }
                        _ => expected(&format!("an item of {name}")),
                    },
                    Underlying::Select { leaves, .. } => self.select(v, name, leaves, depth),
                }
            }
            TypeRef::Aggregation(a) => {
                let Value::List(items) = v else {
                    return expected("a list");
                };
                let n = items.len() as i64;
                let lo = fixed(&a.lower);
                let hi = fixed(&a.upper);
                let size_ok = if a.aggregation == AggregationKind::Array {
                    match (lo, hi) {
                        (Some(l), Some(h)) => n == h - l + 1,
                        _ => true,
                    }
                } else {
                    lo.is_none_or(|l| n >= l) && hi.is_none_or(|h| n <= h)
                };
                if !size_ok {
                    let bounds = |b: Option<i64>| b.map_or("?".to_owned(), |x| x.to_string());
                    return Err(format!(
                        "{n} elements, expected [{}:{}]",
                        bounds(lo),
                        bounds(hi)
                    ));
                }
                for (i, item) in items.iter().enumerate() {
                    let r = match item {
                        Value::Null if a.optional => Ok(()),
                        Value::Null => Err("'$' in an aggregate that is not OPTIONAL".into()),
                        _ => self.value(item, &a.element, depth + 1),
                    };
                    if let Err(m) = r {
                        return Err(format!("element {}: {m}", i + 1));
                    }
                }
                Ok(())
            }
            TypeRef::Generic { .. } | TypeRef::GenericEntity { .. } | TypeRef::Aggregate { .. } => {
                Ok(())
            }
        }
    }

    /// A value of a SELECT type: an entity reference or `TYPE(value)`.
    fn select(
        &mut self,
        v: &Value,
        select: &str,
        leaves: &[TypeRef],
        depth: u32,
    ) -> Result<(), String> {
        match v {
            Value::Ref(n) => {
                let entities: Vec<EntityId> = leaves
                    .iter()
                    .filter_map(|l| match l {
                        TypeRef::Entity { id, .. } => Some(*id),
                        _ => None,
                    })
                    .collect();
                if entities.is_empty() {
                    return Err(format!("{select} has no entity type, found a reference"));
                }
                for e in entities {
                    match self.reference(*n, e) {
                        Ok(()) => return Ok(()),
                        Err(m) if m.ends_with("does not exist") => return Err(m),
                        Err(_) => {}
                    }
                }
                Err(format!("#{n} is not an entity of {select}"))
            }
            Value::ConstantRef(_) => Ok(()),
            Value::Typed(name, inner) => {
                let ir = self.ir;
                let member = leaves.iter().find_map(|l| match l {
                    TypeRef::Defined { id, name: n } if n.eq_ignore_ascii_case(name) => Some(*id),
                    _ => None,
                });
                let Some(id) = member else {
                    return Err(format!("{name} is not a type of {select}"));
                };
                let ty = TypeRef::Defined {
                    id,
                    name: ir.defined_type(id).name.clone(),
                };
                if matches!(**inner, Value::Null | Value::Derived) {
                    return Err(format!("{name}({}) has no value", kind(inner)));
                }
                self.value(inner, &ty, depth + 1)
            }
            _ => Err(format!(
                "a value of {select} must be a reference or TYPE(value), found {}",
                kind(v)
            )),
        }
    }
}
