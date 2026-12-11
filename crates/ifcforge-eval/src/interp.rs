// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Tree-walking evaluator of EXPRESS expressions, statements and
//! algorithms (ISO 10303-11, clauses 12, 13 and 15).
//!
//! Evaluation is bounded: every expression and statement consumes fuel,
//! and calls are limited in depth, so a looping or deeply recursive
//! function ends with an error instead of hanging or overflowing the stack.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use ifcforge_express::ast::{
    self, BinaryOp, Expr, ExprKind, IntervalOp, LogicalLiteral, Stmt, TypeSpec, UnaryOp,
};
use ifcforge_schema::{EntityId, SchemaIr, TypeId, TypeRef, Underlying};
use ifcforge_step::Population;

use crate::fast::FxMap;
use crate::like::like;
use crate::model::Model;
use crate::val::{Agg, AggKind, Inst, LocalInst, Logical, Val, order};

/// Why an evaluation could not complete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalError(pub String);

pub type EResult<T> = Result<T, EvalError>;

pub(crate) fn err<T>(m: impl Into<String>) -> EResult<T> {
    Err(EvalError(m.into()))
}

/// Fuel given to one rule evaluation.
pub const DEFAULT_FUEL: u64 = 10_000_000;
/// Stack one rule evaluation may use: well below the smallest stacks the
/// evaluator runs on (1 MiB in WebAssembly, 2 MiB for spawned threads).
pub const DEFAULT_STACK: usize = 256 * 1024;
const MAX_CALL_DEPTH: u32 = 96;

/// Upper-cases `name` into a stack buffer and runs `f` on it.
fn with_upper<R>(name: &str, f: impl FnOnce(&str) -> R) -> R {
    let mut buf = [0u8; 128];
    if name.len() <= buf.len() && name.is_ascii() {
        for (d, s) in buf.iter_mut().zip(name.bytes()) {
            *d = s.to_ascii_uppercase();
        }
        f(std::str::from_utf8(&buf[..name.len()]).unwrap_or(""))
    } else {
        f(&name.to_uppercase())
    }
}

struct Var<'a> {
    name: &'a str,
    val: Val,
    ty: Option<&'a TypeSpec>,
}

/// Variables and the instance whose attributes are visible unqualified.
pub(crate) struct Env<'a> {
    /// Variables of every open scope, innermost last.
    vars: Vec<Var<'a>>,
    /// Start of each inner scope in `vars`.
    marks: Vec<usize>,
    pub self_val: Option<Val>,
    pub self_entity: Option<EntityId>,
}

impl<'a> Env<'a> {
    pub fn new(self_val: Option<Val>, self_entity: Option<EntityId>) -> Self {
        Self {
            vars: Vec::new(),
            marks: Vec::new(),
            self_val,
            self_entity,
        }
    }

    fn get(&self, name: &str) -> Option<&Val> {
        self.vars
            .iter()
            .rev()
            .find(|v| v.name.eq_ignore_ascii_case(name))
            .map(|v| &v.val)
    }

    fn var_mut(&mut self, name: &str) -> Option<&mut Var<'a>> {
        self.vars
            .iter_mut()
            .rev()
            .find(|v| v.name.eq_ignore_ascii_case(name))
    }

    fn bind(&mut self, name: &'a str, val: Val, ty: Option<&'a TypeSpec>) {
        self.vars.push(Var { name, val, ty });
    }

    fn push_scope(&mut self) {
        self.marks.push(self.vars.len());
    }

    fn pop_scope(&mut self) {
        let start = self.marks.pop().unwrap_or(0);
        self.vars.truncate(start);
    }

    /// Removes the variables of the innermost scope, keeping it open.
    fn clear_scope(&mut self) {
        let start = self.marks.last().copied().unwrap_or(0);
        self.vars.truncate(start);
    }
}

/// A step of an assignment target below its variable.
enum Step<'n> {
    Index(i64),
    Attr(&'n str),
}

/// Control flow out of a statement.
enum Flow {
    Next,
    Return(Val),
    Escape,
    Skip,
}

/// Where an attribute of a simple instance is, found once per entity,
/// scope and name.
#[derive(Debug, Clone, Copy)]
enum Found {
    /// Index in the instance's values.
    Slot(usize),
    Derived(EntityId, usize),
    Inverse(EntityId, usize),
    /// Anything else (redeclared as derived, missing): the general path.
    Slow,
}

/// Entity of the instance, scope (or `EntityId::MAX`) and name.
type FoundKey = (EntityId, EntityId, (usize, usize));
/// Entity and name.
type DeclaredKey = (EntityId, (usize, usize));

/// Key of a schema name by address: names in the IR live as long as the
/// evaluator and are looked up by identity.
fn name_key(name: &str) -> (usize, usize) {
    (name.as_ptr() as usize, name.len())
}

/// The names of a schema the evaluator looks up, built once per model.
pub(crate) struct Tables<'a> {
    functions: FxMap<String, &'a ast::FunctionDecl>,
    procedures: FxMap<String, &'a ast::ProcedureDecl>,
    constants: FxMap<String, &'a ast::Constant>,
    entities: FxMap<String, EntityId>,
    types: FxMap<String, TypeId>,
    /// Types declaring each enumeration item.
    items: FxMap<String, Vec<TypeId>>,
    /// `'SCHEMA.ENTITY'` and `'SCHEMA.TYPE'` names for TYPEOF.
    pub(crate) entity_names: Vec<Rc<str>>,
    pub(crate) type_names_q: Vec<Rc<str>>,
}

impl std::fmt::Debug for Tables<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tables")
            .field("entities", &self.entities.len())
            .finish()
    }
}

impl<'a> Tables<'a> {
    fn new(ir: &'a SchemaIr) -> Self {
        let up = |s: &str| s.to_ascii_uppercase();
        let mut items: FxMap<String, Vec<TypeId>> = FxMap::default();
        for t in &ir.types {
            if let Underlying::Enumeration { all_items, .. } = &t.underlying {
                for i in all_items {
                    items.entry(up(i)).or_default().push(t.id);
                }
            }
        }
        let mut entities: FxMap<String, EntityId> =
            ir.entities.iter().map(|e| (up(&e.name), e.id)).collect();
        let mut types: FxMap<String, TypeId> =
            ir.types.iter().map(|t| (up(&t.name), t.id)).collect();
        for a in &ir.aliases {
            if let Some(&e) = entities.get(&up(&a.target)) {
                entities.insert(up(&a.alias), e);
            }
            if let Some(&t) = types.get(&up(&a.target)) {
                types.insert(up(&a.alias), t);
            }
        }
        Tables {
            functions: ir.functions.iter().map(|f| (up(&f.name.name), f)).collect(),
            procedures: ir
                .procedures
                .iter()
                .map(|p| (up(&p.name.name), p))
                .collect(),
            constants: ir.constants.iter().map(|c| (up(&c.name.name), c)).collect(),
            entities,
            types,
            items,
            entity_names: ir
                .entities
                .iter()
                .map(|e| Rc::from(format!("{}.{}", up(&ir.name), up(&e.name)).as_str()))
                .collect(),
            type_names_q: ir
                .types
                .iter()
                .map(|t| Rc::from(format!("{}.{}", up(&ir.name), up(&t.name)).as_str()))
                .collect(),
        }
    }
}

/// The evaluator for one schema and population.
pub struct Interp<'m, 'a, S: ?Sized> {
    pub(crate) m: &'m Model<'a, S>,
    pub(crate) ir: &'a SchemaIr,
    /// Names of the schema, built once per model.
    pub(crate) t: Rc<Tables<'a>>,
    constant_values: RefCell<HashMap<String, Val>>,
    fuel: Cell<u64>,
    depth: Cell<u32>,
    /// Stack address when the current evaluation started, and the bytes
    /// it may use from there.
    stack_base: Cell<usize>,
    stack_budget: Cell<usize>,
    found: RefCell<FxMap<FoundKey, Found>>,
    declared: RefCell<FxMap<DeclaredKey, bool>>,
    /// Results of function calls (functions are pure), direct-mapped.
    memo: RefCell<Vec<Option<Memo<'a>>>>,
    memo_keys: std::collections::hash_map::RandomState,
}

/// A remembered function call.
struct Memo<'a> {
    function: &'a ast::FunctionDecl,
    args: Vec<Val>,
    result: Val,
}

/// Slots of the function call cache.
const MEMO_SLOTS: usize = 4096;
/// Calls whose arguments or result hold more values are not remembered.
const MEMO_MAX_VALUES: usize = 256;

impl<'m, 'a, S: ?Sized> std::fmt::Debug for Interp<'m, 'a, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Interp")
            .field("schema", &self.ir.name)
            .finish()
    }
}

impl<'m, 'a, S: Population + ?Sized> Interp<'m, 'a, S> {
    pub fn new(m: &'m Model<'a, S>) -> Self {
        let ir = m.ir;
        let (t, first) = m.tables(|| Tables::new(ir));
        let me = Self {
            m,
            ir,
            t,
            constant_values: RefCell::new(HashMap::new()),
            fuel: Cell::new(DEFAULT_FUEL),
            depth: Cell::new(0),
            stack_base: Cell::new(0),
            stack_budget: Cell::new(DEFAULT_STACK),
            found: RefCell::new(FxMap::default()),
            // Allocated on the first call remembered.
            memo: RefCell::new(Vec::new()),
            memo_keys: std::collections::hash_map::RandomState::new(),
            declared: RefCell::new(FxMap::default()),
        };
        // Schema constants, for `#NAME` and `@NAME` in files (edition 3),
        // once per model.
        if first {
            for c in &ir.constants {
                me.start(DEFAULT_FUEL, DEFAULT_STACK);
                let v = me
                    .constant(&c.name.name)
                    .ok()
                    .flatten()
                    .unwrap_or(Val::Indet);
                m.set_constant(&c.name.name, v);
            }
        }
        me
    }

