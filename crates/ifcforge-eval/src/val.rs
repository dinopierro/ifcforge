// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Run-time values of EXPRESS (ISO 10303-11, clause 8 and 12).

use std::cmp::Ordering;
use std::rc::Rc;

use ifcforge_schema::{EntityId, TypeId};

/// Three-valued logic (ISO 10303-11, 8.1.4 and 12.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Logical {
    False,
    Unknown,
    True,
}

impl Logical {
    pub fn from_bool(b: bool) -> Self {
        if b { Logical::True } else { Logical::False }
    }

    pub fn and(self, o: Self) -> Self {
        self.min(o)
    }

    pub fn or(self, o: Self) -> Self {
        self.max(o)
    }

    pub fn xor(self, o: Self) -> Self {
        match (self, o) {
            (Logical::Unknown, _) | (_, Logical::Unknown) => Logical::Unknown,
            (a, b) => Logical::from_bool(a != b),
        }
    }
}

impl std::ops::Not for Logical {
    type Output = Logical;

    fn not(self) -> Self {
        match self {
            Logical::True => Logical::False,
            Logical::False => Logical::True,
            Logical::Unknown => Logical::Unknown,
        }
    }
}

/// Kind and declared bounds of an aggregate value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggKind {
    /// Indexed from `lo`.
    Array {
        lo: i64,
        hi: i64,
    },
    List,
    Bag,
    Set,
}

#[derive(Debug, Clone)]
pub struct Agg {
    pub kind: AggKind,
    /// Declared bounds for LOBOUND/HIBOUND (`None`: unknown or `?`).
    pub bounds: (Option<i64>, Option<i64>),
    pub items: Vec<Val>,
}

impl Agg {
    pub fn new(kind: AggKind, items: Vec<Val>) -> Self {
        let bounds = match kind {
            AggKind::Array { lo, hi } => (Some(lo), Some(hi)),
            _ => (None, None),
        };
        Self {
            kind,
            bounds,
            items,
        }
    }

    /// Index of the first element.
    pub fn lo_index(&self) -> i64 {
        match self.kind {
            AggKind::Array { lo, .. } => lo,
            _ => 1,
        }
    }
}

/// An entity instance.
#[derive(Debug, Clone)]
pub enum Inst {
    /// An instance of the population, by name (`#id`).
    File(u64),
    /// An instance built by an entity constructor.
    Local(Rc<LocalInst>),
}

/// An instance created by entity constructors (and `||`). Instances are
/// shared by reference: changing an attribute through one variable changes
/// it for every variable and aggregate holding the instance.
#[derive(Clone)]
pub struct LocalInst {
    /// Partial entities: entity and its own explicit attribute values.
    pub partials: std::cell::RefCell<Vec<(EntityId, Vec<Val>)>>,
}

impl LocalInst {
    pub fn new(partials: Vec<(EntityId, Vec<Val>)>) -> Self {
        Self {
            partials: std::cell::RefCell::new(partials),
        }
    }

    /// The partial entities (an instance may hold itself: never printed).
    pub fn entities(&self) -> Vec<EntityId> {
        self.partials.borrow().iter().map(|(e, _)| *e).collect()
    }
}

impl std::fmt::Debug for LocalInst {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.partials.try_borrow() {
            Ok(p) => write!(
                f,
                "LocalInst{:?}",
                p.iter().map(|(e, _)| e).collect::<Vec<_>>()
            ),
            Err(_) => f.write_str("LocalInst(changing)"),
        }
    }
}

