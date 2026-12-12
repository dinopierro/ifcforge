// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The population seen by the evaluator: instances of a Part 21 file,
//! decoded on demand (with a bounded cache), typed by the Schema IR, and a
//! reverse reference index for inverse attributes, USEDIN and ROLESOF,
//! built on first use.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use ifcforge_schema::{Bound, EntityId, SchemaIr, TypeRef, Underlying};
use ifcforge_step::spill::{PAGE, SpillVec};
use ifcforge_step::{COMPLEX, InstanceBody, Population, Value};

use crate::fast::FxMap;
use crate::val::{Agg, AggKind, Val};

/// Decoded instances kept at most.
const CACHE_LIMIT: usize = 1 << 14;

/// Values the cache of typed instances holds at most, about (a value
/// takes some tens of bytes, twice once evaluated); an instance holding
/// more than a sixteenth of it (a large point list) is not cached.
const CACHE_WEIGHT: usize = 1 << 20;

/// The values a decoded instance holds, about.
fn weight(body: &InstanceBody) -> usize {
    fn values(v: &Value, depth: u32) -> usize {
        match v {
            Value::List(items) if depth < 8 => {
                1 + items.iter().map(|x| values(x, depth + 1)).sum::<usize>()
            }
            Value::List(items) => 1 + items.len(),
            Value::Typed(_, inner) => 1 + values(inner, depth + 1),
            _ => 1,
        }
    }
    body.records()
        .iter()
        .map(|r| 1 + r.params.iter().map(|p| values(p, 0)).sum::<usize>())
        .sum()
}

/// Where an explicit attribute value comes from.
#[derive(Debug, Clone, Copy)]
pub(crate) enum SlotRef {
    /// `entity.layout[index]` (simple instance).
    Layout(EntityId, usize),
    /// `entity.explicit[index]` (partial entity of a complex instance).
    Explicit(EntityId, usize),
}

/// One explicit attribute value of an instance.
#[derive(Debug, Clone)]
pub(crate) struct AttrVal {
    pub slot: SlotRef,
    pub raw: Value,
    /// `raw` converted to its declared type, on first use.
    pub val: OnceCell<Val>,
}

/// An instance of the file, typed.
#[derive(Debug)]
pub(crate) struct Resolved {
    /// Entity types written in the file (one, or the partial entities).
    pub entities: Vec<EntityId>,
    /// Those and all their supertypes, sorted.
    pub all: Rc<[EntityId]>,
    pub attrs: Vec<AttrVal>,
}

impl Resolved {
    pub fn is_a(&self, e: EntityId) -> bool {
        self.all.binary_search(&e).is_ok()
    }
}

/// Reverse references: for each instance position, the positions of the
/// instances that reference it (ascending), and for each the top-level
/// parameter holding the reference ([`NO_SLOT`] if unknown: complex
/// instance or a position past 254).
#[derive(Debug)]
struct Reverse {
    offsets: SpillVec<u32>,
    users: SpillVec<u32>,
    slots: SpillVec<u8>,
}

/// The reverse reference index of a population, kept between models over
/// the same unchanged population ([`Model::take_reverse`],
/// [`Model::set_reverse`]).
#[derive(Debug)]
pub struct ReverseIndex(Reverse);

/// Receives an instance position and the positions it references, with
/// the parameter holding each reference.
type Targets<'f> = dyn FnMut(usize, &[(usize, u8)]) + 'f;

/// Parameter of a reference that the reverse index does not record.
pub(crate) const NO_SLOT: u8 = u8::MAX;

/// A cached instance and its position.
type CacheSlot = Option<(usize, Rc<Resolved>, usize)>;