    /// Starts an evaluation: `fuel` steps, and `stack` bytes of stack
    /// from the caller's frame.
    pub fn start(&self, fuel: u64, stack: usize) {
        self.fuel.set(fuel);
        self.stack_base.set(stack_address());
        self.stack_budget.set(stack);
    }

    fn burn(&self) -> EResult<()> {
        let f = self.fuel.get();
        if f == 0 {
            return err("evaluation limit exceeded");
        }
        self.fuel.set(f - 1);
        Ok(())
    }

    pub(crate) fn entity_named(&self, name: &str) -> Option<EntityId> {
        with_upper(name, |k| self.t.entities.get(k).copied())
    }

    pub(crate) fn type_named(&self, name: &str) -> Option<TypeId> {
        with_upper(name, |k| self.t.types.get(k).copied())
    }

    /// Position of an enumeration item in its type, for ordering.
    pub(crate) fn enum_index(&self, ty: Option<TypeId>, item: &str) -> Option<usize> {
        let ty = ty.or_else(|| {
            with_upper(item, |k| {
                self.t.items.get(k).and_then(|v| v.first().copied())
            })
        })?;
        match &self.ir.defined_type(ty).underlying {
            Underlying::Enumeration { all_items, .. } => {
                all_items.iter().position(|i| i.eq_ignore_ascii_case(item))
            }
            _ => None,
        }
    }

    // -----------------------------------------------------------------
    // Expressions
    // -----------------------------------------------------------------

    pub(crate) fn eval(&self, e: &'a Expr, env: &mut Env<'a>) -> EResult<Val> {
        self.burn()?;
        // Nesting (of calls, derived attributes, expressions) is bounded by
        // the stack actually used, whatever the size of the frames.
        if stack_address().abs_diff(self.stack_base.get()) > self.stack_budget.get() {
            return err("evaluation nested too deeply");
        }
        Ok(match &e.kind {
            ExprKind::Integer { value } => Val::Integer(*value),
            ExprKind::Real { value } => Val::Real(*value),
            ExprKind::String { value } => Val::string(value),
            ExprKind::BinaryLiteral { bits } => {
                Val::Binary(bits.chars().map(|c| c == '1').collect::<Vec<_>>().into())
            }
            ExprKind::Logical { value } => Val::Logical(match value {
                LogicalLiteral::True => Logical::True,
                LogicalLiteral::False => Logical::False,
                LogicalLiteral::Unknown => Logical::Unknown,
            }),
            ExprKind::Indeterminate => Val::Indet,
            ExprKind::ConstE => Val::Real(std::f64::consts::E),
            ExprKind::Pi => Val::Real(std::f64::consts::PI),
            ExprKind::SelfRef => match &env.self_val {
                Some(v) => v.clone(),
                None => return err("SELF is not defined here"),
            },
            ExprKind::Ref { name } => self.reference(&name.name, env)?,
            ExprKind::Call { function, args } => self.call(&function.name, args, env)?,
            ExprKind::Attribute { base, name } => {
                // `type.item`: a qualified enumeration item.
                if let ExprKind::Ref { name: t } = &base.kind {
                    if env.get(&t.name).is_none() && !self.is_self_attribute(&t.name, env) {
                        if let Some(ty) = self.type_named(&t.name) {
                            if let Underlying::Enumeration { .. } =
                                self.ir.defined_type(ty).underlying
                            {
                                return Ok(Val::Enum {
                                    ty: Some(ty),
                                    item: with_upper(&name.name, |k| self.m.intern(k)),
                                });
                            }
                        }
                    }
                }
                let b = self.eval(base, env)?;
                match b.base() {
                    Val::Indet => Val::Indet,
                    Val::Inst(i) => self.attribute_a(i, None, &name.name)?,
                    Val::Group(i, e) => self.attribute_a(i, Some(*e), &name.name)?,
                    o => return err(format!("'.{}' applied to {}", name.name, o.kind_name())),
                }
            }
            ExprKind::Group { base, entity } => {
                let b = self.eval(base, env)?;
                let Some(ent) = self.entity_named(&entity.name) else {
                    return err(format!("unknown entity '{}'", entity.name));
                };
                match b.base() {
                    Val::Indet => Val::Indet,
                    Val::Inst(i) | Val::Group(i, _) => Val::Group(i.clone(), ent),
                    other => return err(format!("'\\' applied to {}", other.kind_name())),
                }
            }
            ExprKind::Index { base, low, high } => {
                let b = self.eval(base, env)?;
                let lo = self.eval(low, env)?;
                let hi = match high {
                    Some(h) => Some(self.eval(h, env)?),
                    None => None,
                };
                index(&b, &lo, hi.as_ref())?
            }
            ExprKind::Unary { op, operand } => {
                let v = self.eval(operand, env)?;
                match op {
                    UnaryOp::Not => match v.base() {
                        Val::Indet => Val::Logical(Logical::Unknown),
                        Val::Logical(l) => Val::Logical(!*l),
                        o => return err(format!("NOT applied to {}", o.kind_name())),
                    },
                    UnaryOp::Plus => v,
                    UnaryOp::Minus => match v.base() {
                        Val::Indet => Val::Indet,
                        Val::Integer(i) => Val::Integer(
                            i.checked_neg()
                                .ok_or(EvalError("integer overflow".into()))?,
                        ),
                        Val::Real(r) => Val::Real(-r),
                        o => return err(format!("'-' applied to {}", o.kind_name())),
                    },
                }
            }
            ExprKind::Binary {
                op: BinaryOp::In,
                lhs,
                rhs,
            } if is_typeof(rhs) => {
                // `'SCHEMA.ENTITY' IN TYPEOF(x)`, the most common test in
                // rules, without building the set of names.
                let l = self.eval(lhs, env)?;
                let ExprKind::Call { args, .. } = &rhs.kind else {
                    unreachable!()
                };
                let x = self.eval(&args[0], env)?;
                if let (Val::String(name), Val::Inst(i) | Val::Group(i, _)) = (l.base(), x.base()) {
                    let Some(e) = name
                        .split_once('.')
                        .and_then(|(_, n)| self.entity_named(n))
                        .filter(|&e| *self.t.entity_names[e as usize] == **name)
                    else {
                        return Ok(Val::logical(false));
                    };
                    let found = match i {
                        Inst::File(_) => self.entity_types(i)?.binary_search(&e).is_ok(),
                        Inst::Local(l) => l
                            .entities()
                            .into_iter()
                            .any(|p| self.m.closure(p).contains(&e)),
                    };
                    return Ok(Val::logical(found));
                }
                let t = self.builtin("TYPEOF", vec![x])?;
                self.binary(BinaryOp::In, &l, &t)?
            }
            ExprKind::Binary { op, lhs, rhs } => {
                // AND and OR short-circuit only when the result is decided.
                let l = self.eval(lhs, env)?;
                if let (BinaryOp::And, Val::Logical(Logical::False))
                | (BinaryOp::Or, Val::Logical(Logical::True)) = (op, l.base())
                {
                    return Ok(l.base().clone());
                }
                let r = self.eval(rhs, env)?;
                self.binary(*op, &l, &r)?
            }
            ExprKind::Aggregate { elements } => {
                let mut items = Vec::new();
                for el in elements {
                    let v = self.eval(&el.value, env)?;
                    match &el.repeat {
                        None => items.push(v),
                        Some(r) => {
                            let n = match self.eval(r, env)?.base() {
                                Val::Integer(n) if *n >= 0 && *n <= 1_000_000 => *n,
                                // An indeterminate count: indeterminate aggregate.
                                Val::Indet => return Ok(Val::Indet),
                                _ => return err("invalid repetition in an aggregate initializer"),
                            };
                            for _ in 0..n {
                                self.burn()?;
                                items.push(v.clone());
                            }
                        }
                    }
                }
                Val::Agg(Rc::new(Agg::new(AggKind::Bag, items)))
            }
            ExprKind::Interval {
                low,
                low_op,
                item,
                high_op,
                high,
            } => {
                let lo = self.eval(low, env)?;
                let it = self.eval(item, env)?;
                let hi = self.eval(high, env)?;
                let cmp = |a: &Val, op: IntervalOp, b: &Val| -> EResult<Logical> {
                    let bo = if op == IntervalOp::Lt {
                        BinaryOp::Lt
                    } else {
                        BinaryOp::Le
                    };
                    match self.binary(bo, a, b)? {
                        Val::Logical(l) => Ok(l),
                        _ => Ok(Logical::Unknown),
                    }
                };
                Val::Logical(cmp(&lo, *low_op, &it)?.and(cmp(&it, *high_op, &hi)?))
            }
            ExprKind::Query {
                var,
                source,
                condition,
            } => {
                let src = self.eval(source, env)?;
                let agg = match src.base() {
                    Val::Indet => return Ok(Val::Indet),
                    Val::Agg(a) => a.clone(),
                    o => return err(format!("QUERY over {}", o.kind_name())),
                };
                let mut out = Vec::new();
                env.push_scope();
                for item in &agg.items {
                    env.clear_scope();
                    env.bind(&var.name, item.clone(), None);
                    let c = self.eval(condition, env);
                    let keep = match c {
                        Ok(c) => matches!(c.base(), Val::Logical(Logical::True)),
                        Err(e) => {
                            env.pop_scope();
                            return Err(e);
                        }
                    };
                    if keep {
                        out.push(item.clone());
                    }
                }
                env.pop_scope();
                let kind = match agg.kind {
                    AggKind::Array { .. } | AggKind::Bag => AggKind::Bag,
                    k => k,
                };
                Val::Agg(Rc::new(Agg::new(kind, out)))
            }
        })
    }