impl Inst {
    pub fn same(&self, other: &Inst) -> bool {
        match (self, other) {
            (Inst::File(a), Inst::File(b)) => a == b,
            (Inst::Local(a), Inst::Local(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// A value.
#[derive(Debug, Clone)]
pub enum Val {
    /// `?`
    Indet,
    Integer(i64),
    Real(f64),
    String(Rc<str>),
    /// Bits, most significant first.
    Binary(Rc<[bool]>),
    Logical(Logical),
    /// An enumeration item; `ty` is unknown for an unqualified item whose
    /// type is not known from context.
    Enum {
        ty: Option<TypeId>,
        item: Rc<str>,
    },
    Inst(Inst),
    Agg(Rc<Agg>),
    /// A value of a defined type (kept for TYPEOF and type WHERE rules).
    Defined(TypeId, Rc<Val>),
    /// `instance \ entity`: an instance seen as one of its entity types.
    Group(Inst, EntityId),
}

impl Val {
    /// The value without defined-type wrappers and group qualifiers.
    pub fn base(&self) -> &Val {
        let mut v = self;
        while let Val::Defined(_, inner) = v {
            v = inner;
        }
        v
    }

    pub fn is_indet(&self) -> bool {
        matches!(self.base(), Val::Indet)
    }

    pub fn string(s: &str) -> Val {
        Val::String(Rc::from(s))
    }

    pub fn logical(b: bool) -> Val {
        Val::Logical(Logical::from_bool(b))
    }

    pub fn as_inst(&self) -> Option<&Inst> {
        match self.base() {
            Val::Inst(i) | Val::Group(i, _) => Some(i),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        match self.base() {
            Val::Integer(i) => Some(*i as f64),
            Val::Real(r) => Some(*r),
            _ => None,
        }
    }

    pub fn kind_name(&self) -> &'static str {
        match self.base() {
            Val::Indet => "?",
            Val::Integer(_) => "INTEGER",
            Val::Real(_) => "REAL",
            Val::String(_) => "STRING",
            Val::Binary(_) => "BINARY",
            Val::Logical(_) => "LOGICAL",
            Val::Enum { .. } => "an enumeration",
            Val::Inst(_) | Val::Group(..) => "an entity instance",
            Val::Agg(_) => "an aggregate",
            Val::Defined(..) => "a defined value",
        }
    }
}

/// Order of two values when it is defined (numbers, strings, binaries,
/// logicals, items of one enumeration).
pub fn order(
    a: &Val,
    b: &Val,
    enum_index: &dyn Fn(Option<TypeId>, &str) -> Option<usize>,
) -> Option<Ordering> {
    match (a.base(), b.base()) {
        (Val::Integer(x), Val::Integer(y)) => Some(x.cmp(y)),
        (Val::Integer(_) | Val::Real(_), Val::Integer(_) | Val::Real(_)) => {
            a.as_number()?.partial_cmp(&b.as_number()?)
        }
        (Val::String(x), Val::String(y)) => Some(x.cmp(y)),
        (Val::Binary(x), Val::Binary(y)) => Some(x.len().cmp(&y.len()).then_with(|| x.cmp(y))),
        (Val::Logical(x), Val::Logical(y)) => Some(x.cmp(y)),
        (Val::Enum { ty: tx, item: x }, Val::Enum { ty: ty_, item: y }) => {
            if x.eq_ignore_ascii_case(y) {
                return Some(Ordering::Equal);
            }
            let t = tx.or(*ty_);
            Some(enum_index(t, x)?.cmp(&enum_index(t, y)?))
        }
        _ => None,
    }
}

/// A hash of `v` consistent with instance equality (`:=:`): values that
/// may compare equal hash equally. `keys` makes the hash unpredictable to
/// whoever wrote the file.
pub(crate) fn hash_val(v: &Val, keys: &std::collections::hash_map::RandomState) -> u64 {
    use std::hash::{BuildHasher, Hash, Hasher};
    let mut h = keys.build_hasher();
    feed(v, keys, &mut h, 0);
    return h.finish();

    fn feed(
        v: &Val,
        keys: &std::collections::hash_map::RandomState,
        h: &mut std::collections::hash_map::DefaultHasher,
        depth: u32,
    ) {
        if depth > 32 {
            return;
        }
        match v.base() {
            Val::Indet => 0u8.hash(h),
            Val::Integer(_) | Val::Real(_) => {
                1u8.hash(h);
                let x = v.as_number().unwrap_or(0.0);
                // 0.0 and -0.0 compare equal; NaN never does.
                let x = if x == 0.0 { 0.0 } else { x };
                x.to_bits().hash(h);
            }
            Val::String(s) => {
                2u8.hash(h);
                s.hash(h);
            }
            Val::Binary(b) => {
                3u8.hash(h);
                b.hash(h);
            }
            Val::Logical(l) => {
                4u8.hash(h);
                l.hash(h);
            }
            Val::Enum { item, .. } => {
                5u8.hash(h);
                for b in item.bytes() {
                    b.to_ascii_uppercase().hash(h);
                }
            }
            Val::Inst(i) | Val::Group(i, _) => {
                6u8.hash(h);
                match i {
                    Inst::File(id) => id.hash(h),
                    Inst::Local(l) => (Rc::as_ptr(l) as usize).hash(h),
                }
            }
            Val::Agg(a) => {
                7u8.hash(h);
                a.items.len().hash(h);
                match a.kind {
                    AggKind::List | AggKind::Array { .. } => {
                        for i in &a.items {
                            feed(i, keys, h, depth + 1);
                        }
                    }
                    // Unordered: combine element hashes commutatively.
                    AggKind::Set | AggKind::Bag => {
                        let mut sum = 0u64;
                        for i in &a.items {
                            let mut e = keys.build_hasher();
                            feed(i, keys, &mut e, depth + 1);
                            sum = sum.wrapping_add(e.finish());
                        }
                        sum.hash(h);
                    }
                }
            }
            Val::Defined(..) => {}
        }
    }
}