/// A file and its schema, as the evaluator sees them.
#[derive(Debug)]
pub struct Model<'a, S: ?Sized> {
    pub file: &'a S,
    pub ir: &'a SchemaIr,
    entity_of_type: Vec<Option<EntityId>>,
    closures: Vec<Rc<[EntityId]>>,
    /// Direct-mapped cache of typed instances, by position.
    cache: RefCell<Vec<CacheSlot>>,
    /// The weight of the cached instances.
    cached: std::cell::Cell<usize>,
    reverse: OnceCell<Result<Reverse, String>>,
    /// Enumeration items and other short strings, shared.
    strings: RefCell<HashMap<Box<str>, Rc<str>>>,
    /// Ids declared in the REFERENCE section: instances of other files.
    external: std::collections::HashSet<u64>,
    /// Values of the schema constants, by upper-case name.
    constants: RefCell<FxMap<String, Val>>,
    /// Bytes of the reverse index kept in memory.
    budget: Option<usize>,
    spill: Option<ifcforge_step::spill::SpillFactory>,
    /// Told how the reverse index is being built.
    progress: Option<crate::RuleProgress>,
    /// The names of the schema the evaluators look up.
    tables: OnceCell<Rc<crate::interp::Tables<'a>>>,
}

impl<'a, S: Population + ?Sized> Model<'a, S> {
    pub fn new(file: &'a S, ir: &'a SchemaIr) -> Self {
        Self::with_budget(file, ir, None)
    }

    /// The reverse reference index, if it was built, for a later model
    /// over the same population.
    pub fn take_reverse(&mut self) -> Option<ReverseIndex> {
        match self.reverse.take() {
            Some(Ok(r)) => Some(ReverseIndex(r)),
            _ => None,
        }
    }

    /// Uses an index built by a model over the same, unchanged population.
    pub fn set_reverse(&mut self, index: ReverseIndex) {
        self.reverse = OnceCell::new();
        let _ = self.reverse.set(Ok(index.0));
    }

    /// A model whose reverse reference index keeps at most `budget` bytes
    /// in memory (`None`: no limit), spilling the rest to a store made as
    /// the file's options say.
    pub fn with_budget(file: &'a S, ir: &'a SchemaIr, budget: Option<usize>) -> Self {
        let entity_of_type = file
            .type_names()
            .iter()
            .map(|n| ir.entity_by_name(n).map(|e| e.id))
            .collect();
        let closures = (0..ir.entities.len() as EntityId)
            .map(|e| Rc::from(ir.supertype_closure(e)))
            .collect();
        Self {
            file,
            ir,
            entity_of_type,
            closures,
            cache: RefCell::new(vec![None; file.len().clamp(1, CACHE_LIMIT)]),
            cached: std::cell::Cell::new(0),
            reverse: OnceCell::new(),
            strings: RefCell::new(HashMap::new()),
            external: file
                .references()
                .iter()
                .filter_map(|r| match r.name {
                    Value::Ref(id) if file.position(id).is_none() => Some(id),
                    _ => None,
                })
                .collect(),
            constants: RefCell::new(FxMap::default()),
            budget,
            spill: file.options().spill.clone(),
            progress: None,
            tables: OnceCell::new(),
        }
    }

    /// Reports the building of the reverse reference index (a long scan of
    /// the file, done on first use) to `progress`.
    pub fn set_progress(&mut self, progress: Option<crate::RuleProgress>) {
        self.progress = progress;
    }

    /// The names of the schema for the evaluators, made by `make` on
    /// first use (then `true`).
    pub(crate) fn tables(
        &self,
        make: impl FnOnce() -> crate::interp::Tables<'a>,
    ) -> (Rc<crate::interp::Tables<'a>>, bool) {
        let mut first = false;
        let t = self.tables.get_or_init(|| {
            first = true;
            Rc::new(make())
        });
        (t.clone(), first)
    }

    /// Sets the value of a schema constant, for `#NAME` and `@NAME`.
    pub(crate) fn set_constant(&self, name: &str, v: Val) {
        self.constants
            .borrow_mut()
            .insert(name.to_ascii_uppercase(), v);
    }

    /// A value read without a type to convert it to: references to
    /// instances of other files and external values are indeterminate.
    fn raw_val(&self, v: &Value, depth: u32) -> Val {
        if depth > 64 {
            return Val::Indet;
        }
        match v {
            Value::Ref(id) if self.external.contains(id) => Val::Indet,
            Value::ConstantRef(n) | Value::ConstantValueRef(n) => self
                .constants
                .borrow()
                .get(&n.to_ascii_uppercase())
                .cloned()
                .unwrap_or(Val::Indet),
            Value::List(items) => Val::Agg(Rc::new(Agg::new(
                AggKind::List,
                items.iter().map(|i| self.raw_val(i, depth + 1)).collect(),
            ))),
            Value::Typed(_, inner) => self.raw_val(inner, depth + 1),
            v => raw(v),
        }
    }

