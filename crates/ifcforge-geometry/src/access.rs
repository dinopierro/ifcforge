// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Fast access to instances and attributes by name, resolved through the
//! schema (attribute positions differ between IFC releases).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use ifcforge_model::{Model, SchemaIr, Value};
use ifcforge_schema::EntityId;

use crate::GeomError;

/// A decoded instance.
#[derive(Debug)]
pub struct Inst {
    pub id: u64,
    /// The entity of each record (one for a simple instance).
    records: Vec<(Option<EntityId>, Vec<Value>)>,
}

impl Inst {
    /// The entity of a simple instance (the first record of a complex one).
    pub fn entity(&self) -> Option<EntityId> {
        self.records.first().and_then(|r| r.0)
    }
}

static NULL: Value = Value::Null;

/// Where an attribute is in an instance's values: (position, count of
/// values), or nothing when the entity has no such attribute.
type Slot = Option<(usize, usize)>;

/// Cached access to the instances of a model.
pub struct Reader<'m> {
    pub model: &'m Model,
    ir: &'m SchemaIr,
    names: RefCell<HashMap<String, Option<EntityId>>>,
    kinds: RefCell<HashMap<(EntityId, EntityId), bool>>,
    slots: RefCell<HashMap<(EntityId, String), Slot>>,
    cache: RefCell<HashMap<u64, Rc<Inst>>>,
    cache_limit: usize,
    /// The values the cached instances hold, and the most they may: a
    /// large point list is not cached, and the cache stays within about an
    /// eighth of the memory budget.
    cache_weight: std::cell::Cell<usize>,
    weight_cap: usize,
}

/// Values the decoded instances keep at most without a budget (a value takes
/// about 48 bytes).
const WEIGHT_CAP: usize = 1 << 20;

impl std::fmt::Debug for Reader<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reader")
            .field("schema", &self.ir.name)
            .finish()
    }
}

impl<'m> Reader<'m> {
    pub fn new(model: &'m Model) -> Self {
        Reader {
            model,
            ir: model.schema(),
            names: RefCell::default(),
            kinds: RefCell::default(),
            slots: RefCell::default(),
            cache: RefCell::default(),
            cache_limit: 1 << 14,
            cache_weight: std::cell::Cell::new(0),
            weight_cap: model
                .memory_budget()
                .map_or(WEIGHT_CAP, |b| (b / 8 / 48).clamp(1 << 15, WEIGHT_CAP)),
        }
    }

    pub fn schema(&self) -> &SchemaIr {
        self.ir
    }

    /// The id of entity `name` in this schema (`None` if it lacks it).
    pub fn entity_id(&self, name: &str) -> Option<EntityId> {
        if let Some(e) = self.names.borrow().get(name) {
            return *e;
        }
        let e = self.ir.entity_by_name(name).map(|e| e.id);
        self.names.borrow_mut().insert(name.to_string(), e);
        e
    }

    pub fn entity_name(&self, e: EntityId) -> &str {
        &self.ir.entity(e).name
    }

    /// The decoded instance `#id`, cached.
    pub fn inst(&self, id: u64) -> Result<Rc<Inst>, GeomError> {
        if let Some(i) = self.cache.borrow().get(&id) {
            return Ok(i.clone());
        }
        let raw = self
            .model
            .instance(id)
            .map_err(|e| GeomError::at(id, e.to_string()))?;
        let w = raw.body.value_count();
        let records = raw
            .body
            .records()
            .iter()
            .map(|r| (self.entity_id(&r.name), r.params.clone()))
            .collect();
        let inst = Rc::new(Inst { id, records });
        if w > self.weight_cap / 4 {
            return Ok(inst);
        }
        let mut cache = self.cache.borrow_mut();
        if cache.len() >= self.cache_limit || self.cache_weight.get() + w > self.weight_cap {
            cache.clear();
            self.cache_weight.set(0);
        }
        cache.insert(id, inst.clone());
        self.cache_weight.set(self.cache_weight.get() + w);
        Ok(inst)
    }

    /// Forgets the decoded instances (to bound memory between products).
    pub fn trim(&self) {
        let mut cache = self.cache.borrow_mut();
        if cache.len() > self.cache_limit / 2 || self.cache_weight.get() > self.weight_cap / 2 {
            cache.clear();
            self.cache_weight.set(0);
        }
    }

    fn subtype(&self, e: EntityId, ancestor: EntityId) -> bool {
        if let Some(&k) = self.kinds.borrow().get(&(e, ancestor)) {
            return k;
        }
        let k = self.ir.is_subtype_of(e, ancestor);
        self.kinds.borrow_mut().insert((e, ancestor), k);
        k
    }

    /// Whether the instance is an `entity` (or a subtype of it).
    pub fn is(&self, inst: &Inst, entity: &str) -> bool {
        let Some(target) = self.entity_id(entity) else {
            return false;
        };
        inst.records
            .iter()
            .any(|(e, _)| e.is_some_and(|e| self.subtype(e, target)))
    }

