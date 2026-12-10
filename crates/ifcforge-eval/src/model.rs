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
use ifcforge_step::{ByteSource, COMPLEX, InstanceBody, StepFile, Value};

use crate::val::{Agg, AggKind, Val};

/// Decoded instances kept at most.
const CACHE_LIMIT: usize = 1 << 14;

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
    offsets: Vec<u32>,
    users: Vec<u32>,
    slots: Vec<u8>,
}

/// References of one instance: target name and parameter.
type RefList = [(u64, u8)];

/// Parameter of a reference that the reverse index does not record.
pub(crate) const NO_SLOT: u8 = u8::MAX;

/// A cached instance and its position.
type CacheSlot = Option<(usize, Rc<Resolved>)>;

/// A file and its schema, as the evaluator sees them.
#[derive(Debug)]
pub struct Model<'a, S> {
    pub file: &'a StepFile<S>,
    pub ir: &'a SchemaIr,
    entity_of_type: Vec<Option<EntityId>>,
    closures: Vec<Rc<[EntityId]>>,
    /// Direct-mapped cache of typed instances, by position.
    cache: RefCell<Vec<CacheSlot>>,
    reverse: OnceCell<Result<Reverse, String>>,
    /// Enumeration items and other short strings, shared.
    strings: RefCell<HashMap<Box<str>, Rc<str>>>,
}

impl<'a, S: ByteSource> Model<'a, S> {
    pub fn new(file: &'a StepFile<S>, ir: &'a SchemaIr) -> Self {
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
            reverse: OnceCell::new(),
            strings: RefCell::new(HashMap::new()),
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
            if let Some(Some((p, r))) = cache.get(pos % cache.len()) {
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
        let mut cache = self.cache.borrow_mut();
        let n = cache.len();
        cache[pos % n] = Some((pos, r.clone()));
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
                        _ => raw(v),
                    },
                    Underlying::Select { leaves, .. } => match v {
                        Value::Typed(name, inner) => {
                            let leaf = leaves.iter().find(|l| {
                                matches!(l, TypeRef::Defined { name: n, .. } if n.eq_ignore_ascii_case(name))
                            });
                            match leaf {
                                Some(l) => self.conv(inner, l, depth + 1),
                                None => raw(inner),
                            }
                        }
                        _ => raw(v),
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
            _ => raw(v),
        }
    }

    /// Positions of the instances that reference the instance at `pos`,
    /// with the parameter holding each reference.
    pub(crate) fn users(&self, pos: usize) -> Result<(&[u32], &[u8]), String> {
        let r = self.reverse.get_or_init(|| self.build_reverse());
        match r {
            Ok(r) => {
                let a = r.offsets[pos] as usize;
                let b = r.offsets[pos + 1] as usize;
                Ok((&r.users[a..b], &r.slots[a..b]))
            }
            Err(e) => Err(e.clone()),
        }
    }

    /// Bytes per instance and per reference: 4 + 5, allocated exactly.
    /// Built with two passes over the raw bytes (no decoding): one counts
    /// the references to each instance, the other places them.
    fn build_reverse(&self) -> Result<Reverse, String> {
        let n = self.file.len();
        let mut refs: Vec<(u64, u8)> = Vec::new();
        let mut scan = |f: &mut dyn FnMut(usize, &RefList)| {
            self.file
                .for_each_raw(|u, bytes| {
                    refs.clear();
                    scan_refs(bytes, &mut refs);
                    refs.sort_unstable();
                    refs.dedup();
                    f(u, &refs);
                    true
                })
                .map_err(|e| e.to_string())
        };
        // Pass 1: offsets[t] = references to instances 0..=t.
        let mut offsets = vec![0u32; n + 1];
        let mut total: u64 = 0;
        scan(&mut |_, refs| {
            for &(id, _) in refs {
                if let Some(t) = self.file.position(id) {
                    offsets[t] = offsets[t].saturating_add(1);
                    total += 1;
                }
            }
        })?;
        let total = u32::try_from(total)
            .map_err(|_| "too many references for the reverse index".to_string())?;
        for i in 1..n {
            offsets[i] += offsets[i - 1];
        }
        offsets[n] = total;
        // Pass 2: place each reference just before the end of its target's
        // range; the ranges then hold users in descending order.
        let mut users = vec![0u32; total as usize];
        let mut slots = vec![0u8; total as usize];
        let mut placed = true;
        scan(&mut |u, refs| {
            for &(id, slot) in refs {
                if let Some(t) = self.file.position(id) {
                    // Only a source changed between the passes can miss.
                    match offsets[t].checked_sub(1) {
                        Some(k) if (k as usize) < users.len() => {
                            offsets[t] = k;
                            users[k as usize] = u as u32;
                            slots[k as usize] = slot;
                        }
                        _ => placed = false,
                    }
                }
            }
        })?;
        if !placed {
            return Err("the file changed while it was indexed".into());
        }
        // Ascending users in each range.
        for t in 0..n {
            let (a, b) = (offsets[t] as usize, offsets[t + 1] as usize);
            if a < b && b <= users.len() {
                users[a..b].reverse();
                slots[a..b].reverse();
            }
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