    /// A shared copy of `s`.
    pub(crate) fn intern(&self, s: &str) -> Rc<str> {
        if let Some(r) = self.strings.borrow().get(s) {
            return r.clone();
        }
        let r: Rc<str> = Rc::from(s);
        let mut m = self.strings.borrow_mut();
        // Items come from the schema and the file: keep the table bounded.
        if m.len() < 1 << 16 {
            m.insert(Box::from(s), r.clone());
        }
        r
    }

    /// `e` and its supertypes, sorted.
    pub fn closure(&self, e: EntityId) -> &[EntityId] {
        &self.closures[e as usize]
    }

    /// Entity type of the instance at `pos`, without decoding it (`None`
    /// for complex instances and unknown types).
    pub fn entity_at(&self, pos: usize) -> Option<EntityId> {
        let t = self.file.type_index(pos);
        if t == COMPLEX {
            return None;
        }
        self.entity_of_type.get(t as usize).copied().flatten()
    }

    pub(crate) fn resolve(&self, id: u64) -> Result<Rc<Resolved>, String> {
        let Some(pos) = self.file.position(id) else {
            return Err(format!("#{id} does not exist"));
        };
        {
            let cache = self.cache.borrow();
            if let Some(Some((p, r, _))) = cache.get(pos % cache.len()) {
                if *p == pos {
                    return Ok(r.clone());
                }
            }
        }
        let inst = self
            .file
            .decode_at(pos)
            .map_err(|e| format!("#{id} cannot be decoded: {}", e.message))?;
        self.insert(pos, inst)
    }

    /// Types the instance at `pos`, already decoded, and caches it.
    pub(crate) fn insert(
        &self,
        pos: usize,
        inst: ifcforge_step::Instance,
    ) -> Result<Rc<Resolved>, String> {
        let ir = self.ir;
        let id = inst.id;
        let w = weight(&inst.body);
        let mut entities = Vec::new();
        let mut attrs = Vec::new();
        match inst.body {
            InstanceBody::Simple(r) => {
                let e = match self.entity_at(pos) {
                    Some(e) => ir.entity(e),
                    None => ir
                        .entity_by_name(&r.name)
                        .ok_or_else(|| format!("#{id}: unknown entity '{}'", r.name))?,
                };
                entities.push(e.id);
                for (i, raw) in r.params.into_iter().enumerate().take(e.layout.len()) {
                    attrs.push(AttrVal {
                        slot: SlotRef::Layout(e.id, i),
                        raw,
                        val: OnceCell::new(),
                    });
                }
            }
            InstanceBody::Complex(records) => {
                for r in records {
                    let e = ir
                        .entity_by_name(&r.name)
                        .ok_or_else(|| format!("#{id}: unknown entity '{}'", r.name))?;
                    entities.push(e.id);
                    let own = e
                        .explicit
                        .iter()
                        .enumerate()
                        .filter(|(_, a)| a.redeclares.is_none())
                        .map(|(i, _)| i);
                    for (i, raw) in own.zip(r.params) {
                        attrs.push(AttrVal {
                            slot: SlotRef::Explicit(e.id, i),
                            raw,
                            val: OnceCell::new(),
                        });
                    }
                }
            }
        }
        let all = match entities[..] {
            [e] => self.closures[e as usize].clone(),
            _ => {
                let mut all: Vec<EntityId> = entities
                    .iter()
                    .flat_map(|&e| self.closure(e).iter().copied())
                    .collect();
                all.sort_unstable();
                all.dedup();
                Rc::from(all)
            }
        };
        let r = Rc::new(Resolved {
            entities,
            all,
            attrs,
        });
        if w <= CACHE_WEIGHT / 16 {
            let mut cache = self.cache.borrow_mut();
            let n = cache.len();
            let slot = &mut cache[pos % n];
            let freed = slot.as_ref().map_or(0, |s| s.2);
            let total = self.cached.get() - freed;
            if total + w <= CACHE_WEIGHT {
                *slot = Some((pos, r.clone(), w));
                self.cached.set(total + w);
            }
        }
        Ok(r)
    }