    /// The entity name of the instance as spelled in the schema.
    pub fn name_of(&self, inst: &Inst) -> String {
        inst.records
            .iter()
            .map(|(e, _)| e.map_or("?", |e| self.entity_name(e)))
            .collect::<Vec<_>>()
            .join("+")
    }

    /// Position (record, parameter) of attribute `name` in instances of `e`.
    fn slot(&self, e: EntityId, complex: bool, name: &str) -> Option<(usize, usize)> {
        let key = (e, name.to_string());
        if let Some(s) = self.slots.borrow().get(&key) {
            return *s;
        }
        let ent = self.ir.entity(e);
        let s = if complex {
            ent.explicit
                .iter()
                .filter(|a| a.redeclares.is_none())
                .position(|a| a.name.eq_ignore_ascii_case(name))
                .map(|p| (0, p))
        } else {
            ent.layout
                .iter()
                .position(|s| s.name.eq_ignore_ascii_case(name))
                .map(|p| (0, p))
        };
        self.slots.borrow_mut().insert(key, s);
        s
    }

    /// Explicit attribute `name` (`$` when the entity lacks it or it is unset).
    pub fn attr<'a>(&self, inst: &'a Inst, name: &str) -> &'a Value {
        let complex = inst.records.len() > 1;
        for (e, params) in &inst.records {
            let Some(e) = e else { continue };
            if let Some((_, p)) = self.slot(*e, complex, name) {
                return params.get(p).unwrap_or(&NULL);
            }
        }
        &NULL
    }

    /// Whether the entity of the instance has attribute `name` at all.
    pub fn has_attr(&self, inst: &Inst, name: &str) -> bool {
        let complex = inst.records.len() > 1;
        inst.records
            .iter()
            .any(|(e, _)| e.is_some_and(|e| self.slot(e, complex, name).is_some()))
    }

    /// The referenced instance of attribute `name`, if set.
    pub fn attr_inst(&self, inst: &Inst, name: &str) -> Result<Option<Rc<Inst>>, GeomError> {
        match reference(self.attr(inst, name)) {
            Some(id) => self.inst(id).map(Some),
            None => Ok(None),
        }
    }

    /// The referenced instance of a mandatory attribute.
    pub fn need_inst(&self, inst: &Inst, name: &str) -> Result<Rc<Inst>, GeomError> {
        self.attr_inst(inst, name)?.ok_or_else(|| {
            GeomError::at(inst.id, format!("{}.{name} is not set", self.name_of(inst)))
        })
    }

    /// A mandatory number.
    pub fn need_f64(&self, inst: &Inst, name: &str) -> Result<f64, GeomError> {
        number(self.attr(inst, name))
            .filter(|v| v.is_finite())
            .ok_or_else(|| {
                GeomError::at(
                    inst.id,
                    format!("{}.{name} is not a number", self.name_of(inst)),
                )
            })
    }

    /// An optional number.
    pub fn opt_f64(&self, inst: &Inst, name: &str) -> Option<f64> {
        number(self.attr(inst, name)).filter(|v| v.is_finite())
    }

    /// The instances referenced by a list attribute.
    pub fn insts(&self, inst: &Inst, name: &str) -> Result<Vec<Rc<Inst>>, GeomError> {
        list(self.attr(inst, name))
            .iter()
            .filter_map(reference)
            .map(|id| self.inst(id))
            .collect()
    }
}

/// A number, also inside a typed value.
pub fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Integer(i) => Some(*i as f64),
        Value::Real(r) => Some(*r),
        Value::Typed(_, v) => number(v),
        _ => None,
    }
}

pub fn reference(v: &Value) -> Option<u64> {
    match v {
        Value::Ref(id) => Some(*id),
        Value::Typed(_, v) => reference(v),
        _ => None,
    }
}

/// The elements of a list (none for anything else).
pub fn list(v: &Value) -> &[Value] {
    match v {
        Value::List(l) => l,
        Value::Typed(_, v) => list(v),
        _ => &[],
    }
}

pub fn text(v: &Value) -> Option<&str> {
    match v {
        Value::String(s) => Some(s),
        Value::Typed(_, v) => text(v),
        _ => None,
    }
}

/// An enumeration item (also BOOLEAN and LOGICAL: `T`, `F`, `U`).
pub fn item(v: &Value) -> Option<&str> {
    match v {
        Value::Enumeration(s) => Some(s),
        Value::Typed(_, v) => item(v),
        _ => None,
    }
}

/// The type name of a typed (SELECT) value, upper case.
pub fn type_name(v: &Value) -> Option<&str> {
    match v {
        Value::Typed(t, _) => Some(t),
        _ => None,
    }
}

pub fn boolean(v: &Value) -> Option<bool> {
    match item(v)? {
        "T" => Some(true),
        "F" => Some(false),
        _ => None,
    }
}
