// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Access to a model as the rules see it: attributes by name (explicit,
//! explicit redeclared as derived, and inverse), entity types with their
//! supertypes, instances by type and the instances referencing one.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use ifcforge_model::{AttributeKind, Instance, InstanceBody, Model, Query};
use ifcforge_schema::EntityId;
use ifcforge_step::{COMPLEX, DELETED, Population};

use crate::val::Val;

/// How an attribute is found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    /// An explicit attribute: its parameter in a simple instance.
    Explicit(usize),
    Computed,
}

/// Entries a cache holds before it is emptied: the caches keep the rules
/// fast on repeated lookups without growing with the model.
const CACHE_LIMIT: usize = 1 << 16;

/// Values the cache of decoded instances holds at most (a value takes a
/// few tens of bytes: some tens of MB).
const INSTS_WEIGHT: usize = 1 << 20;

/// The values an instance holds, about.
fn weight(body: &InstanceBody) -> usize {
    fn values(v: &ifcforge_step::Value, depth: u32) -> usize {
        match v {
            ifcforge_step::Value::List(items) if depth < 8 => {
                1 + items.iter().map(|x| values(x, depth + 1)).sum::<usize>()
            }
            ifcforge_step::Value::List(items) => 1 + items.len(),
            ifcforge_step::Value::Typed(_, inner) => 1 + values(inner, depth + 1),
            _ => 1,
        }
    }
    body.records()
        .iter()
        .map(|r| 1 + r.params.iter().map(|p| values(p, 0)).sum::<usize>())
        .sum()
}

/// Inserts into a bounded cache.
fn remember<K: std::hash::Hash + Eq, V>(cache: &RefCell<HashMap<K, V>>, k: K, v: V) {
    let mut c = cache.borrow_mut();
    if c.len() >= CACHE_LIMIT {
        c.clear();
    }
    c.insert(k, v);
}

/// Attribute name (upper case) -> its name in the schema and access.
type AttrTable = HashMap<String, (String, Access)>;
/// An entity of the schema (if it is one) and its name.
type FileType = (Option<EntityId>, Rc<str>);

pub struct Ifc<'m> {
    pub model: &'m Model,
    query: Query<'m>,
    /// entity name (upper case) -> attribute name (upper case) -> access.
    attrs: RefCell<HashMap<String, Rc<AttrTable>>>,
    /// By type index of the file: the entity and its name.
    types: RefCell<Vec<Option<FileType>>>,
    /// Entities by name (upper case).
    entity_ids: RefCell<HashMap<String, Option<EntityId>>>,
    subtypes: RefCell<HashMap<(EntityId, EntityId), bool>>,
    /// Decoded instances, recently used, and their total weight (values
    /// held): bounded by weight, since one point list may hold a million
    /// values.
    insts: RefCell<HashMap<u64, Rc<Instance>>>,
    insts_weight: std::cell::Cell<usize>,
    inverse: RefCell<HashMap<u64, Rc<Vec<u64>>>>,
    contexts: RefCell<HashMap<u64, Rc<Vec<u64>>>>,
    length_unit: OnceCell<f64>,
    engine: OnceCell<ifcforge_geometry::Engine<'m>>,
}

impl<'m> Ifc<'m> {
    pub fn new(model: &'m Model) -> Self {
        Ifc {
            model,
            query: model.query(),
            attrs: RefCell::default(),
            types: RefCell::default(),
            entity_ids: RefCell::default(),
            subtypes: RefCell::default(),
            insts: RefCell::default(),
            insts_weight: std::cell::Cell::new(0),
            inverse: RefCell::default(),
            contexts: RefCell::default(),
            length_unit: OnceCell::new(),
            engine: OnceCell::new(),
        }
    }

    /// The length unit of the project in metres.
    pub fn length_unit(&self) -> f64 {
        *self.length_unit.get_or_init(|| {
            ifcforge_geometry::Units::of_project(&ifcforge_geometry::Reader::new(self.model)).length
        })
    }