    /// Declaring entity, original name, type and flags of a slot.
    pub(crate) fn slot_info(&self, s: SlotRef) -> (EntityId, &'a str, &'a TypeRef, bool) {
        match s {
            SlotRef::Layout(e, i) => {
                let slot = &self.ir.entity(e).layout[i];
                (
                    slot.origin.entity,
                    slot.origin.attribute.as_str(),
                    &slot.ty,
                    slot.derived,
                )
            }
            SlotRef::Explicit(e, i) => {
                let a = &self.ir.entity(e).explicit[i];
                (e, a.name.as_str(), &a.ty, false)
            }
        }
    }

    /// Converts a file value to a run-time value of type `ty`.
    /// Value of an attribute, converted once.
    pub(crate) fn value_of(&self, a: &AttrVal) -> Val {
        a.val
            .get_or_init(|| self.convert(&a.raw, self.slot_info(a.slot).2))
            .clone()
    }

    pub(crate) fn convert(&self, v: &Value, ty: &TypeRef) -> Val {
        self.conv(v, ty, 0)
    }

    fn conv(&self, v: &Value, ty: &TypeRef, depth: u32) -> Val {
        if depth > 64 {
            return Val::Indet;
        }
        match (v, ty) {
            (Value::Null | Value::Derived, _) => Val::Indet,
            (Value::Ref(_) | Value::ConstantRef(_) | Value::ConstantValueRef(_), _)
            | (Value::ValueRef(_), _) => self.raw_val(v, depth),
            (_, TypeRef::Defined { id, .. }) => {
                let t = self.ir.defined_type(*id);
                match &t.underlying {
                    Underlying::Alias { ty, .. } => {
                        Val::Defined(*id, Rc::new(self.conv(v, ty, depth + 1)))
                    }
                    Underlying::Enumeration { .. } => match v {
                        Value::Enumeration(e) => Val::Enum {
                            ty: Some(*id),
                            item: self.intern(e),
                        },
                        _ => self.raw_val(v, depth),
                    },
                    Underlying::Select { leaves, .. } => match v {
                        Value::Typed(name, inner) => {
                            let leaf = leaves.iter().find(|l| {
                                matches!(l, TypeRef::Defined { name: n, .. } if n.eq_ignore_ascii_case(name))
                            });
                            match leaf {
                                Some(l) => self.conv(inner, l, depth + 1),
                                None => self.raw_val(inner, depth),
                            }
                        }
                        _ => self.raw_val(v, depth),
                    },
                }
            }
            (Value::Integer(i), TypeRef::Real { .. }) => Val::Real(*i as f64),
            (Value::Enumeration(e), TypeRef::Boolean | TypeRef::Logical) => logical(e),
            (Value::List(items), TypeRef::Aggregation(a)) => {
                let kind = match a.aggregation {
                    ifcforge_express::ast::AggregationKind::Array => {
                        let lo = fixed(&a.lower).unwrap_or(1);
                        AggKind::Array {
                            lo,
                            hi: fixed(&a.upper).unwrap_or(lo + items.len() as i64 - 1),
                        }
                    }
                    ifcforge_express::ast::AggregationKind::List => AggKind::List,
                    ifcforge_express::ast::AggregationKind::Bag => AggKind::Bag,
                    ifcforge_express::ast::AggregationKind::Set => AggKind::Set,
                };
                let items = items
                    .iter()
                    .map(|i| self.conv(i, &a.element, depth + 1))
                    .collect();
                let mut agg = Agg::new(kind, items);
                agg.bounds = (fixed(&a.lower), fixed(&a.upper));
                Val::Agg(Rc::new(agg))
            }
            _ => self.raw_val(v, depth),
        }
    }