    fn is_self_attribute(&self, name: &'a str, env: &Env<'a>) -> bool {
        match (&env.self_val, env.self_entity) {
            (Some(v), Some(e)) => v.as_inst().is_some() && self.declares_attribute(e, name),
            _ => false,
        }
    }

    /// Whether `name` is an attribute visible in entity `e`.
    fn declares_attribute(&self, e: EntityId, name: &'a str) -> bool {
        let key = (e, name_key(name));
        if let Some(&b) = self.declared.borrow().get(&key) {
            return b;
        }
        let ent = self.ir.entity(e);
        let b = ent.layout.iter().any(|s| s.name.eq_ignore_ascii_case(name))
            || self.m.closure(e).iter().any(|&s| {
                let x = self.ir.entity(s);
                x.derived.iter().any(|d| d.name.eq_ignore_ascii_case(name))
                    || x.inverse.iter().any(|i| i.name.eq_ignore_ascii_case(name))
            });
        self.declared.borrow_mut().insert(key, b);
        b
    }

    fn reference(&self, name: &'a str, env: &mut Env<'a>) -> EResult<Val> {
        if let Some(v) = env.get(name) {
            return Ok(v.clone());
        }
        if let (Some(sv), Some(se)) = (&env.self_val, env.self_entity) {
            if let Some(inst) = sv.as_inst() {
                if self.declares_attribute(se, name) {
                    let inst = inst.clone();
                    return self.attribute_a(&inst, Some(se), name);
                }
            }
        }
        if let Some(v) = self.constant(name)? {
            return Ok(v);
        }
        if let Some(types) = with_upper(name, |k| self.t.items.get(k).cloned()) {
            return Ok(Val::Enum {
                ty: if types.len() == 1 {
                    Some(types[0])
                } else {
                    None
                },
                item: with_upper(name, |k| self.m.intern(k)),
            });
        }
        if let Some(f) = with_upper(name, |k| self.t.functions.get(k).copied()) {
            return self.call_function(f, Vec::new());
        }
        err(format!("unknown name '{name}'"))
    }

    fn constant(&self, name: &str) -> EResult<Option<Val>> {
        let Some(c) = with_upper(name, |k| self.t.constants.get(k).copied()) else {
            return Ok(None);
        };
        let key = name.to_ascii_uppercase();
        if let Some(v) = self.constant_values.borrow().get(&key) {
            return Ok(Some(v.clone()));
        }
        let mut env = Env::new(None, None);
        let v = self.eval(&c.value, &mut env)?;
        let v = self.coerce(v, Some(&c.ty));
        self.constant_values.borrow_mut().insert(key, v.clone());
        Ok(Some(v))
    }

    /// Attribute `name` of an instance, seen as entity `scope` if given.
    pub(crate) fn attribute(
        &self,
        inst: &Inst,
        scope: Option<EntityId>,
        name: &str,
    ) -> EResult<Val> {
        match inst {
            Inst::File(id) => self.file_attribute(*id, inst, scope, name),
            Inst::Local(l) => self.local_attribute(l, inst, scope, name),
        }
    }

    /// `attribute` for a name of the schema: where it is in a simple
    /// instance is found once per entity and remembered.
    pub(crate) fn attribute_a(
        &self,
        inst: &Inst,
        scope: Option<EntityId>,
        name: &'a str,
    ) -> EResult<Val> {
        let Inst::File(id) = inst else {
            return self.attribute(inst, scope, name);
        };
        let r = self.m.resolve(*id).map_err(EvalError)?;
        let [e] = r.entities[..] else {
            return self.file_attribute(*id, inst, scope, name);
        };
        match self.found(e, scope, name) {
            Found::Slot(i) => match r.attrs.get(i) {
                Some(a) if !matches!(a.raw, ifcforge_step::Value::Derived) => {
                    Ok(self.m.value_of(a))
                }
                _ => self.file_attribute(*id, inst, scope, name),
            },
            Found::Derived(s, k) => self.derived_value(inst, s, &self.ir.entity(s).derived[k]),
            Found::Inverse(s, k) => self.inverse(inst, &self.ir.entity(s).inverse[k], Some(*id)),
            Found::Slow => self.file_attribute(*id, inst, scope, name),
        }
    }

    /// [`Interp::find`], remembered.
    fn found(&self, e: EntityId, scope: Option<EntityId>, name: &'a str) -> Found {
        let key = (e, scope.unwrap_or(EntityId::MAX), name_key(name));
        if let Some(f) = self.found.borrow().get(&key) {
            return *f;
        }
        let f = self.find(e, scope.unwrap_or(e), name);
        self.found.borrow_mut().insert(key, f);
        f
    }

    /// Where attribute `name`, seen from entity `scope`, is in instances
    /// of entity `e`.
    fn find(&self, e: EntityId, scope: EntityId, name: &str) -> Found {
        let ir = self.ir;
        if scope != e && !self.m.closure(e).contains(&scope) {
            return Found::Slow;
        }
        if let Some(slot) = ir
            .entity(scope)
            .layout
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
        {
            let layout = &ir.entity(e).layout;
            return match layout.iter().position(|s| s.origin == slot.origin) {
                Some(p) if !layout[p].derived => Found::Slot(p),
                _ => Found::Slow,
            };
        }
        let mut chain: Vec<EntityId> = self.m.closure(scope).to_vec();
        chain.sort_by_key(|&s| std::cmp::Reverse(usize::from(s == scope)));
        for s in chain {
            let ent = ir.entity(s);
            if let Some(k) = ent
                .derived
                .iter()
                .position(|d| d.name.eq_ignore_ascii_case(name))
            {
                return Found::Derived(s, k);
            }
            if let Some(k) = ent
                .inverse
                .iter()
                .position(|i| i.name.eq_ignore_ascii_case(name))
            {
                return Found::Inverse(s, k);
            }
        }
        Found::Slow
    }