    /// The geometry engine of the model (made on first use).
    pub fn engine(&self) -> &ifcforge_geometry::Engine<'m> {
        self.engine.get_or_init(|| {
            ifcforge_geometry::Engine::new(self.model, ifcforge_geometry::Options::default())
        })
    }

    /// The schema name as the file declares it, `IFC4X3_ADD2`.
    pub fn schema_identifier(&self) -> String {
        self.model
            .header
            .schemas()
            .first()
            .map(|s| s.to_string())
            .unwrap_or_else(|| self.model.schema().name.clone())
    }

    /// The schema family as IfcOpenShell names it: `IFC2X3`, `IFC4`,
    /// `IFC4X3`.
    pub fn schema(&self) -> String {
        let n = self.model.schema().name.to_ascii_uppercase();
        if n.starts_with("IFC4X3") {
            "IFC4X3".into()
        } else if n.starts_with("IFC2X3") {
            "IFC2X3".into()
        } else if n.starts_with("IFC4") {
            "IFC4".into()
        } else {
            n
        }
    }

    /// The decoded instance `#id`.
    fn instance(&self, id: u64) -> Option<Rc<Instance>> {
        if let Some(i) = self.insts.borrow().get(&id) {
            return Some(i.clone());
        }
        let i = Rc::new(self.model.instance(id).ok()?);
        let w = weight(&i.body);
        // Larger than the cache: not kept.
        if w > INSTS_WEIGHT / 4 {
            return Some(i);
        }
        let mut c = self.insts.borrow_mut();
        if c.len() >= CACHE_LIMIT || self.insts_weight.get() + w > INSTS_WEIGHT {
            c.clear();
            self.insts_weight.set(0);
        }
        c.insert(id, i.clone());
        self.insts_weight.set(self.insts_weight.get() + w);
        Some(i)
    }

    /// The entity and the name of a type of the file, by its index.
    fn file_type(&self, t: u32) -> (Option<EntityId>, Rc<str>) {
        let t = t as usize;
        if let Some(Some(x)) = self.types.borrow().get(t) {
            return x.clone();
        }
        let file_name = Population::type_names(self.model)
            .get(t)
            .cloned()
            .unwrap_or_default();
        let e = self.model.schema().entity_by_name(&file_name);
        let x = (
            e.map(|e| e.id),
            Rc::from(e.map_or(file_name.as_str(), |e| e.name.as_str())),
        );
        let mut types = self.types.borrow_mut();
        if types.len() <= t {
            types.resize(t + 1, None);
        }
        types[t] = Some(x.clone());
        x
    }

    /// The entities of an instance (several for a complex instance).
    fn entities_of(&self, id: u64) -> Vec<(Option<EntityId>, Rc<str>)> {
        let Some(pos) = Population::position(self.model, id) else {
            return Vec::new();
        };
        match Population::type_index(self.model, pos) {
            DELETED => Vec::new(),
            COMPLEX => match self.instance(id) {
                Some(inst) => inst
                    .body
                    .records()
                    .iter()
                    .map(|r| {
                        let e = self.model.schema().entity_by_name(&r.name);
                        (
                            e.map(|e| e.id),
                            Rc::from(e.map_or(r.name.as_str(), |e| e.name.as_str())),
                        )
                    })
                    .collect(),
                None => Vec::new(),
            },
            t => vec![self.file_type(t)],
        }
    }

    /// The entity of an instance as the schema writes it (`IfcWall`;
    /// `A+B` for a complex instance).
    pub fn entity_name(&self, id: u64) -> Rc<str> {
        let e = self.entities_of(id);
        match e.len() {
            1 => e[0].1.clone(),
            _ => Rc::from(
                e.iter()
                    .map(|x| &*x.1)
                    .collect::<Vec<_>>()
                    .join("+")
                    .as_str(),
            ),
        }
    }

    fn entity_id(&self, name: &str) -> Option<EntityId> {
        let key = name.to_ascii_uppercase();
        if let Some(e) = self.entity_ids.borrow().get(&key) {
            return *e;
        }
        let e = self.model.schema().entity_by_name(name).map(|e| e.id);
        self.entity_ids.borrow_mut().insert(key, e);
        e
    }

    fn is_subtype(&self, e: EntityId, of: EntityId) -> bool {
        if e == of {
            return true;
        }
        if let Some(b) = self.subtypes.borrow().get(&(e, of)) {
            return *b;
        }
        let b = self.model.schema().is_subtype_of(e, of);
        self.subtypes.borrow_mut().insert((e, of), b);
        b
    }

    /// The name of a defined type or entity as the schema writes it.
    pub fn type_name(&self, name: &str) -> String {
        let ir = self.model.schema();
        ir.type_by_name(name)
            .map(|t| t.name.clone())
            .or_else(|| ir.entity_by_name(name).map(|e| e.name.clone()))
            .unwrap_or_else(|| name.to_string())
    }

    pub fn has_declaration(&self, name: &str) -> bool {
        let ir = self.model.schema();
        ir.entity_by_name(name).is_some() || ir.type_by_name(name).is_some()
    }

    /// `is_a(entity)`: an instance of `entity` or of a subtype; for a
    /// typed value, of that type.
    pub fn is_a(&self, v: &Val, entity: &str) -> bool {
        match v {
            Val::Inst(id) => {
                let Some(target) = self.entity_id(entity) else {
                    return false;
                };
                self.entities_of(*id)
                    .iter()
                    .any(|(e, _)| e.is_some_and(|e| self.is_subtype(e, target)))
            }
            Val::Typed(t, _) => t.eq_ignore_ascii_case(entity),
            _ => false,
        }
    }

    /// `is_a()`: the type name of an instance or typed value.
    pub fn type_of(&self, v: &Val) -> Option<String> {
        match v {
            Val::Inst(id) => Some(self.entity_name(*id).to_string()),
            Val::Typed(t, _) => Some(self.type_name(t)),
            _ => None,
        }
    }

    /// Every instance, in file order.
    pub fn all(&self) -> Vec<u64> {
        let mut ids: Vec<u64> = self.model.ids().collect();
        ids.sort_unstable();
        ids
    }

    /// `by_type(entity, include_subtypes)`; an entity the schema lacks
    /// gives nothing.
    pub fn by_type(&self, entity: &str, subtypes: bool) -> Vec<u64> {
        let mut v = self
            .model
            .instances_of(entity, subtypes)
            .unwrap_or_default();
        v.sort_unstable();
        v
    }

    fn attr_table(&self, entity: &str) -> Rc<HashMap<String, (String, Access)>> {
        let key = entity.to_ascii_uppercase();
        if let Some(t) = self.attrs.borrow().get(&key) {
            return t.clone();
        }
        let mut t = HashMap::new();
        for part in entity.split('+') {
            if let Ok(list) = self.model.attributes(part) {
                for a in list {
                    let access = match a.kind {
                        AttributeKind::Explicit(i) => Access::Explicit(i),
                        AttributeKind::Derived => {
                            // Only an explicit attribute redeclared as
                            // derived (`*`) has a value in IfcOpenShell.
                            if self.is_redeclared_explicit(part, &a.name) {
                                Access::Computed
                            } else {
                                continue;
                            }
                        }
                        AttributeKind::Inverse => Access::Computed,
                    };
                    t.entry(a.name.to_ascii_uppercase())
                        .or_insert((a.name.clone(), access));
                }
            }
        }
        let t = Rc::new(t);
        self.attrs.borrow_mut().insert(key, t.clone());
        t
    }

    fn is_redeclared_explicit(&self, entity: &str, attr: &str) -> bool {
        let ir = self.model.schema();
        let Some(e) = ir.entity_by_name(entity) else {
            return false;
        };
        e.layout
            .iter()
            .any(|s| s.derived && s.name.eq_ignore_ascii_case(attr))
    }

    /// Whether an instance has an attribute of this name (`hasattr`).
    pub fn has_attr(&self, v: &Val, name: &str) -> bool {
        match v {
            Val::Inst(id) => {
                let ent = self.entity_name(*id);
                self.attr_table(&ent)
                    .contains_key(&name.to_ascii_uppercase())
            }
            Val::Typed(..) => name == "wrappedValue",
            _ => false,
        }
    }

    /// `getattr(v, name, None)`: the value, or `None` when the value has
    /// no such attribute.
    pub fn get(&self, v: &Val, name: &str) -> Option<Val> {
        match v {
            Val::Inst(id) => {
                let ent = self.entity_name(*id);
                let table = self.attr_table(&ent);
                let (real, access) = table.get(&name.to_ascii_uppercase())?;
                let value = match access {
                    Access::Explicit(i) => {
                        let inst = self.instance(*id)?;
                        match &inst.body {
                            InstanceBody::Simple(r) => r
                                .params
                                .get(*i)
                                .cloned()
                                .unwrap_or(ifcforge_model::Value::Null),
                            InstanceBody::Complex(_) => self.model.get(*id, real).ok()?,
                        }
                    }
                    Access::Computed => self.query.get(*id, real).ok()?,
                };
                let v = match value {
                    // An explicit slot redeclared as derived in a subtype.
                    ifcforge_model::Value::Derived => {
                        Val::from_value(&self.query.get(*id, real).ok()?)
                    }
                    other => Val::from_value(&other),
                };
                Some(self.resolved(v))
            }
            Val::Typed(_, inner) if name == "wrappedValue" => Some((**inner).clone()),
            _ => None,
        }
    }

    /// A value without the references to instances the file lacks: they
    /// are left out of aggregates, and `None` alone, as IfcOpenShell reads
    /// them.
    fn resolved(&self, v: Val) -> Val {
        match v {
            Val::Inst(i) if !self.model.contains(i) => Val::None,
            Val::List(items)
                if items
                    .iter()
                    .any(|x| matches!(x, Val::Inst(_) | Val::List(_))) =>
            {
                Val::list(
                    items
                        .iter()
                        .filter(|x| !matches!(x, Val::Inst(i) if !self.model.contains(*i)))
                        .map(|x| self.resolved(x.clone()))
                        .collect(),
                )
            }
            other => other,
        }
    }

    /// `getattr(v, name, None)` with `None` for a missing attribute.
    pub fn attr(&self, v: &Val, name: &str) -> Val {
        self.get(v, name).unwrap_or(Val::None)
    }

    /// The instances referencing `id` (`get_inverse`), each once.
    pub fn referencing(&self, id: u64) -> Rc<Vec<u64>> {
        if let Some(v) = self.inverse.borrow().get(&id) {
            return v.clone();
        }
        let mut v = self.query.used_in(id, "").unwrap_or_default();
        v.sort_unstable();
        v.dedup();
        let v = Rc::new(v);
        remember(&self.inverse, id, v.clone());
        v
    }

    /// The contexts (`ContextOfItems`) of the representations an instance
    /// is used in, directly or through other instances
    /// (`recurrently_get_entity_attr` of the rules), remembered.
    pub fn contexts_of(&self, id: u64) -> Rc<Vec<u64>> {
        self.contexts_depth(id, 0)
    }

    fn contexts_depth(&self, id: u64, depth: u32) -> Rc<Vec<u64>> {
        if let Some(v) = self.contexts.borrow().get(&id) {
            return v.clone();
        }
        if depth > 256 {
            return Rc::default();
        }
        // In progress: a cycle of references gives nothing more.
        self.contexts.borrow_mut().insert(id, Rc::default());
        let mut out: Vec<u64> = Vec::new();
        for &r in self.referencing(id).iter() {
            let rv = Val::Inst(r);
            if self.is_a(&rv, "IfcRepresentation") {
                if let Some(c) = self.attr(&rv, "ContextOfItems").as_inst() {
                    if !out.contains(&c) {
                        out.push(c);
                    }
                }
            } else {
                for &c in self.contexts_depth(r, depth + 1).iter() {
                    if !out.contains(&c) {
                        out.push(c);
                    }
                }
            }
        }
        let v = Rc::new(out);
        remember(&self.contexts, id, v.clone());
        v
    }

    /// A short description of a value, as in the reports of the
    /// validation service (`IfcWall(#12)`).
    pub fn display(&self, v: &Val) -> String {
        match v {
            Val::None => "None".into(),
            Val::Model => "the model".into(),
            Val::Inst(id) => format!("{}(#{id})", self.entity_name(*id)),
            Val::Bool(b) => if *b { "True" } else { "False" }.into(),
            Val::Int(i) => i.to_string(),
            Val::Real(x) => format!("{x:?}"),
            Val::Str(s) => s.to_string(),
            Val::Typed(t, inner) => format!("{}({})", self.type_name(t), self.display(inner)),
            Val::List(items) => {
                let parts: Vec<String> = items.iter().map(|i| self.display(i)).collect();
                format!("({})", parts.join(", "))
            }
        }
    }
}