    /// Positions of the instances that reference the instance at `pos`,
    /// with the parameter holding each reference.
    pub(crate) fn users(&self, pos: usize, out: &mut Vec<(u32, u8)>) -> Result<(), String> {
        out.clear();
        let r = self.reverse.get_or_init(|| self.build_reverse());
        match r {
            Ok(r) => {
                let a = r.offsets.get(pos) as usize;
                let b = r.offsets.get(pos + 1) as usize;
                out.extend((a..b).map(|k| (r.users.get(k), r.slots.get(k))));
                if r.users.failed() || r.slots.failed() || r.offsets.failed() {
                    return Err("reading the spilled reverse index failed".into());
                }
                Ok(())
            }
            Err(e) => Err(e.clone()),
        }
    }

    /// Bytes of the reverse index in memory and spilled (0 before it is
    /// built).
    pub fn reverse_bytes(&self) -> (usize, u64) {
        match self.reverse.get() {
            Some(Ok(r)) => (
                r.offsets.resident_bytes() + r.users.resident_bytes() + r.slots.resident_bytes(),
                r.offsets.spilled_bytes() + r.users.spilled_bytes() + r.slots.spilled_bytes(),
            ),
            _ => (0, 0),
        }
    }

    /// Bytes per instance and per reference: 4 + 5, allocated exactly.
    /// Built with two passes over the raw bytes (no decoding): one counts
    /// the references to each instance, the other places them.
    fn build_reverse(&self) -> Result<Reverse, String> {
        let n = self.file.len();
        let io = |e: std::io::Error| e.to_string();
        let mut refs: Vec<(u64, u8)> = Vec::new();
        let report = |done: u64, detail: &str| {
            if let Some(p) = &self.progress {
                p.call(crate::RulePhase::ReverseIndex, done, n as u64, detail);
            }
        };
        // Passes over the file so far (two without a budget; more, one per
        // window, within one).
        let mut pass = 0u32;
        // Targets (positions) of the references of each instance.
        let mut scan = |what: &str, f: &mut Targets<'_>| {
            let mut targets: Vec<(usize, u8)> = Vec::new();
            pass += 1;
            let detail = format!("pass {pass}: {what}");
            report(0, &detail);
            let result = self
                .file
                .for_each_raw_instance(&mut |u, bytes| {
                    if u & 0xfff == 0 {
                        report(u as u64, &detail);
                    }
                    refs.clear();
                    scan_refs(bytes, &mut refs);
                    refs.sort_unstable();
                    refs.dedup();
                    targets.clear();
                    targets.extend(
                        refs.iter()
                            .filter_map(|&(id, slot)| Some((self.file.position(id)?, slot))),
                    );
                    f(u, &targets);
                    true
                })
                .map_err(io);
            report(n as u64, &detail);
            result
        };
        // Without a budget the arrays are built in place, exactly sized.
        // Within one, a window of targets is handled at a time (one pass
        // over the file each), its part of the arrays staying in memory:
        // a third of the budget for the offsets, the rest for the users.
        let (off_budget, user_budget) = match self.budget {
            Some(b) => (Some(b / 3), Some(b - b / 3)),
            None => (None, None),
        };
        let window_targets = off_budget.map_or(n.max(1), |b| (b / 8).max(PAGE));
        let window_refs = user_budget.map_or(usize::MAX, |b| (b / 10).max(PAGE));
        let mut offsets: SpillVec<u32> = SpillVec::new(off_budget, self.spill.clone());
        // Pass 1: offsets[t] = references to instances 0..=t.
        let mut total: u64 = 0;
        let mut start = 0;
        while start < n {
            let end = (start + window_targets).min(n);
            for _ in start..end {
                offsets.push(0).map_err(io)?;
            }
            let mut failed = None;
            scan(
                "counting the references to each instance",
                &mut |_, targets| {
                    for &(t, _) in targets {
                        if (start..end).contains(&t) {
                            let c = offsets.get(t).saturating_add(1);
                            if let Err(e) = offsets.set(t, c) {
                                failed = Some(e);
                            }
                        }
                    }
                },
            )?;
            if let Some(e) = failed {
                return Err(e.to_string());
            }
            for t in start..end {
                total += u64::from(offsets.get(t));
                let end_of_t = u32::try_from(total)
                    .map_err(|_| "too many references for the reverse index".to_string())?;
                offsets.set(t, end_of_t).map_err(io)?;
            }
            start = end;
        }
        offsets.push(total as u32).map_err(io)?;
        // Pass 2: each reference is placed just before the end of its
        // target's range (so users come in descending order, reversed
        // afterwards); the ends move down to the starts.
        let user_part = user_budget.map(|b| b - b / 5);
        let mut users: SpillVec<u32> = SpillVec::new(user_part, self.spill.clone());
        let mut slots: SpillVec<u8> = SpillVec::new(
            user_budget.zip(user_part).map(|(b, u)| b - u),
            self.spill.clone(),
        );
        let direct = self.budget.is_none();
        let mut start = 0;
        while start < n {
            let base = if start == 0 {
                0
            } else {
                offsets.get(start - 1)
            };
            let mut end = start + 1;
            while end < n
                && end - start < window_targets
                && (offsets.get(end) - base) as usize <= window_refs
            {
                end += 1;
            }
            let top = offsets.get(end - 1);
            for _ in base..top {
                users.push(0).map_err(io)?;
                slots.push(0).map_err(io)?;
            }
            // Within a budget, the moving ends of the window are kept here.
            let mut fill: Vec<u32> = if direct {
                Vec::new()
            } else {
                (start..end).map(|t| offsets.get(t)).collect()
            };
            let mut placed = true;
            let mut failed = None;
            scan("placing the references", &mut |u, targets| {
                for &(t, slot) in targets {
                    if !(start..end).contains(&t) {
                        continue;
                    }
                    let current = if direct {
                        offsets.get(t)
                    } else {
                        fill[t - start]
                    };
                    // Only a source changed between the passes can miss.
                    let Some(k) = current.checked_sub(1).filter(|&k| k >= base && k < top) else {
                        placed = false;
                        continue;
                    };
                    let stored = if direct {
                        offsets.set(t, k)
                    } else {
                        fill[t - start] = k;
                        Ok(())
                    };
                    let stored = stored
                        .and_then(|()| users.set(k as usize, u as u32))
                        .and_then(|()| slots.set(k as usize, slot));
                    if let Err(e) = stored {
                        failed = Some(e);
                    }
                }
            })?;
            if let Some(e) = failed {
                return Err(e.to_string());
            }
            if !placed {
                return Err("the file changed while it was indexed".into());
            }
            // Ascending users in each range; then the starts replace the ends.
            for t in start..end {
                let a = if direct {
                    offsets.get(t)
                } else {
                    fill[t - start]
                } as usize;
                let b = if t + 1 < end {
                    if direct {
                        offsets.get(t + 1)
                    } else {
                        fill[t + 1 - start]
                    }
                } else {
                    top
                } as usize;
                let b = b.min(top as usize);
                // `b` is the start of the next range, the end of this one.
                let (mut x, mut y) = (a, b);
                while x + 1 < y {
                    y -= 1;
                    let (ux, uy) = (users.get(x), users.get(y));
                    let (sx, sy) = (slots.get(x), slots.get(y));
                    let swapped = users
                        .set(x, uy)
                        .and_then(|()| users.set(y, ux))
                        .and_then(|()| slots.set(x, sy))
                        .and_then(|()| slots.set(y, sx));
                    swapped.map_err(io)?;
                    x += 1;
                }
            }
            if !direct {
                offsets.set_range(start, &fill).map_err(io)?;
            }
            start = end;
        }
        Ok(Reverse {
            offsets,
            users,
            slots,
        })
    }
}