    fn file_attribute(
        &self,
        id: u64,
        inst: &Inst,
        scope: Option<EntityId>,
        name: &str,
    ) -> EResult<Val> {
        let r = self.m.resolve(id).map_err(EvalError)?;
        let candidates: Vec<EntityId> = match scope {
            Some(e) => vec![e],
            None => r.entities.clone(),
        };
        // Explicit attributes.
        for &c in &candidates {
            let Some(slot) = self
                .ir
                .entity(c)
                .layout
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(name))
            else {
                continue;
            };
            let origin = (&slot.origin.entity, slot.origin.attribute.as_str());
            for a in &r.attrs {
                let (oe, oname, _, derived) = self.m.slot_info(a.slot);
                if oe != *origin.0 || !oname.eq_ignore_ascii_case(origin.1) {
                    continue;
                }
                if derived || matches!(a.raw, ifcforge_step::Value::Derived) {
                    return self.redeclared_derived(inst, &r.all, oe, oname);
                }
                return Ok(self.m.value_of(a));
            }
            if r.is_a(*origin.0) {
                return err(format!("#{id} has no value for '{name}'"));
            }
        }
        self.derived_or_inverse(inst, &candidates, name, Some(id))
    }

    fn redeclared_derived(
        &self,
        inst: &Inst,
        all: &[EntityId],
        oe: EntityId,
        oname: &str,
    ) -> EResult<Val> {
        for &e in all.iter().rev() {
            for d in &self.ir.entity(e).derived {
                if d.redeclares
                    .as_ref()
                    .is_some_and(|o| o.entity == oe && o.attribute.eq_ignore_ascii_case(oname))
                {
                    return self.derived_value(inst, e, d);
                }
            }
        }
        Ok(Val::Indet)
    }

    pub(crate) fn derived_value(
        &self,
        inst: &Inst,
        e: EntityId,
        d: &'a ifcforge_schema::DerivedAttribute,
    ) -> EResult<Val> {
        // Derived attributes may refer to each other: bound like calls.
        let depth = self.depth.get();
        if depth >= MAX_CALL_DEPTH {
            return err(format!("derived attribute '{}' nested too deeply", d.name));
        }
        self.depth.set(depth + 1);
        let mut env = Env::new(Some(Val::Inst(inst.clone())), Some(e));
        let v = self.eval(&d.expr, &mut env);
        self.depth.set(depth);
        Ok(self.coerce_ref(v?, &d.ty))
    }

    fn derived_or_inverse(
        &self,
        inst: &Inst,
        candidates: &[EntityId],
        name: &str,
        id: Option<u64>,
    ) -> EResult<Val> {
        let ir = self.ir;
        for &c in candidates {
            // Nearest declarations first.
            let mut chain: Vec<EntityId> = self.m.closure(c).to_vec();
            chain.sort_by_key(|&s| std::cmp::Reverse(usize::from(s == c)));
            for s in chain {
                let ent = ir.entity(s);
                if let Some(d) = ent
                    .derived
                    .iter()
                    .find(|d| d.name.eq_ignore_ascii_case(name))
                {
                    return self.derived_value(inst, s, d);
                }
                if let Some(i) = ent
                    .inverse
                    .iter()
                    .find(|i| i.name.eq_ignore_ascii_case(name))
                {
                    return self.inverse(inst, i, id);
                }
            }
        }
        // An instance without the attribute (a group or a select value of
        // another type than the expression expects): indeterminate.
        Ok(Val::Indet)
    }

    fn local_attribute(
        &self,
        l: &Rc<LocalInst>,
        inst: &Inst,
        scope: Option<EntityId>,
        name: &str,
    ) -> EResult<Val> {
        {
            let partials = l.partials.borrow();
            for (e, values) in partials.iter() {
                if scope.is_some_and(|s| !self.m.closure(*e).contains(&s) && *e != s) {
                    continue;
                }
                let own = self
                    .ir
                    .entity(*e)
                    .explicit
                    .iter()
                    .filter(|a| a.redeclares.is_none());
                for (a, v) in own.zip(values) {
                    if a.name.eq_ignore_ascii_case(name) {
                        return Ok(v.clone());
                    }
                }
            }
        }
        let candidates: Vec<EntityId> = match scope {
            Some(e) => vec![e],
            None => l.entities(),
        };
        self.derived_or_inverse(inst, &candidates, name, None)
    }

    /// Value of an inverse attribute of an instance.
    fn inverse(
        &self,
        _inst: &Inst,
        inv: &'a ifcforge_schema::InverseAttribute,
        id: Option<u64>,
    ) -> EResult<Val> {
        let mut found = Vec::new();
        if let Some(id) = id {
            let pos = self
                .m
                .file
                .position(id)
                .ok_or_else(|| EvalError(format!("#{id} does not exist")))?;
            let mut users = Vec::new();
            self.m.users(pos, &mut users).map_err(EvalError)?;
            let mut last = None;
            for &(u, slot) in &users {
                self.burn()?;
                if last == Some(u) {
                    continue;
                }
                let uid = self.m.file.id(u as usize);
                let user = Inst::File(uid);
                let refers = match self.m.entity_at(u as usize) {
                    Some(e) => {
                        if !self.m.closure(e).contains(&inv.entity.id) {
                            continue;
                        }
                        // The reverse index knows the parameter: no decoding.
                        match self.found(e, Some(inv.entity.id), &inv.for_attribute) {
                            Found::Slot(p) if slot != crate::model::NO_SLOT => p == slot as usize,
                            _ => refers_to(
                                &self.attribute_a(
                                    &user,
                                    Some(inv.entity.id),
                                    &inv.for_attribute,
                                )?,
                                id,
                            ),
                        }
                    }
                    None => {
                        let r = self.m.resolve(uid).map_err(EvalError)?;
                        if !r.is_a(inv.entity.id) {
                            continue;
                        }
                        refers_to(
                            &self.attribute_a(&user, Some(inv.entity.id), &inv.for_attribute)?,
                            id,
                        )
                    }
                };
                if refers {
                    found.push(Val::Inst(user));
                    last = Some(u);
                }
            }
        }
        Ok(match &inv.aggregate {
            Some(a) => {
                let kind = match a.aggregation {
                    ast::AggregationKind::Bag => AggKind::Bag,
                    _ => AggKind::Set,
                };
                Val::Agg(Rc::new(Agg::new(kind, found)))
            }
            None => found.into_iter().next().unwrap_or(Val::Indet),
        })
    }

    // -----------------------------------------------------------------
    // Operators
    // -----------------------------------------------------------------

    pub(crate) fn binary(&self, op: BinaryOp, l: &Val, r: &Val) -> EResult<Val> {
        use BinaryOp as B;
        let (a, b) = (l.base(), r.base());
        let unknown = Val::Logical(Logical::Unknown);
        Ok(match op {
            B::And | B::Or | B::Xor => {
                let la = logical_of(a)?;
                let lb = logical_of(b)?;
                Val::Logical(match op {
                    B::And => la.and(lb),
                    B::Or => la.or(lb),
                    _ => la.xor(lb),
                })
            }
            B::Eq => Val::Logical(self.value_eq(l, r, 0)?),
            B::Ne => Val::Logical(!self.value_eq(l, r, 0)?),
            B::InstanceEq => Val::Logical(self.instance_eq(l, r, 0)?),
            B::InstanceNe => Val::Logical(!self.instance_eq(l, r, 0)?),
            B::Lt | B::Gt | B::Le | B::Ge => {
                if a.is_indet() || b.is_indet() {
                    return Ok(unknown);
                }
                if let (Val::Agg(x), Val::Agg(y)) = (a, b) {
                    // Subset and superset.
                    let (small, big) = match op {
                        B::Le => (x, y),
                        B::Ge => (y, x),
                        _ => return err("'<' and '>' do not apply to aggregates"),
                    };
                    let mut all = Logical::True;
                    for i in &small.items {
                        all = all.and(self.member(i, big)?);
                    }
                    return Ok(Val::Logical(all));
                }
                let Some(o) = order(a, b, &|t, i| self.enum_index(t, i)) else {
                    return err(format!(
                        "cannot compare {} with {}",
                        a.kind_name(),
                        b.kind_name()
                    ));
                };
                use std::cmp::Ordering::*;
                Val::logical(match op {
                    B::Lt => o == Less,
                    B::Gt => o == Greater,
                    B::Le => o != Greater,
                    _ => o != Less,
                })
            }
            B::In => match b {
                Val::Indet => unknown,
                Val::Agg(agg) => {
                    if a.is_indet() {
                        unknown
                    } else {
                        Val::Logical(self.member(l, agg)?)
                    }
                }
                o => return err(format!("IN applied to {}", o.kind_name())),
            },
            B::Like => match (a, b) {
                (Val::String(s), Val::String(p)) => Val::logical(like(s, p)),
                (Val::Indet, _) | (_, Val::Indet) => unknown,
                _ => return err("LIKE needs strings"),
            },
            B::Add | B::Sub | B::Mul => self.add_like(op, l, r)?,
            B::RealDiv => {
                if a.is_indet() || b.is_indet() {
                    return Ok(Val::Indet);
                }
                let (x, y) = numbers(a, b, "/")?;
                if y == 0.0 {
                    return err("division by zero");
                }
                Val::Real(x / y)
            }
            B::IntDiv | B::Mod => {
                if a.is_indet() || b.is_indet() {
                    return Ok(Val::Indet);
                }
                let (x, y) = integers(a, b)?;
                if y == 0 {
                    return err("division by zero");
                }
                Val::Integer(
                    if op == B::IntDiv {
                        x.checked_div(y)
                    } else {
                        x.checked_rem_euclid(y)
                    }
                    .ok_or(EvalError("integer overflow".into()))?,
                )
            }
            B::Pow => {
                if a.is_indet() || b.is_indet() {
                    return Ok(Val::Indet);
                }
                match (a, b) {
                    (Val::Integer(x), Val::Integer(y)) if *y >= 0 => {
                        match u32::try_from(*y).ok().and_then(|y| x.checked_pow(y)) {
                            Some(v) => Val::Integer(v),
                            None => Val::Real((*x as f64).powf(*y as f64)),
                        }
                    }
                    _ => {
                        let (x, y) = numbers(a, b, "**")?;
                        Val::Real(x.powf(y))
                    }
                }
            }
            B::Combine => match (a, b) {
                (Val::Indet, _) | (_, Val::Indet) => Val::Indet,
                (Val::Inst(Inst::Local(x)), Val::Inst(Inst::Local(y))) => {
                    let mut partials = x.partials.borrow().clone();
                    partials.extend(y.partials.borrow().iter().cloned());
                    Val::Inst(Inst::Local(Rc::new(LocalInst::new(partials))))
                }
                _ => return err("'||' needs partial entity values"),
            },
        })
    }

    fn add_like(&self, op: BinaryOp, l: &Val, r: &Val) -> EResult<Val> {
        let (a, b) = (l.base(), r.base());
        match (a, b) {
            (Val::Agg(x), _) => return self.aggregate_op(op, x, b, true),
            (_, Val::Agg(y)) if op == BinaryOp::Add => return self.aggregate_op(op, y, a, false),
            _ => {}
        }
        if a.is_indet() || b.is_indet() {
            return Ok(Val::Indet);
        }
        Ok(match (op, a, b) {
            (BinaryOp::Add, Val::String(x), Val::String(y)) => {
                let mut s = String::with_capacity(x.len() + y.len());
                s.push_str(x);
                s.push_str(y);
                Val::String(s.into())
            }
            (BinaryOp::Add, Val::Binary(x), Val::Binary(y)) => {
                Val::Binary(x.iter().chain(y.iter()).copied().collect::<Vec<_>>().into())
            }
            (_, Val::Integer(x), Val::Integer(y)) => Val::Integer(
                match op {
                    BinaryOp::Add => x.checked_add(*y),
                    BinaryOp::Sub => x.checked_sub(*y),
                    _ => x.checked_mul(*y),
                }
                .ok_or(EvalError("integer overflow".into()))?,
            ),
            _ => {
                let (x, y) = numbers(a, b, "+, - or *")?;
                Val::Real(match op {
                    BinaryOp::Add => x + y,
                    BinaryOp::Sub => x - y,
                    _ => x * y,
                })
            }
        })
    }

    /// `+` (union), `-` (difference), `*` (intersection) with an aggregate
    /// `agg`; `left` says whether it is the left operand.
    fn aggregate_op(&self, op: BinaryOp, agg: &Rc<Agg>, other: &Val, left: bool) -> EResult<Val> {
        let mut items = agg.items.clone();
        let set = agg.kind == AggKind::Set;
        match (op, other) {
            (_, Val::Indet) => return Ok(Val::Indet),
            (BinaryOp::Add, Val::Agg(o)) => {
                for i in &o.items {
                    if !set
                        || self.member(i, &Agg::new(AggKind::Set, items.clone()))? != Logical::True
                    {
                        items.push(i.clone());
                    }
                }
            }
            (BinaryOp::Add, e) => {
                if !set || self.member(e, agg)? != Logical::True {
                    if left || agg.kind != AggKind::List {
                        items.push(e.clone());
                    } else {
                        items.insert(0, e.clone());
                    }
                }
            }
            (BinaryOp::Sub, o) => {
                let remove: Vec<Val> = match o {
                    Val::Agg(o) => o.items.clone(),
                    e => vec![e.clone()],
                };
                for r in &remove {
                    let mut k = 0;
                    while k < items.len() {
                        if self.instance_eq(&items[k], r, 0)? == Logical::True {
                            items.remove(k);
                            if !set {
                                break;
                            }
                        } else {
                            k += 1;
                        }
                    }
                }
            }
            (BinaryOp::Mul, Val::Agg(o)) => {
                let mut kept = Vec::new();
                for i in items {
                    if self.member(&i, o)? == Logical::True {
                        kept.push(i);
                    }
                }
                items = kept;
            }
            _ => return err("invalid aggregate operation"),
        }
        let kind = match agg.kind {
            AggKind::Array { .. } => AggKind::List,
            k => k,
        };
        Ok(Val::Agg(Rc::new(Agg::new(kind, items))))
    }

    /// Whether `v` is an element of `agg` (instance equality).
    fn member(&self, v: &Val, agg: &Agg) -> EResult<Logical> {
        let mut res = Logical::False;
        for i in &agg.items {
            match self.instance_eq(v, i, 0)? {
                Logical::True => return Ok(Logical::True),
                Logical::Unknown => res = Logical::Unknown,
                Logical::False => {}
            }
        }
        Ok(res)
    }

    /// `:=:`
    pub(crate) fn instance_eq(&self, l: &Val, r: &Val, depth: u32) -> EResult<Logical> {
        self.equal(l, r, depth, true)
    }

    /// `=`
    pub(crate) fn value_eq(&self, l: &Val, r: &Val, depth: u32) -> EResult<Logical> {
        self.equal(l, r, depth, false)
    }

    /// `=`, or `:=:` when `identity` (instances, also inside aggregates,
    /// are then equal only if they are the same instance).
    fn equal(&self, l: &Val, r: &Val, depth: u32, identity: bool) -> EResult<Logical> {
        if depth > 32 {
            return err("values nested too deeply to compare");
        }
        self.burn()?;
        let (a, b) = (l.base(), r.base());
        Ok(match (a, b) {
            (Val::Indet, _) | (_, Val::Indet) => Logical::Unknown,
            (Val::Inst(x) | Val::Group(x, _), Val::Inst(y) | Val::Group(y, _)) => {
                if x.same(y) {
                    Logical::True
                } else if identity {
                    Logical::False
                } else {
                    self.instances_equal(x, y, depth)?
                }
            }
            (Val::Agg(x), Val::Agg(y)) => {
                if x.items.len() != y.items.len() {
                    return Ok(Logical::False);
                }
                let ordered = matches!(x.kind, AggKind::List | AggKind::Array { .. });
                let mut res = Logical::True;
                if ordered {
                    for (p, q) in x.items.iter().zip(&y.items) {
                        res = res.and(self.equal(p, q, depth + 1, identity)?);
                        if res == Logical::False {
                            break;
                        }
                    }
                } else {
                    for p in &x.items {
                        let mut found = Logical::False;
                        for q in &y.items {
                            found = found.or(self.equal(p, q, depth + 1, identity)?);
                            if found == Logical::True {
                                break;
                            }
                        }
                        res = res.and(found);
                    }
                }
                res
            }
            (Val::Logical(x), Val::Logical(y)) => {
                if *x == Logical::Unknown || *y == Logical::Unknown {
                    Logical::Unknown
                } else {
                    Logical::from_bool(x == y)
                }
            }
            _ => match order(a, b, &|t, i| self.enum_index(t, i)) {
                Some(o) => Logical::from_bool(o == std::cmp::Ordering::Equal),
                None => Logical::False,
            },
        })
    }

    /// Value equality of two different instances: same types and equal
    /// explicit attributes.
    fn instances_equal(&self, x: &Inst, y: &Inst, depth: u32) -> EResult<Logical> {
        let fx = self.fields(x)?;
        let fy = self.fields(y)?;
        if fx.0 != fy.0 || fx.1.len() != fy.1.len() {
            return Ok(Logical::False);
        }
        let mut res = Logical::True;
        for ((kx, vx), (ky, vy)) in fx.1.iter().zip(&fy.1) {
            if kx != ky {
                return Ok(Logical::False);
            }
            res = res.and(self.value_eq(vx, vy, depth + 1)?);
            if res == Logical::False {
                break;
            }
        }
        Ok(res)
    }

    /// Entity types (leaves) and explicit attribute values of an instance,
    /// keyed by declaring entity and attribute index.
    #[allow(clippy::type_complexity)]
    fn fields(&self, i: &Inst) -> EResult<(Vec<EntityId>, Vec<((EntityId, String), Val)>)> {
        let mut out = Vec::new();
        let mut types;
        match i {
            Inst::File(id) => {
                let r = self.m.resolve(*id).map_err(EvalError)?;
                types = r.all.to_vec();
                for a in &r.attrs {
                    let (oe, oname, ty, _) = self.m.slot_info(a.slot);
                    out.push(((oe, oname.to_ascii_uppercase()), self.m.convert(&a.raw, ty)));
                }
            }
            Inst::Local(l) => {
                types = Vec::new();
                for (e, values) in l.partials.borrow().iter() {
                    types.extend_from_slice(self.m.closure(*e));
                    let own = self
                        .ir
                        .entity(*e)
                        .explicit
                        .iter()
                        .filter(|a| a.redeclares.is_none());
                    for (a, v) in own.zip(values) {
                        out.push(((*e, a.name.to_ascii_uppercase()), v.clone()));
                    }
                }
                types.sort_unstable();
                types.dedup();
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok((types, out))
    }

    // -----------------------------------------------------------------
    // Calls
    // -----------------------------------------------------------------

    fn call(&self, name: &str, args: &'a [Expr], env: &mut Env<'a>) -> EResult<Val> {
        if let Some(f) = with_upper(name, |k| self.t.functions.get(k).copied()) {
            let mut values = Vec::with_capacity(args.len());
            for a in args {
                values.push(self.eval(a, env)?);
            }
            return self.call_function(f, values);
        }
        if let Some(e) = self.entity_named(name) {
            let mut values = Vec::with_capacity(args.len());
            for a in args {
                values.push(self.eval(a, env)?);
            }
            return Ok(Val::Inst(Inst::Local(Rc::new(LocalInst::new(vec![(
                e, values,
            )])))));
        }
        if let Some(t) = self.type_named(name) {
            let [arg] = args else {
                return err(format!("{name} takes one argument"));
            };
            let v = self.eval(arg, env)?;
            return Ok(self.convert_to_type(t, v));
        }
        let mut values = Vec::with_capacity(args.len());
        for a in args {
            values.push(self.eval(a, env)?);
        }
        self.builtin(name, values)
    }

    /// `T(v)`: a value of defined type `T`.
    fn convert_to_type(&self, t: TypeId, v: Val) -> Val {
        match &self.ir.defined_type(t).underlying {
            Underlying::Enumeration { .. } => match v.base() {
                Val::Enum { item, .. } => Val::Enum {
                    ty: Some(t),
                    item: item.clone(),
                },
                _ => v,
            },
            Underlying::Select { .. } => v,
            Underlying::Alias { ultimate, .. } => {
                let inner = match (v.base(), ultimate) {
                    (Val::Integer(i), TypeRef::Real { .. }) => Val::Real(*i as f64),
                    _ => v,
                };
                Val::Defined(t, Rc::new(inner))
            }
        }
    }

    /// Runs the declarations and body of a global rule, with `extents`
    /// (one set of instances per entity of its FOR list) bound to the
    /// entity names; the returned environment evaluates its WHERE rules.
    pub(crate) fn run_rule(&self, rule: &'a ast::RuleDecl, extents: Vec<Val>) -> EResult<Env<'a>> {
        let mut env = Env::new(None, None);
        for (name, extent) in rule.entities.iter().zip(extents) {
            env.bind(&name.name, extent, None);
        }
        self.head(&rule.head, &mut env)?;
        match self.stmts(&rule.body, &mut env)? {
            Flow::Next | Flow::Return(_) => Ok(env),
            Flow::Escape | Flow::Skip => err("ESCAPE or SKIP outside REPEAT"),
        }
    }

    pub(crate) fn call_function(&self, f: &'a ast::FunctionDecl, args: Vec<Val>) -> EResult<Val> {
        let depth = self.depth.get();
        if depth >= MAX_CALL_DEPTH {
            return err(format!("calls nested too deeply in {}", f.name.name));
        }
        // Same function, same arguments: same result.
        // Local instances may change after the call: such arguments are
        // not remembered, and remembered results are copied in and out.
        let small = args.iter().map(|a| size(a, 0)).sum::<usize>() <= MEMO_MAX_VALUES;
        let slot = if small && !args.iter().any(|a| has_local(a, 0)) {
            let mut h =
                (f as *const ast::FunctionDecl as usize as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            for a in &args {
                h = h.rotate_left(17) ^ crate::val::hash_val(a, &self.memo_keys);
            }
            let slot = (h as usize) % MEMO_SLOTS;
            if let Some(Some(m)) = self.memo.borrow().get(slot) {
                if std::ptr::eq(m.function, f)
                    && m.args.len() == args.len()
                    && m.args.iter().zip(&args).all(|(a, b)| same(a, b, 0))
                {
                    self.burn()?;
                    return Ok(fresh(&m.result, &mut Vec::new(), 0));
                }
            }
            Some(slot)
        } else {
            None
        };
        let kept = slot.map(|_| args.clone());
        self.depth.set(depth + 1);
        let result = self.run_function(f, args);
        self.depth.set(depth);
        if let (Some(slot), Some(args), Ok(v)) = (slot, kept, &result) {
            if size(v, 0) <= MEMO_MAX_VALUES {
                let mut memo = self.memo.borrow_mut();
                if memo.is_empty() {
                    memo.resize_with(MEMO_SLOTS, || None);
                }
                memo[slot] = Some(Memo {
                    function: f,
                    args,
                    result: fresh(v, &mut Vec::new(), 0),
                });
            }
        }
        result
    }

    fn run_function(&self, f: &'a ast::FunctionDecl, args: Vec<Val>) -> EResult<Val> {
        let mut env = Env::new(None, None);
        let mut args = args.into_iter();
        for p in &f.params {
            for n in &p.names {
                let v = args.next().unwrap_or(Val::Indet);
                env.bind(&n.name, v, Some(&p.ty));
            }
        }
        self.head(&f.head, &mut env)?;
        match self.stmts(&f.body, &mut env)? {
            Flow::Return(v) => Ok(self.coerce(v, Some(&f.return_type))),
            _ => err(format!("{} ends without RETURN", f.name.name)),
        }
    }

    fn head(&self, head: &'a ast::AlgorithmHead, env: &mut Env<'a>) -> EResult<()> {
        for c in &head.constants {
            let v = self.eval(&c.value, env)?;
            let v = self.coerce_in(v, &c.ty, env)?;
            env.bind(&c.name.name, v, Some(&c.ty));
        }
        for l in &head.locals {
            let v = match &l.init {
                Some(i) => {
                    let v = self.eval(i, env)?;
                    self.coerce_in(v, &l.ty, env)?
                }
                None => Val::Indet,
            };
            for n in &l.names {
                env.bind(&n.name, v.clone(), Some(&l.ty));
            }
        }
        Ok(())
    }

    /// Gives an aggregate value the kind of its declared type (an
    /// initializer `[...]` assigned to a SET becomes a set).
    pub(crate) fn coerce(&self, v: Val, ty: Option<&TypeSpec>) -> Val {
        let Some(ty) = ty else {
            return v;
        };
        match (ty, v) {
            (TypeSpec::Aggregation(a), Val::Agg(agg)) => {
                let kind = match a.kind {
                    ast::AggregationKind::Set => AggKind::Set,
                    ast::AggregationKind::Bag => AggKind::Bag,
                    ast::AggregationKind::List => AggKind::List,
                    ast::AggregationKind::Array => match agg.kind {
                        AggKind::Array { .. } => agg.kind,
                        _ => AggKind::Array {
                            lo: 1,
                            hi: agg.items.len() as i64,
                        },
                    },
                };
                if kind == agg.kind {
                    return Val::Agg(agg);
                }
                let mut items = agg.items.clone();
                if kind == AggKind::Set {
                    let mut unique: Vec<Val> = Vec::with_capacity(items.len());
                    for i in items {
                        let dup = unique
                            .iter()
                            .any(|u| matches!(self.instance_eq(u, &i, 0), Ok(Logical::True)));
                        if !dup {
                            unique.push(i);
                        }
                    }
                    items = unique;
                }
                Val::Agg(Rc::new(Agg::new(kind, items)))
            }
            (TypeSpec::Simple(ast::SimpleType::Real { .. }), Val::Integer(i)) => {
                Val::Real(i as f64)
            }
            (_, v) => v,
        }
    }

    /// Declared bounds of an `ARRAY` type, evaluated in `env`.
    fn array_bounds(&self, ty: &'a TypeSpec, env: &mut Env<'a>) -> EResult<Option<(i64, i64)>> {
        let TypeSpec::Aggregation(a) = ty else {
            return Ok(None);
        };
        let (ast::AggregationKind::Array, Some(b)) = (a.kind, &a.bounds) else {
            return Ok(None);
        };
        let lo = self.eval(&b.lower, env)?;
        let hi = self.eval(&b.upper, env)?;
        Ok(match (lo.base(), hi.base()) {
            (Val::Integer(lo), Val::Integer(hi)) if hi >= lo => Some((*lo, *hi)),
            _ => None,
        })
    }

    /// [`Interp::coerce`], with the declared bounds of an `ARRAY`
    /// (`ARRAY [Low:U]`: the value is indexed from `Low`).
    fn coerce_in(&self, v: Val, ty: &'a TypeSpec, env: &mut Env<'a>) -> EResult<Val> {
        if let (Val::Agg(agg), Some((lo, hi))) = (&v, self.array_bounds(ty, env)?) {
            let mut a = Agg::new(
                AggKind::Array {
                    lo,
                    hi: lo + agg.items.len() as i64 - 1,
                },
                agg.items.clone(),
            );
            a.bounds = (Some(lo), Some(hi));
            return Ok(Val::Agg(Rc::new(a)));
        }
        Ok(self.coerce(v, Some(ty)))
    }

    fn coerce_ref(&self, v: Val, ty: &TypeRef) -> Val {
        match (ty, v) {
            (TypeRef::Real { .. }, Val::Integer(i)) => Val::Real(i as f64),
            (TypeRef::Aggregation(a), Val::Agg(agg))
                if a.aggregation == ast::AggregationKind::Set && agg.kind != AggKind::Set =>
            {
                let spec = TypeSpec::Aggregation(Box::new(ast::AggregationType {
                    kind: ast::AggregationKind::Set,
                    bounds: None,
                    optional: false,
                    unique: false,
                    element: TypeSpec::Generic { label: None },
                }));
                self.coerce(Val::Agg(agg), Some(&spec))
            }
            (_, v) => v,
        }
    }

    // -----------------------------------------------------------------
    // Statements
    // -----------------------------------------------------------------

    fn stmts(&self, body: &'a [Stmt], env: &mut Env<'a>) -> EResult<Flow> {
        for s in body {
            match self.stmt(s, env)? {
                Flow::Next => {}
                f => return Ok(f),
            }
        }
        Ok(Flow::Next)
    }

    fn stmt(&self, s: &'a Stmt, env: &mut Env<'a>) -> EResult<Flow> {
        self.burn()?;
        match s {
            Stmt::Null => Ok(Flow::Next),
            Stmt::Escape => Ok(Flow::Escape),
            Stmt::Skip => Ok(Flow::Skip),
            Stmt::Return { value } => Ok(Flow::Return(match value {
                Some(v) => self.eval(v, env)?,
                None => Val::Indet,
            })),
            Stmt::Compound { body } => self.stmts(body, env),
            Stmt::Alias { name, target, body } => {
                let v = self.eval(target, env)?;
                env.push_scope();
                env.bind(&name.name, v, None);
                let r = self.stmts(body, env);
                env.pop_scope();
                r
            }
            Stmt::Assign { target, value } => {
                let v = self.eval(value, env)?;
                self.assign(target, v, env)?;
                Ok(Flow::Next)
            }
            Stmt::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let c = self.eval(condition, env)?;
                if matches!(c.base(), Val::Logical(Logical::True)) {
                    self.stmts(then_branch, env)
                } else {
                    self.stmts(else_branch, env)
                }
            }
            Stmt::Case {
                selector,
                actions,
                otherwise,
            } => {
                let sel = self.eval(selector, env)?;
                for a in actions {
                    for l in &a.labels {
                        let lv = self.eval(l, env)?;
                        if self.value_eq(&sel, &lv, 0)? == Logical::True {
                            return self.stmt(&a.stmt, env);
                        }
                    }
                }
                match otherwise {
                    Some(o) => self.stmt(o, env),
                    None => Ok(Flow::Next),
                }
            }
            Stmt::Repeat { control, body } => self.repeat(control, body, env),
            Stmt::Call { procedure, args } => {
                self.call_procedure(&procedure.name, args, env)?;
                Ok(Flow::Next)
            }
        }
    }

    fn repeat(
        &self,
        control: &'a ast::RepeatControl,
        body: &'a [Stmt],
        env: &mut Env<'a>,
    ) -> EResult<Flow> {
        env.push_scope();
        let result = self.repeat_inner(control, body, env);
        env.pop_scope();
        result
    }

    fn repeat_inner(
        &self,
        control: &'a ast::RepeatControl,
        body: &'a [Stmt],
        env: &mut Env<'a>,
    ) -> EResult<Flow> {
        let mut range = None;
        if let Some(inc) = &control.increment {
            let from = self.eval(&inc.from, env)?;
            let to = self.eval(&inc.to, env)?;
            let by = match &inc.by {
                Some(b) => self.eval(b, env)?,
                None => Val::Integer(1),
            };
            // An indeterminate bound skips the loop (ISO 10303-11, 13.9.1).
            if from.is_indet() || to.is_indet() || by.is_indet() {
                return Ok(Flow::Next);
            }
            let (Val::Integer(f), Val::Integer(t), Val::Integer(b)) =
                (from.base(), to.base(), by.base())
            else {
                return err("REPEAT bounds must be integers");
            };
            if *b == 0 {
                return err("REPEAT increment is zero");
            }
            env.bind(&inc.var.name, Val::Integer(*f), None);
            range = Some((*f, *t, *b));
        }
        let mut i = range.map_or(0, |r| r.0);
        loop {
            if let Some((_, t, b)) = range {
                if (b > 0 && i > t) || (b < 0 && i < t) {
                    break;
                }
                if let Some(v) = env.var_mut(
                    control
                        .increment
                        .as_ref()
                        .map_or("", |c| c.var.name.as_str()),
                ) {
                    v.val = Val::Integer(i);
                }
            }
            if let Some(w) = &control.while_cond {
                let c = self.eval(w, env)?;
                if !matches!(c.base(), Val::Logical(Logical::True)) {
                    break;
                }
            }
            self.burn()?;
            match self.stmts(body, env)? {
                Flow::Return(v) => return Ok(Flow::Return(v)),
                Flow::Escape => break,
                Flow::Next | Flow::Skip => {}
            }
            if let Some(u) = &control.until_cond {
                let c = self.eval(u, env)?;
                if matches!(c.base(), Val::Logical(Logical::True)) {
                    break;
                }
            }
            match range {
                Some((_, _, b)) => match i.checked_add(b) {
                    Some(n) => i = n,
                    None => break,
                },
                None if control.while_cond.is_none() && control.until_cond.is_none() => {
                    // `REPEAT;` with no control runs until ESCAPE or RETURN.
                }
                None => {}
            }
        }
        Ok(Flow::Next)
    }

    /// `target := value`.
    fn assign(&self, target: &'a Expr, value: Val, env: &mut Env<'a>) -> EResult<()> {
        match &target.kind {
            ExprKind::Ref { name } => {
                let ty = env.var_mut(&name.name).map(|v| v.ty);
                let Some(ty) = ty else {
                    return err(format!("cannot assign to '{}'", name.name));
                };
                let value = match ty {
                    Some(ty) => self.coerce_in(value, ty, env)?,
                    None => value,
                };
                if let Some(v) = env.var_mut(&name.name) {
                    v.val = value;
                }
                Ok(())
            }
            ExprKind::Index { .. } | ExprKind::Attribute { .. } => {
                // The path from the variable to the target, outermost last.
                let mut steps = Vec::new();
                let mut at = target;
                let root = loop {
                    match &at.kind {
                        ExprKind::Index {
                            base,
                            low,
                            high: None,
                        } => {
                            let i = self.eval(low, env)?;
                            let Val::Integer(i) = i.base() else {
                                return err("index is not an integer");
                            };
                            steps.push(Step::Index(*i));
                            at = base;
                        }
                        ExprKind::Attribute { base, name } => {
                            steps.push(Step::Attr(&name.name));
                            at = base;
                        }
                        ExprKind::Group { base, .. } => at = base,
                        ExprKind::Ref { name } => break &name.name,
                        _ => return err("invalid assignment target"),
                    }
                };
                let Some(var) = env.var_mut(root) else {
                    return err(format!("cannot assign to '{root}'"));
                };
                let ty = var.ty;
                // Taken out of the variable, the value is usually not shared
                // and is changed in place.
                let mut current = std::mem::replace(&mut var.val, Val::Indet);
                // The first element assigned to an ARRAY variable with known
                // bounds creates the array, other elements indeterminate.
                if let (Val::Indet, Some(Step::Index(_)), Some(ty)) = (&current, steps.last(), ty) {
                    match self.array_bounds(ty, env) {
                        Ok(Some((lo, hi))) => {
                            let n = usize::try_from(hi - lo + 1).unwrap_or(0);
                            if n > 1 << 20 {
                                return err("array too large");
                            }
                            for _ in 0..n / 64 {
                                self.burn()?;
                            }
                            current = Val::Agg(Rc::new(Agg::new(
                                AggKind::Array { lo, hi },
                                vec![Val::Indet; n],
                            )));
                        }
                        Ok(None) => {}
                        Err(e) => return Err(e),
                    }
                }
                let result = self.store(&mut current, &steps, value);
                if let Some(var) = env.var_mut(root) {
                    var.val = current;
                }
                result
            }
            ExprKind::Group { base, .. } => self.assign(base, value, env),
            _ => err("invalid assignment target"),
        }
    }

    /// A local instance with the partial entities and values of `#id`.
    fn local_copy(&self, id: u64) -> EResult<LocalInst> {
        let r = self.m.resolve(id).map_err(EvalError)?;
        // Every entity of the instance, supertypes included, is a partial
        // entity with the attributes it declares.
        let mut partials = Vec::with_capacity(r.all.len());
        for &e in r.all.iter() {
            let values = self
                .ir
                .entity(e)
                .explicit
                .iter()
                .filter(|a| a.redeclares.is_none())
                .map(|a| {
                    r.attrs
                        .iter()
                        .find(|x| {
                            let (oe, name, _, _) = self.m.slot_info(x.slot);
                            oe == e && name.eq_ignore_ascii_case(&a.name)
                        })
                        .map_or(Val::Indet, |x| self.m.value_of(x))
                })
                .collect();
            partials.push((e, values));
        }
        Ok(LocalInst::new(partials))
    }

    /// Stores `value` at the end of `steps` (outermost last) in `v`.
    fn store(&self, v: &mut Val, steps: &[Step<'_>], value: Val) -> EResult<()> {
        let Some((step, rest)) = steps.split_last() else {
            *v = value;
            return Ok(());
        };
        let mut v = v;
        while let Val::Defined(_, inner) = v {
            v = Rc::make_mut(inner);
        }
        // Changing an instance of the file changes a local copy.
        if let (Step::Attr(_), Val::Inst(Inst::File(id))) = (step, &*v) {
            let copy = self.local_copy(*id)?;
            *v = Val::Inst(Inst::Local(Rc::new(copy)));
        }
        match (step, v) {
            (Step::Index(i), Val::Agg(agg)) => {
                let agg = Rc::make_mut(agg);
                let k = i - agg.lo_index();
                if k < 0 || k as usize >= agg.items.len() {
                    return err(format!("index {i} out of range"));
                }
                self.store(&mut agg.items[k as usize], rest, value)
            }
            (Step::Index(_), _) => err("indexed assignment to a value that is not an aggregate"),
            (Step::Attr(name), Val::Inst(Inst::Local(l))) => {
                // Shared: the change is seen through every reference.
                let l = Rc::clone(l);
                let Ok(mut partials) = l.partials.try_borrow_mut() else {
                    return err("an instance is changed while it is being changed");
                };
                for (e, values) in partials.iter_mut() {
                    let own = self
                        .ir
                        .entity(*e)
                        .explicit
                        .iter()
                        .filter(|a| a.redeclares.is_none());
                    for (a, v) in own.zip(values.iter_mut()) {
                        if a.name.eq_ignore_ascii_case(name) {
                            return self.store(v, rest, value);
                        }
                    }
                }
                err(format!("no attribute '{name}'"))
            }
            (Step::Attr(_), _) => err("only attributes of local instances can be assigned"),
        }
    }

    fn call_procedure(&self, name: &str, args: &'a [Expr], env: &mut Env<'a>) -> EResult<()> {
        let mut values = Vec::with_capacity(args.len());
        for a in args {
            values.push(self.eval(a, env)?);
        }
        let upper = name.to_ascii_uppercase();
        match upper.as_str() {
            "INSERT" | "REMOVE" => {
                let Some(target) = args.first() else {
                    return err(format!("{upper} needs arguments"));
                };
                let agg = match values.first().map(Val::base) {
                    Some(Val::Agg(a)) => a.clone(),
                    Some(Val::Indet) => return Ok(()),
                    _ => return err(format!("{upper} needs an aggregate")),
                };
                let mut agg = (*agg).clone();
                if upper == "INSERT" {
                    let (Some(e), Some(Val::Integer(p))) =
                        (values.get(1), values.get(2).map(Val::base))
                    else {
                        return err("INSERT(list, element, position)");
                    };
                    let p = *p;
                    if p < 0 || p as usize > agg.items.len() {
                        return err("INSERT position out of range");
                    }
                    agg.items.insert(p as usize, e.clone());
                } else {
                    let Some(Val::Integer(p)) = values.get(1).map(Val::base) else {
                        return err("REMOVE(list, position)");
                    };
                    let p = *p;
                    if p < 1 || p as usize > agg.items.len() {
                        return err("REMOVE position out of range");
                    }
                    agg.items.remove(p as usize - 1);
                }
                self.assign(target, Val::Agg(Rc::new(agg)), env)
            }
            _ => {
                let Some(p) = self.t.procedures.get(&upper).copied() else {
                    return err(format!("unknown procedure '{name}'"));
                };
                let depth = self.depth.get();
                if depth >= MAX_CALL_DEPTH {
                    return err("calls nested too deeply");
                }
                self.depth.set(depth + 1);
                let mut callee = Env::new(None, None);
                let mut it = values.into_iter();
                for prm in &p.params {
                    for n in &prm.names {
                        callee.bind(&n.name, it.next().unwrap_or(Val::Indet), Some(&prm.ty));
                    }
                }
                let r = self
                    .head(&p.head, &mut callee)
                    .and_then(|_| self.stmts(&p.body, &mut callee));
                self.depth.set(depth);
                r?;
                // Copy VAR parameters back.
                let mut k = 0;
                for prm in &p.params {
                    for n in &prm.names {
                        if prm.var {
                            if let (Some(arg), Some(v)) =
                                (args.get(k), callee.get(&n.name).cloned())
                            {
                                self.assign(arg, v, env)?;
                            }
                        }
                        k += 1;
                    }
                }
                Ok(())
            }
        }
    }
}

/// An address in the current stack frame.
#[inline(always)]
fn stack_address() -> usize {
    let marker = 0u8;
    std::hint::black_box(std::ptr::addr_of!(marker)) as usize
}

/// Whether `e` is a call of the built-in TYPEOF with one argument.
/// Number of values in `v` (elements of aggregates and attributes of local
/// instances, recursively), stopping past the memo limit.
fn size(v: &Val, depth: u32) -> usize {
    if depth > 8 {
        return MEMO_MAX_VALUES + 1;
    }
    match v {
        Val::Defined(_, inner) => size(inner, depth + 1),
        Val::Agg(a) => {
            let mut n = 1;
            for i in &a.items {
                n += size(i, depth + 1);
                if n > MEMO_MAX_VALUES {
                    break;
                }
            }
            n
        }
        Val::Inst(Inst::Local(l)) | Val::Group(Inst::Local(l), _) => {
            let mut n = 1;
            let Ok(partials) = l.partials.try_borrow() else {
                return MEMO_MAX_VALUES + 1;
            };
            for (_, values) in partials.iter() {
                for i in values {
                    n += size(i, depth + 1);
                }
                if n > MEMO_MAX_VALUES {
                    break;
                }
            }
            n
        }
        _ => 1,
    }
}

/// Whether `v` holds a local instance.
fn has_local(v: &Val, depth: u32) -> bool {
    if depth > 32 {
        return true;
    }
    match v {
        Val::Inst(Inst::Local(_)) | Val::Group(Inst::Local(_), _) => true,
        Val::Defined(_, inner) => has_local(inner, depth + 1),
        Val::Agg(a) => a.items.iter().any(|i| has_local(i, depth + 1)),
        _ => false,
    }
}

/// A copy of `v` with new local instances (the same instance twice in `v`
/// is one new instance twice in the copy).
fn fresh(v: &Val, made: &mut Vec<(*const LocalInst, Rc<LocalInst>)>, depth: u32) -> Val {
    if depth > 32 || !has_local(v, 0) {
        return v.clone();
    }
    let inst = |l: &Rc<LocalInst>, made: &mut Vec<(*const LocalInst, Rc<LocalInst>)>| {
        if let Some((_, n)) = made.iter().find(|(p, _)| std::ptr::eq(*p, Rc::as_ptr(l))) {
            return Rc::clone(n);
        }
        let partials = l
            .partials
            .borrow()
            .iter()
            .map(|(e, values)| {
                (
                    *e,
                    values.iter().map(|x| fresh(x, made, depth + 1)).collect(),
                )
            })
            .collect();
        let n = Rc::new(LocalInst::new(partials));
        made.push((Rc::as_ptr(l), Rc::clone(&n)));
        n
    };
    match v {
        Val::Inst(Inst::Local(l)) => Val::Inst(Inst::Local(inst(l, made))),
        Val::Group(Inst::Local(l), e) => Val::Group(Inst::Local(inst(l, made)), *e),
        Val::Defined(t, inner) => Val::Defined(*t, Rc::new(fresh(inner, made, depth + 1))),
        Val::Agg(a) => {
            let mut c = Agg::new(
                a.kind,
                a.items.iter().map(|x| fresh(x, made, depth + 1)).collect(),
            );
            c.bounds = a.bounds;
            Val::Agg(Rc::new(c))
        }
        v => v.clone(),
    }
}

/// Whether two arguments are the same for the function call cache: same
/// kinds and values, the same instances (local ones by identity).
fn same(a: &Val, b: &Val, depth: u32) -> bool {
    if depth > 32 {
        return false;
    }
    match (a, b) {
        (Val::Indet, Val::Indet) => true,
        (Val::Integer(x), Val::Integer(y)) => x == y,
        (Val::Real(x), Val::Real(y)) => x.to_bits() == y.to_bits(),
        (Val::String(x), Val::String(y)) => x == y,
        (Val::Binary(x), Val::Binary(y)) => x == y,
        (Val::Logical(x), Val::Logical(y)) => x == y,
        (Val::Enum { ty: t1, item: i1 }, Val::Enum { ty: t2, item: i2 }) => t1 == t2 && i1 == i2,
        (Val::Inst(x), Val::Inst(y)) => same_inst(x, y),
        (Val::Group(x, e1), Val::Group(y, e2)) => e1 == e2 && same_inst(x, y),
        (Val::Defined(t1, x), Val::Defined(t2, y)) => t1 == t2 && same(x, y, depth + 1),
        (Val::Agg(x), Val::Agg(y)) => {
            Rc::ptr_eq(x, y)
                || (x.kind == y.kind
                    && x.bounds == y.bounds
                    && x.items.len() == y.items.len()
                    && x.items
                        .iter()
                        .zip(&y.items)
                        .all(|(a, b)| same(a, b, depth + 1)))
        }
        _ => false,
    }
}

fn same_inst(a: &Inst, b: &Inst) -> bool {
    match (a, b) {
        (Inst::File(x), Inst::File(y)) => x == y,
        (Inst::Local(x), Inst::Local(y)) => Rc::ptr_eq(x, y),
        _ => false,
    }
}

fn is_typeof(e: &Expr) -> bool {
    matches!(&e.kind, ExprKind::Call { function, args } if args.len() == 1 && function.name.eq_ignore_ascii_case("TYPEOF"))
}

fn logical_of(v: &Val) -> EResult<Logical> {
    match v {
        Val::Indet => Ok(Logical::Unknown),
        Val::Logical(l) => Ok(*l),
        o => err(format!("expected a LOGICAL, found {}", o.kind_name())),
    }
}

fn numbers(a: &Val, b: &Val, op: &str) -> EResult<(f64, f64)> {
    match (a.as_number(), b.as_number()) {
        (Some(x), Some(y)) => Ok((x, y)),
        _ => err(format!(
            "'{op}' applied to {} and {}",
            a.kind_name(),
            b.kind_name()
        )),
    }
}

fn integers(a: &Val, b: &Val) -> EResult<(i64, i64)> {
    match (a, b) {
        (Val::Integer(x), Val::Integer(y)) => Ok((*x, *y)),
        (Val::Real(_) | Val::Integer(_), Val::Real(_) | Val::Integer(_)) => Ok((
            a.as_number().unwrap_or(0.0) as i64,
            b.as_number().unwrap_or(0.0) as i64,
        )),
        _ => err("DIV and MOD need numbers"),
    }
}

/// `base[lo]` or `base[lo:hi]`.
fn index(base: &Val, lo: &Val, hi: Option<&Val>) -> EResult<Val> {
    if base.is_indet() || lo.is_indet() || hi.is_some_and(Val::is_indet) {
        return Ok(Val::Indet);
    }
    let Val::Integer(i) = lo.base() else {
        return err("index is not an integer");
    };
    let j = match hi.map(Val::base) {
        Some(Val::Integer(j)) => Some(*j),
        Some(_) => return err("index is not an integer"),
        None => None,
    };
    match base.base() {
        Val::Agg(a) => {
            if j.is_some() {
                return err("aggregates cannot be indexed with a range");
            }
            let k = i - a.lo_index();
            Ok(if k < 0 {
                Val::Indet
            } else {
                a.items.get(k as usize).cloned().unwrap_or(Val::Indet)
            })
        }
        Val::String(s) => {
            let chars: Vec<char> = s.chars().collect();
            let j = j.unwrap_or(*i);
            if *i < 1 || j < *i || j as usize > chars.len() {
                return err("string index out of range");
            }
            Ok(Val::String(
                chars[*i as usize - 1..j as usize]
                    .iter()
                    .collect::<String>()
                    .into(),
            ))
        }
        Val::Binary(b) => {
            let j = j.unwrap_or(*i);
            if *i < 1 || j < *i || j as usize > b.len() {
                return err("binary index out of range");
            }
            Ok(Val::Binary(b[*i as usize - 1..j as usize].to_vec().into()))
        }
        o => err(format!("cannot index {}", o.kind_name())),
    }
}

/// Whether `v` is, or contains, a reference to `#id`.
fn refers_to(v: &Val, id: u64) -> bool {
    match v.base() {
        Val::Inst(Inst::File(x)) | Val::Group(Inst::File(x), _) => *x == id,
        Val::Agg(a) => a.items.iter().any(|i| refers_to(i, id)),
        _ => false,
    }
}