/// References `#n` in the bytes of an instance, with the top-level
/// parameter that holds each one. Strings, binaries and comments are
/// skipped; the bytes need not be valid.
fn scan_refs(b: &[u8], out: &mut Vec<(u64, u8)>) {
    let mut i = 0;
    // Skip the instance name: start after the first `=`.
    while i < b.len() && b[i] != b'=' {
        i += 1;
    }
    i += 1;
    let mut depth = 0u32;
    let mut param = 0usize;
    let mut complex = false;
    let mut seen_open = false;
    while i < b.len() {
        match b[i] {
            b'\'' => {
                i += 1;
                while i < b.len() {
                    if b[i] == b'\'' {
                        if b.get(i + 1) == Some(&b'\'') {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i += 1;
            }
            b'(' => {
                if !seen_open && depth == 0 {
                    seen_open = true;
                    // `=(` starts a complex instance; `=NAME(` a simple one.
                    complex = b[..i].iter().rev().find(|c| !c.is_ascii_whitespace()) == Some(&b'=');
                }
                depth += 1;
            }
            b')' => depth = depth.saturating_sub(1),
            b',' if depth == 1 => param += 1,
            b'#' if depth >= 1 => {
                let mut j = i + 1;
                let mut id: u64 = 0;
                let mut ok = false;
                while j < b.len() && b[j].is_ascii_digit() {
                    id = id.saturating_mul(10).saturating_add(u64::from(b[j] - b'0'));
                    ok = true;
                    j += 1;
                }
                if ok {
                    let slot = if complex || param >= NO_SLOT as usize {
                        NO_SLOT
                    } else {
                        param as u8
                    };
                    out.push((id, slot));
                }
                i = j;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
}

fn fixed(b: &Bound) -> Option<i64> {
    match b {
        Bound::Fixed(n) => Some(*n),
        _ => None,
    }
}

fn logical(e: &str) -> Val {
    match e {
        "T" => Val::Logical(crate::val::Logical::True),
        "F" => Val::Logical(crate::val::Logical::False),
        "U" => Val::Logical(crate::val::Logical::Unknown),
        _ => Val::Enum {
            ty: None,
            item: Rc::from(e),
        },
    }
}

/// A file value converted without type information.
pub(crate) fn raw(v: &Value) -> Val {
    match v {
        Value::Null | Value::Derived => Val::Indet,
        Value::Integer(i) => Val::Integer(*i),
        Value::Real(r) => Val::Real(*r),
        Value::String(s) => Val::String(Rc::from(s.as_str())),
        Value::Binary(b) => {
            let pad = b.bytes.len() * 8 - b.bits;
            let bits: Vec<bool> = (pad..b.bytes.len() * 8)
                .map(|i| b.bytes[i / 8] >> (7 - i % 8) & 1 == 1)
                .collect();
            Val::Binary(Rc::from(bits))
        }
        Value::Enumeration(e) => logical(e),
        Value::Ref(id) => Val::Inst(crate::val::Inst::File(*id)),
        Value::List(items) => Val::Agg(Rc::new(Agg::new(
            AggKind::List,
            items.iter().map(raw).collect(),
        ))),
        Value::Typed(_, inner) => raw(inner),
        Value::ConstantRef(_) | Value::ValueRef(_) | Value::ConstantValueRef(_) => Val::Indet,
    }
}

#[cfg(test)]
mod tests {
    use super::{NO_SLOT, scan_refs};

    fn refs(s: &str) -> Vec<(u64, u8)> {
        let mut out = Vec::new();
        scan_refs(s.as_bytes(), &mut out);
        out
    }

    #[test]
    fn references_and_their_parameters() {
        assert_eq!(
            refs("#1=A(#2,(#3,#4),$,B(#5));"),
            vec![(2, 0), (3, 1), (4, 1), (5, 3)]
        );
        // Strings, binaries and comments hide `#`; quotes are doubled.
        assert_eq!(
            refs("#1 = A('#9 it''s (,)', \"#8\", /* #7, */ #6);"),
            vec![(6, 2)]
        );
        // Complex instances: parameters are not recorded.
        assert_eq!(
            refs("#1=(A(#2)B(#3,#4));"),
            vec![(2, NO_SLOT), (3, NO_SLOT), (4, NO_SLOT)]
        );
        // Constant names and broken input.
        assert_eq!(refs("#1=A(#NAME,#,'unterminated #5"), vec![]);
        assert_eq!(refs(""), vec![]);
    }
}
