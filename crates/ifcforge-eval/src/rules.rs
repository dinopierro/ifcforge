// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The rules of a schema checked on a population (ISO 10303-11):
//!
//! - WHERE rules of entities (9.2.2.2) and of defined types (9.4), on
//!   every value of such a type, through aliases, selects and aggregates;
//! - UNIQUE rules of entities (9.2.2.1), across all instances;
//! - cardinalities of inverse attributes (9.2.1.3);
//! - uniqueness of the elements of `SET` and `... OF UNIQUE` aggregates
//!   (8.2);
//! - global rules (`RULE ... FOR`, 9.6), on the extents of their entities.
//!
//! A rule is violated only when it evaluates to FALSE; UNKNOWN (for
//! example from an indeterminate optional attribute) satisfies it. A rule
//! whose evaluation cannot complete is reported separately as an error.

use std::collections::hash_map::RandomState;
use std::io;
use std::rc::Rc;

use ifcforge_express::ast;
use ifcforge_schema::{Bound, EntityId, SchemaIr, TypeId, TypeRef, Underlying};
use ifcforge_step::Population;
use ifcforge_step::spill::{SpillFactory, Stash};

use crate::fast::FxMap;
use crate::interp::{DEFAULT_FUEL, DEFAULT_STACK, Env, Interp};
use crate::model::{Model, Resolved};
use crate::val::{Agg, AggKind, Inst, Logical, Val, hash_val};

/// What a failed rule is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RuleKind {
    /// A WHERE rule of an entity, or of a defined type (then `attribute`
    /// names the attribute holding the value).
    Where,
    /// A UNIQUE rule of an entity.
    Unique,
    /// The cardinality of an inverse attribute.
    Inverse,
    /// Equal elements in a `SET` or `... OF UNIQUE` aggregate.
    AggregateUnique,
    /// A WHERE rule of a global rule.
    Global,
    /// An aggregate size, or a string or binary width, outside the bounds
    /// of its type: bounds that depend on other values, for explicit
    /// attributes, and every bound for derived attributes.
    Bounds,
    /// A derived attribute that cannot be evaluated.
    Derived,
}

impl RuleKind {
    pub const COUNT: usize = 7;
    pub const ALL: [RuleKind; RuleKind::COUNT] = [
        RuleKind::Where,
        RuleKind::Unique,
        RuleKind::Inverse,
        RuleKind::AggregateUnique,
        RuleKind::Global,
        RuleKind::Bounds,
        RuleKind::Derived,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    /// A short English name.
    pub fn name(self) -> &'static str {
        match self {
            RuleKind::Where => "WHERE rules",
            RuleKind::Unique => "UNIQUE rules",
            RuleKind::Inverse => "inverse attribute cardinalities",
            RuleKind::AggregateUnique => "unique aggregate elements",
            RuleKind::Global => "global rules",
            RuleKind::Bounds => "bounds depending on values",
            RuleKind::Derived => "derived attribute values",
        }
    }
}

/// How a rule failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The rule evaluated to FALSE.
    Violated,
    /// The rule could not be evaluated.
    Error(String),
}

/// A rule that does not hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleFailure {
    pub kind: RuleKind,
    /// Instance name (`#id`); `None` for a global rule.
    pub id: Option<u64>,
    /// Entity, defined type or global rule declaring the rule.
    pub declared_in: String,
    /// Rule label (`WR1`, `UR1`), or its position when unlabelled; the
    /// attribute for inverse and aggregate checks.
    pub rule: String,
    /// For a type rule, the attribute holding the value.
    pub attribute: Option<String>,
    pub outcome: Outcome,
    /// What was found (`same values as #12`, `2 instances, expected [0:1]`).
    pub detail: Option<String>,
}

impl std::fmt::Display for RuleFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(id) = self.id {
            write!(f, "#{id}: ")?;
        }
        if self.kind == RuleKind::Global {
            write!(f, "RULE ")?;
        }
        write!(f, "{}.{}", self.declared_in, self.rule)?;
        match self.kind {
            RuleKind::Unique => write!(f, " (UNIQUE)")?,
            RuleKind::Inverse => write!(f, " (INVERSE)")?,
            RuleKind::AggregateUnique => write!(f, " (unique elements)")?,
            RuleKind::Bounds => write!(f, " (bounds)")?,
            RuleKind::Derived => write!(f, " (derived)")?,
            RuleKind::Where | RuleKind::Global => {}
        }
        if let Some(a) = &self.attribute {
            write!(f, " (attribute {a})")?;
        }
        match &self.outcome {
            Outcome::Violated => write!(f, " is violated")?,
            Outcome::Error(e) => write!(f, " cannot be evaluated: {e}")?,
        }
        if let Some(d) = &self.detail {
            write!(f, ": {d}")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct RuleOptions {
    /// Evaluation steps allowed for one rule.
    pub fuel: u64,
    /// Stack bytes one rule evaluation may use; lower it when running on
    /// a small stack.
    pub stack: usize,
    /// Failures kept at most (the rest are only counted).
    pub max_failures: usize,
    /// Bytes kept in memory by the structures that grow with the population
    /// (`None`: no limit), the rest being spilled as the file's options say:
    /// three quarters for the reverse reference index (inverse attributes,
    /// USEDIN, ROLESOF; 4 bytes per instance and 5 per reference), an eighth
    /// for the UNIQUE hashes (8 bytes per instance concerned, sorted within
    /// the budget), an eighth for the extents of global rules (a global rule
    /// whose extents do not fit is reported as not evaluable).
    pub memory_budget: Option<usize>,
    /// Called as the work advances: the phase, done and total (0 when
    /// unknown) and a detail (the global rule being evaluated, ...).
    pub progress: Option<RuleProgress>,
}

/// A phase of [`check_rules`], for progress reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RulePhase {
    /// The rules of each instance, in file order (instances).
    Instances,
    /// Building the reverse reference index, on first use by an inverse
    /// attribute, USEDIN or ROLESOF (instances scanned).
    ReverseIndex,
    /// Comparing the instances whose UNIQUE values have equal hashes
    /// (instances).
    Unique,
    /// Global rules (rules).
    Global,
}

/// Receives `(phase, done, total, detail)`; `total` is 0 when unknown.
#[derive(Clone)]
pub struct RuleProgress(std::rc::Rc<ProgressCallback>);

type ProgressCallback = dyn Fn(RulePhase, u64, u64, &str);

impl RuleProgress {
    pub fn new(f: impl Fn(RulePhase, u64, u64, &str) + 'static) -> Self {
        Self(std::rc::Rc::new(f))
    }

    pub fn call(&self, phase: RulePhase, done: u64, total: u64, detail: &str) {
        (self.0)(phase, done, total, detail)
    }
}

impl std::fmt::Debug for RuleProgress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RuleProgress")
    }
}

impl Default for RuleOptions {
    fn default() -> Self {
        Self {
            fuel: DEFAULT_FUEL,
            stack: DEFAULT_STACK,
            max_failures: 1000,
            memory_budget: None,
            progress: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RuleReport {
    /// Instances checked.
    pub instances: u64,
    /// Rule evaluations performed (each rule on each instance, value or
    /// population it applies to).
    pub evaluations: u64,
    /// Evaluations that gave UNKNOWN (the rule holds).
    pub unknown: u64,
    pub violations: u64,
    pub errors: u64,
    /// The first `max_failures` failures.
    pub failures: Vec<RuleFailure>,
    /// Instances of each entity (by `EntityId`), subtypes included: each
    /// WHERE, UNIQUE and INVERSE rule of the entity was checked on them.
    pub entity_instances: Vec<u64>,
    /// Values of each defined type (by `TypeId`) whose WHERE rules were
    /// checked.
    pub type_values: Vec<u64>,
    /// Evaluations of each kind of rule (by `RuleKind::index`).
    pub by_kind: [u64; RuleKind::COUNT],
    /// Failures of each rule: kind, declaring entity, type or rule, rule
    /// label (or attribute), violations and evaluation errors.
    pub failures_by_rule: Vec<(RuleKind, String, String, u64, u64)>,
    /// Global rules not evaluated because of a limit of the run (the
    /// memory budget), with the reason; not failures of the file.
    pub not_evaluated: Vec<(String, String)>,
}

impl RuleReport {
    pub fn is_ok(&self) -> bool {
        self.violations == 0 && self.errors == 0
    }
}

/// Checks every rule of `ir` on the population of `file`: one pass in
/// file order, then the global rules.
pub fn check_rules<S: Population + ?Sized>(
    file: &S,
    ir: &SchemaIr,
    options: &RuleOptions,
) -> io::Result<RuleReport> {
    let mut model = Model::with_budget(file, ir, options.memory_budget.map(|b| b - b / 4));
    model.set_progress(options.progress.clone());
    let total = file.len() as u64;
    let report = |phase: RulePhase, done: u64, total: u64, detail: &str| {
        if let Some(p) = &options.progress {
            p.call(phase, done, total, detail);
        }
    };
    report(RulePhase::Instances, 0, total, "");
    let mut checker = Checker::new(&model, options, true);
    let mut io_err = None;
    let mut done = 0u64;
    file.for_each_instance(&mut |pos, inst| {
        if let Ok(inst) = inst {
            let id = inst.id;
            if let Ok(r) = model.insert(pos, inst) {
                checker.instance(pos, id, &r);
            }
        }
        done += 1;
        if done & 0xfff == 0 {
            report(RulePhase::Instances, done, total, "");
        }
        true
    })
    .unwrap_or_else(|e| io_err = Some(e));
    if let Some(e) = io_err {
        return Err(e);
    }
    report(RulePhase::Instances, done, total, "");
    checker.population_rules();
    let mut by_rule: Vec<_> = checker
        .by_rule
        .drain()
        .map(|((k, d, r), (v, e))| (k, d, r, v, e))
        .collect();
    by_rule.sort();
    checker.report.failures_by_rule = by_rule;
    if let Some(e) = checker.io_error.take() {
        return Err(e);
    }
    if checker.extents.iter().any(Stash::failed) || file.spill_failed() {
        return Err(io::Error::other(
            "reading the spilled instance index failed",
        ));
    }
    Ok(checker.report)
}

/// Checks the rules that concern one instance alone: WHERE rules, inverse
/// cardinalities and unique aggregate elements (UNIQUE and global rules
/// need the whole population).
pub fn check_instance<S: Population + ?Sized>(
    file: &S,
    ir: &SchemaIr,
    id: u64,
    options: &RuleOptions,
) -> RuleReport {
    let model = Model::with_budget(file, ir, options.memory_budget.map(|b| b - b / 4));
    let mut checker = Checker::new(&model, options, false);
    match (file.position(id), model.resolve(id)) {
        (Some(pos), Ok(r)) => checker.instance(pos, id, &r),
        (_, Err(e)) => checker.fail(RuleFailure {
            kind: RuleKind::Where,
            id: Some(id),
            declared_in: String::new(),
            rule: String::new(),
            attribute: None,
            outcome: Outcome::Error(e),
            detail: None,
        }),
        (None, Ok(_)) => {}
    }
    checker.report
}

struct Checker<'m, 'a, S: ?Sized> {
    interp: Interp<'m, 'a, S>,
    ir: &'a SchemaIr,
    options: &'m RuleOptions,
    report: RuleReport,
    /// Check UNIQUE and global rules (the whole population is visited).
    population: bool,
    /// Entities that have WHERE rules.
    entity_has_rules: Vec<bool>,
    /// Defined types that have WHERE rules, through their alias chain.
    type_has_rules: Vec<bool>,
    /// Defined types whose values may hold a value of such a type.
    type_needs_check: Vec<bool>,
    /// Defined types whose values may hold a `SET` or unique aggregate.
    type_has_unique_agg: Vec<bool>,
    /// Defined types whose values may hold a bound depending on values.
    type_has_expr_bound: Vec<bool>,
    /// Defined types whose values may hold any bound or width.
    type_has_bounds: Vec<bool>,
    /// Derived attributes of each entity whose values can be checked.
    derived_checks: Vec<Vec<usize>>,
    /// Inverse attributes of each entity whose cardinality can fail.
    inverse_checks: Vec<Vec<usize>>,
    /// Entities redeclaring each inverse attribute (entity, index).
    inverse_redeclared_by: FxMap<(EntityId, usize), Vec<EntityId>>,
    keys: RandomState,
    /// For each UNIQUE rule, its instances: a 32-bit hash of their values
    /// (high half) and their position (low half), 8 bytes each. Sorted at
    /// the end, equal hashes are compared value by value.
    unique: FxMap<(EntityId, usize), Stash<u64>>,
    /// For each entity in the FOR list of a global rule, its index in
    /// `extents`.
    extent_of: Vec<Option<usize>>,
    extents: Vec<Stash<u64>>,
    /// Bytes for the UNIQUE hashes of one rule, and for the extents.
    unique_budget: Option<usize>,
    extent_budget: Option<usize>,
    spill: Option<SpillFactory>,
    /// First error of the spill store.
    io_error: Option<io::Error>,
    /// Violations and errors of each rule.
    by_rule: FxMap<(RuleKind, String, String), (u64, u64)>,
}

impl<'m, 'a, S: Population + ?Sized> Checker<'m, 'a, S> {
    fn new(model: &'m Model<'a, S>, options: &'m RuleOptions, population: bool) -> Self {
        let ir = model.ir;
        let type_has_rules = (0..ir.types.len())
            .map(|t| {
                let mut cur = Some(t as TypeId);
                let mut depth = 0;
                while let Some(id) = cur {
                    let d = ir.defined_type(id);
                    if !d.where_rules.is_empty() {
                        return true;
                    }
                    cur = match &d.underlying {
                        Underlying::Alias {
                            ty: TypeRef::Defined { id, .. },
                            ..
                        } => Some(*id),
                        _ => None,
                    };
                    depth += 1;
                    if depth > 64 {
                        break;
                    }
                }
                false
            })
            .collect::<Vec<bool>>();
        // Types whose values may contain, at any depth, a value of a type
        // with rules.
        let type_needs_check = fixpoint(ir, type_has_rules.clone(), reaches);
        let type_has_unique_agg = fixpoint(ir, vec![false; ir.types.len()], |ty, marked| {
            unique_agg(ty, marked)
        });
        let type_has_expr_bound = fixpoint(ir, vec![false; ir.types.len()], expr_bound);
        let type_has_bounds = fixpoint(ir, vec![false; ir.types.len()], any_bound);
        let derived_checks = ir
            .entities
            .iter()
            .map(|e| {
                (0..e.derived.len())
                    .filter(|&k| {
                        let ty = &e.derived[k].ty;
                        reaches(ty, &type_needs_check)
                            || unique_agg(ty, &type_has_unique_agg)
                            || any_bound(ty, &type_has_bounds)
                    })
                    .collect()
            })
            .collect();
        let mut inverse_checks = vec![Vec::new(); ir.entities.len()];
        let mut inverse_redeclared_by: FxMap<(EntityId, usize), Vec<EntityId>> = FxMap::default();
        for e in &ir.entities {
            for (k, inv) in e.inverse.iter().enumerate() {
                let restrictive = match &inv.aggregate {
                    None => true,
                    Some(a) => {
                        !matches!(a.lower, Bound::Fixed(0)) || !matches!(a.upper, Bound::Unbounded)
                    }
                };
                if restrictive {
                    inverse_checks[e.id as usize].push(k);
                }
                if let Some(o) = &inv.redeclares {
                    let orig = ir.entity(o.entity);
                    if let Some(j) = orig
                        .inverse
                        .iter()
                        .position(|x| x.name.eq_ignore_ascii_case(&o.attribute))
                    {
                        inverse_redeclared_by
                            .entry((o.entity, j))
                            .or_default()
                            .push(e.id);
                    }
                }
            }
        }
        let interp = Interp::new(model);
        // An eighth of the budget for the UNIQUE hashes, an eighth for the
        // extents of global rules (the reverse index has the rest).
        let spill = model.file.options().spill.clone();
        let unique_rules: usize = ir.entities.iter().map(|e| e.unique.len()).sum();
        let unique_budget = options.memory_budget.map(|b| b / 8 / unique_rules.max(1));
        let extent_budget = options.memory_budget.map(|b| b / 8);
        let mut extent_of = vec![None; ir.entities.len()];
        let mut extents = Vec::new();
        if population {
            for r in &ir.rules {
                for name in &r.entities {
                    if let Some(e) = interp.entity_named(&name.name) {
                        if extent_of[e as usize].is_none() {
                            extent_of[e as usize] = Some(extents.len());
                            extents.push(Stash::new(extent_budget, spill.clone()));
                        }
                    }
                }
            }
        }
        Self {
            interp,
            ir,
            options,
            report: RuleReport {
                entity_instances: vec![0; ir.entities.len()],
                type_values: vec![0; ir.types.len()],
                ..RuleReport::default()
            },
            population,
            entity_has_rules: ir
                .entities
                .iter()
                .map(|e| !e.where_rules.is_empty())
                .collect(),
            type_has_rules,
            type_needs_check,
            type_has_unique_agg,
            type_has_expr_bound,
            type_has_bounds,
            derived_checks,
            inverse_checks,
            inverse_redeclared_by,
            keys: RandomState::new(),
            unique: FxMap::default(),
            extent_of,
            extents,
            unique_budget,
            extent_budget,
            spill,
            io_error: None,
            by_rule: FxMap::default(),
        }
    }

    fn fail(&mut self, f: RuleFailure) {
        let key = (f.kind, f.declared_in.clone(), f.rule.clone());
        let counts = self.by_rule.entry(key).or_default();
        match f.outcome {
            Outcome::Violated => {
                self.report.violations += 1;
                counts.0 += 1;
            }
            Outcome::Error(_) => {
                self.report.errors += 1;
                counts.1 += 1;
            }
        }
        if self.report.failures.len() < self.options.max_failures {
            self.report.failures.push(f);
        }
    }

    /// Starts one evaluation.
    fn start(&mut self, kind: RuleKind) {
        self.interp.start(self.options.fuel, self.options.stack);
        self.report.evaluations += 1;
        self.report.by_kind[kind.index()] += 1;
    }

    #[allow(clippy::too_many_arguments)]
    fn failure(
        &mut self,
        kind: RuleKind,
        id: Option<u64>,
        declared_in: &str,
        rule: String,
        attribute: Option<&str>,
        outcome: Outcome,
        detail: Option<String>,
    ) {
        self.fail(RuleFailure {
            kind,
            id,
            declared_in: declared_in.to_string(),
            rule,
            attribute: attribute.map(str::to_string),
            outcome,
            detail,
        });
    }

    fn instance(&mut self, pos: usize, id: u64, r: &Resolved) {
        self.report.instances += 1;
        for &e in r.all.iter() {
            self.report.entity_instances[e as usize] += 1;
        }
        let inst = Inst::File(id);
        let ir = self.ir;
        for &e in r.all.iter() {
            let ent = ir.entity(e);
            // Entity WHERE rules.
            if self.entity_has_rules[e as usize] {
                for (k, rule) in ent.where_rules.iter().enumerate() {
                    self.start(RuleKind::Where);
                    let mut env = Env::new(Some(Val::Inst(inst.clone())), Some(e));
                    let outcome = match self.interp.eval(&rule.expr, &mut env) {
                        Ok(v) => self.verdict(&v),
                        Err(err) => Some(Outcome::Error(err.0)),
                    };
                    if let Some(outcome) = outcome {
                        self.failure(
                            RuleKind::Where,
                            Some(id),
                            &ent.name,
                            label(rule.label.as_ref(), k),
                            None,
                            outcome,
                            None,
                        );
                    }
                }
            }
            // Inverse cardinalities, unless redeclared in this instance.
            for i in 0..self.inverse_checks[e as usize].len() {
                let k = self.inverse_checks[e as usize][i];
                let redeclared = self
                    .inverse_redeclared_by
                    .get(&(e, k))
                    .is_some_and(|by| by.iter().any(|t| r.all.binary_search(t).is_ok()));
                if !redeclared {
                    self.inverse(id, e, k);
                }
            }
            // UNIQUE rules.
            if self.population {
                for k in 0..ent.unique.len() {
                    self.unique(pos, id, e, k);
                }
                if let Some(x) = self.extent_of[e as usize] {
                    if let Err(err) = self.extents[x].push(id) {
                        self.io_error.get_or_insert(err);
                    }
                }
            }
        }
        // Type rules, unique aggregates and bounds depending on values in
        // explicit attribute values (fixed bounds are checked by the
        // Part 21 validator).
        for a in &r.attrs {
            let (oe, name, ty, _) = self.interp.m.slot_info(a.slot);
            let types = reaches(ty, &self.type_needs_check);
            let aggs = unique_agg(ty, &self.type_has_unique_agg);
            let exprs = expr_bound(ty, &self.type_has_expr_bound);
            if !types && !aggs && !exprs {
                continue;
            }
            let v = self.interp.m.value_of(a);
            if types {
                self.value(id, name, &v, 0);
            }
            if aggs {
                self.unique_elements(id, &ir.entity(oe).name, name, ty, &v, 0);
            }
            if exprs {
                let place = Place {
                    id,
                    entity: &ir.entity(oe).name,
                    attr: name,
                    inst: &inst,
                    scope: oe,
                    only_expr: true,
                };
                self.bounds(&place, ty, &v, 0);
            }
        }
        // Derived attribute values, as the instance computes them: the
        // nearest declaration wins.
        for &e in r.all.iter() {
            for i in 0..self.derived_checks[e as usize].len() {
                let k = self.derived_checks[e as usize][i];
                let ent = ir.entity(e);
                let d = &ent.derived[k];
                let overridden = r.all.iter().any(|&t| {
                    t != e
                        && self.interp.m.closure(t).contains(&e)
                        && ir
                            .entity(t)
                            .derived
                            .iter()
                            .any(|x| x.name.eq_ignore_ascii_case(&d.name))
                });
                if overridden {
                    continue;
                }
                self.start(RuleKind::Derived);
                let res = self.interp.derived_value(&inst, e, d);
                let v = match res {
                    Ok(v) => self.conform(v, &d.ty, 0),
                    Err(err) => {
                        self.failure(
                            RuleKind::Derived,
                            Some(id),
                            &ent.name,
                            d.name.clone(),
                            None,
                            Outcome::Error(err.0),
                            None,
                        );
                        continue;
                    }
                };
                if reaches(&d.ty, &self.type_needs_check) {
                    self.value(id, &d.name, &v, 0);
                }
                if unique_agg(&d.ty, &self.type_has_unique_agg) {
                    self.unique_elements(id, &ent.name, &d.name, &d.ty, &v, 0);
                }
                if any_bound(&d.ty, &self.type_has_bounds) {
                    let place = Place {
                        id,
                        entity: &ent.name,
                        attr: &d.name,
                        inst: &inst,
                        scope: e,
                        only_expr: false,
                    };
                    self.bounds(&place, &d.ty, &v, 0);
                }
            }
        }
    }

    /// A computed value given the representation of its declared type:
    /// defined types wrapped (for their rules), enumeration items typed,
    /// integers widened to REAL.
    fn conform(&self, v: Val, ty: &TypeRef, depth: u32) -> Val {
        if depth > 32 {
            return v;
        }
        match ty {
            TypeRef::Defined { id, .. } => match &self.ir.defined_type(*id).underlying {
                Underlying::Alias { ty: inner, .. } => match v {
                    Val::Indet => v,
                    Val::Defined(t, _) if t == *id => v,
                    v => Val::Defined(*id, Rc::new(self.conform(v, inner, depth + 1))),
                },
                Underlying::Enumeration { .. } => match v {
                    Val::Enum { ty: None, item } => Val::Enum {
                        ty: Some(*id),
                        item,
                    },
                    v => v,
                },
                Underlying::Select { .. } => v,
            },
            TypeRef::Aggregation(a) => match v {
                Val::Agg(agg) => {
                    let items = agg
                        .items
                        .iter()
                        .map(|i| self.conform(i.clone(), &a.element, depth + 1))
                        .collect();
                    Val::Agg(Rc::new(Agg {
                        kind: agg.kind,
                        bounds: agg.bounds,
                        items,
                    }))
                }
                v => v,
            },
            TypeRef::Real { .. } => match v {
                Val::Integer(i) => Val::Real(i as f64),
                v => v,
            },
            _ => v,
        }
    }

    /// Checks the sizes of the aggregates and the widths of the strings and
    /// binaries of a value of type `ty` against their bounds.
    fn bounds(&mut self, at: &Place<'_>, ty: &'a TypeRef, v: &Val, depth: u32) {
        if depth > 32 {
            return;
        }
        let only_expr = at.only_expr;
        let found: Result<Option<String>, String> = match (ty, v) {
            (TypeRef::Defined { id: t, .. }, Val::Defined(_, inner)) => {
                if let Underlying::Alias { ty: a, .. } = &self.ir.defined_type(*t).underlying {
                    self.bounds(at, a, inner, depth + 1);
                }
                return;
            }
            (TypeRef::Aggregation(a), Val::Agg(agg)) => {
                let agg = Rc::clone(agg);
                let mut found = Ok(None);
                if !only_expr || is_expr(&a.lower) || is_expr(&a.upper) {
                    self.start(RuleKind::Bounds);
                    found = (|| {
                        let lo = self.bound(&a.lower, at.inst, at.scope)?;
                        let hi = self.bound(&a.upper, at.inst, at.scope)?;
                        let n = agg.items.len() as i64;
                        let ok = if a.aggregation == ast::AggregationKind::Array {
                            match (lo, hi) {
                                (Some(l), Some(h)) => n == h - l + 1,
                                _ => true,
                            }
                        } else {
                            lo.is_none_or(|l| n >= l) && hi.is_none_or(|h| n <= h)
                        };
                        let show = |b: Option<i64>| b.map_or("?".to_string(), |b| b.to_string());
                        Ok((!ok)
                            .then(|| format!("{n} elements, expected [{}:{}]", show(lo), show(hi))))
                    })();
                }
                let elements = if only_expr {
                    expr_bound(&a.element, &self.type_has_expr_bound)
                } else {
                    any_bound(&a.element, &self.type_has_bounds)
                };
                if elements {
                    for i in &agg.items {
                        self.bounds(at, &a.element, i, depth + 1);
                    }
                }
                found
            }
            (
                TypeRef::String { width: Some(w) } | TypeRef::Binary { width: Some(w) },
                Val::String(_) | Val::Binary(_),
            ) if !only_expr || is_expr(&w.width) => {
                self.start(RuleKind::Bounds);
                let n = match v {
                    Val::String(s) => s.chars().count() as i64,
                    Val::Binary(b) => b.len() as i64,
                    _ => 0,
                };
                self.bound(&w.width, at.inst, at.scope).map(|width| {
                    let ok = width.is_none_or(|w2| if w.fixed { n == w2 } else { n <= w2 });
                    (!ok).then(|| {
                        let width = width.unwrap_or(0);
                        if w.fixed {
                            format!("width {n}, expected exactly {width}")
                        } else {
                            format!("width {n}, expected at most {width}")
                        }
                    })
                })
            }
            _ => return,
        };
        let (outcome, detail) = match found {
            Ok(None) => return,
            Ok(Some(d)) => (Outcome::Violated, Some(d)),
            Err(e) => (Outcome::Error(e), None),
        };
        self.failure(
            RuleKind::Bounds,
            Some(at.id),
            at.entity,
            at.attr.to_string(),
            None,
            outcome,
            detail,
        );
    }

    /// Checks the type rules of a value and of its elements.
    fn value(&mut self, id: u64, attr: &str, v: &Val, depth: u32) {
        if depth > 32 {
            return;
        }
        match v {
            Val::Defined(t, inner) => {
                if self.type_has_rules[*t as usize] {
                    self.type_rules(id, attr, *t, v);
                }
                if let Val::Defined(..) | Val::Agg(_) = &**inner {
                    self.value(id, attr, inner, depth + 1);
                }
            }
            Val::Enum { ty: Some(t), .. } => {
                if self.type_has_rules[*t as usize] {
                    self.type_rules(id, attr, *t, v);
                }
            }
            Val::Agg(a) => {
                let items = Rc::clone(a);
                for i in &items.items {
                    self.value(id, attr, i, depth + 1);
                }
            }
            _ => {}
        }
    }

    fn type_rules(&mut self, id: u64, attr: &str, t: TypeId, v: &Val) {
        let d = self.ir.defined_type(t);
        if !d.where_rules.is_empty() {
            self.report.type_values[t as usize] += 1;
        }
        for (k, rule) in d.where_rules.iter().enumerate() {
            self.start(RuleKind::Where);
            let mut env = Env::new(Some(v.clone()), None::<EntityId>);
            let outcome = match self.interp.eval(&rule.expr, &mut env) {
                Ok(r) => self.verdict(&r),
                Err(err) => Some(Outcome::Error(err.0)),
            };
            if let Some(outcome) = outcome {
                self.failure(
                    RuleKind::Where,
                    Some(id),
                    &d.name,
                    label(rule.label.as_ref(), k),
                    Some(attr),
                    outcome,
                    None,
                );
            }
        }
    }

    /// Equal elements in the `SET` and unique aggregates of a value of
    /// type `ty`, at any depth.
    fn unique_elements(
        &mut self,
        id: u64,
        entity: &str,
        attr: &str,
        ty: &TypeRef,
        v: &Val,
        depth: u32,
    ) {
        if depth > 32 {
            return;
        }
        match (ty, v) {
            (TypeRef::Defined { id: t, .. }, Val::Defined(_, inner)) => {
                if let Underlying::Alias { ty, .. } = &self.ir.defined_type(*t).underlying {
                    self.unique_elements(id, entity, attr, ty, inner, depth + 1);
                }
            }
            (TypeRef::Aggregation(a), Val::Agg(agg)) => {
                if a.unique || a.aggregation == ast::AggregationKind::Set {
                    self.start(RuleKind::AggregateUnique);
                    match self.duplicate(agg) {
                        Ok(None) => {}
                        Ok(Some((i, j))) => self.failure(
                            RuleKind::AggregateUnique,
                            Some(id),
                            entity,
                            attr.to_string(),
                            None,
                            Outcome::Violated,
                            Some(format!("elements {i} and {j} are the same")),
                        ),
                        Err(e) => self.failure(
                            RuleKind::AggregateUnique,
                            Some(id),
                            entity,
                            attr.to_string(),
                            None,
                            Outcome::Error(e.0),
                            None,
                        ),
                    }
                }
                if unique_agg(&a.element, &self.type_has_unique_agg) {
                    let agg = Rc::clone(agg);
                    for i in &agg.items {
                        self.unique_elements(id, entity, attr, &a.element, i, depth + 1);
                    }
                }
            }
            _ => {}
        }
    }

    /// Positions (from 1) of two instance-equal elements, if any.
    fn duplicate(&self, agg: &Agg) -> Result<Option<(usize, usize)>, crate::EvalError> {
        let items = &agg.items;
        let pair = |i: usize, j: usize| -> Result<bool, crate::EvalError> {
            Ok(self.interp.instance_eq(&items[i], &items[j], 0)? == Logical::True)
        };
        if items.len() <= 8 {
            for i in 0..items.len() {
                for j in i + 1..items.len() {
                    if pair(i, j)? {
                        return Ok(Some((i + 1, j + 1)));
                    }
                }
            }
            return Ok(None);
        }
        // Sort by hash, compare within runs of equal hashes.
        let mut order: Vec<(u64, usize)> = items
            .iter()
            .enumerate()
            .map(|(i, v)| (hash_val(v, &self.keys), i))
            .collect();
        order.sort_unstable();
        let mut start = 0;
        while start < order.len() {
            let mut end = start + 1;
            while end < order.len() && order[end].0 == order[start].0 {
                end += 1;
            }
            for x in start..end {
                for y in x + 1..end {
                    let (i, j) = (order[x].1.min(order[y].1), order[x].1.max(order[y].1));
                    if pair(i, j)? {
                        return Ok(Some((i + 1, j + 1)));
                    }
                }
            }
            start = end;
        }
        Ok(None)
    }

    /// Bound of an inverse aggregate (`None` for `?`).
    fn bound(&mut self, b: &'a Bound, inst: &Inst, e: EntityId) -> Result<Option<i64>, String> {
        match b {
            Bound::Fixed(n) => Ok(Some(*n)),
            Bound::Unbounded => Ok(None),
            Bound::Expr(x) => {
                let mut env = Env::new(Some(Val::Inst(inst.clone())), Some(e));
                match self.interp.eval(x, &mut env).map_err(|e| e.0)?.base() {
                    Val::Integer(n) => Ok(Some(*n)),
                    Val::Indet => Ok(None),
                    o => Err(format!("bound is {}, not an INTEGER", o.kind_name())),
                }
            }
        }
    }

    fn inverse(&mut self, id: u64, e: EntityId, k: usize) {
        let ir = self.ir;
        let inv = &ir.entity(e).inverse[k];
        let inst = Inst::File(id);
        self.start(RuleKind::Inverse);
        let checked = (|| -> Result<Option<String>, String> {
            let v = self
                .interp
                .attribute_a(&inst, Some(e), &inv.name)
                .map_err(|e| e.0)?;
            let n = match v.base() {
                Val::Indet => 0,
                Val::Agg(a) => a.items.len() as i64,
                _ => 1,
            };
            let (lo, hi) = match &inv.aggregate {
                None => (Some(1), Some(1)),
                Some(a) => (
                    self.bound(&a.lower, &inst, e)?,
                    self.bound(&a.upper, &inst, e)?,
                ),
            };
            let lo = lo.unwrap_or(0);
            if n < lo || hi.is_some_and(|h| n > h) {
                let expected = match (&inv.aggregate, hi) {
                    (None, _) => "exactly 1".to_string(),
                    (Some(_), Some(h)) => format!("[{lo}:{h}]"),
                    (Some(_), None) => format!("[{lo}:?]"),
                };
                let what = if n == 1 { "instance" } else { "instances" };
                return Ok(Some(format!(
                    "referenced by {n} {what} of {}.{}, expected {expected}",
                    inv.entity.name, inv.for_attribute
                )));
            }
            Ok(None)
        })();
        let (outcome, detail) = match checked {
            Ok(None) => return,
            Ok(Some(d)) => (Outcome::Violated, Some(d)),
            Err(err) => (Outcome::Error(err), None),
        };
        self.failure(
            RuleKind::Inverse,
            Some(id),
            &ir.entity(e).name,
            inv.name.clone(),
            None,
            outcome,
            detail,
        );
    }

    /// Values of the attributes of a UNIQUE rule (`None` if one is
    /// indeterminate: the rule is then not applied).
    fn unique_values(
        &self,
        id: u64,
        e: EntityId,
        rule: &'a ast::UniqueRule,
    ) -> Result<Option<Vec<Val>>, crate::EvalError> {
        let inst = Inst::File(id);
        let mut out = Vec::with_capacity(rule.attributes.len());
        for a in &rule.attributes {
            let scope = match &a.entity {
                Some(q) => self.interp.entity_named(&q.name).unwrap_or(e),
                None => e,
            };
            let v = self
                .interp
                .attribute_a(&inst, Some(scope), &a.attribute.name)?;
            if v.is_indet() {
                return Ok(None);
            }
            out.push(v);
        }
        Ok(Some(out))
    }

    fn unique(&mut self, pos: usize, id: u64, e: EntityId, k: usize) {
        let ir = self.ir;
        let ent = ir.entity(e);
        let rule = &ent.unique[k];
        self.start(RuleKind::Unique);
        let values = match self.unique_values(id, e, rule) {
            Ok(Some(v)) => v,
            Ok(None) => {
                self.report.unknown += 1;
                return;
            }
            Err(err) => {
                return self.failure(
                    RuleKind::Unique,
                    Some(id),
                    &ent.name,
                    label(rule.label.as_ref(), k),
                    None,
                    Outcome::Error(err.0),
                    None,
                );
            }
        };
        let Ok(pos) = u32::try_from(pos) else {
            return;
        };
        let h = unique_hash(&values, &self.keys);
        let (budget, spill) = (self.unique_budget, &self.spill);
        let pushed = self
            .unique
            .entry((e, k))
            .or_insert_with(|| Stash::new(budget, spill.clone()))
            .push((h << 32) | u64::from(pos));
        if let Err(err) = pushed {
            self.io_error.get_or_insert(err);
        }
    }

    /// Compares the instances of each UNIQUE rule whose values hash
    /// equally; each instance equal to an earlier one is a violation.
    fn unique_duplicates(&mut self) {
        let ir = self.ir;
        let mut tables: Vec<((EntityId, usize), Stash<u64>)> = self.unique.drain().collect();
        tables.sort_unstable_by_key(|t| t.0);
        let total: u64 = tables.iter().map(|t| t.1.len() as u64).sum();
        let mut done = 0u64;
        let progress = self.options.progress.clone();
        let report = |done: u64, detail: &str| {
            if let Some(p) = &progress {
                p.call(RulePhase::Unique, done, total, detail);
            }
        };
        report(0, "");
        for ((e, k), entries) in tables {
            let ent = ir.entity(e);
            let rule = &ent.unique[k];
            let detail = format!("{}.{}", ent.name, label(rule.label.as_ref(), k));
            report(done, &format!("sorting the hashes of {detail}"));
            let size = entries.len() as u64;
            // Sorted within the budget of all UNIQUE hashes.
            let budget = self.options.memory_budget.map(|b| b / 8);
            let entries = match entries.sorted(budget, self.spill.clone()) {
                Ok(entries) => entries,
                Err(err) => {
                    self.io_error.get_or_insert(err);
                    return;
                }
            };
            let mut start = 0;
            let mut next = 0;
            while start < entries.len() {
                if start >= next {
                    next = start + 4096;
                    report(
                        done + start as u64,
                        &format!("comparing equal hashes of {detail}"),
                    );
                }
                let mut end = start + 1;
                while end < entries.len() && entries.get(end) >> 32 == entries.get(start) >> 32 {
                    end += 1;
                }
                if end - start > 1 {
                    // Distinct values met so far in this run (by id).
                    let mut reps: Vec<(u64, Vec<Val>)> = Vec::new();
                    for x in (start..end).map(|i| entries.get(i)) {
                        let id = self.interp.m.file.id((x & 0xffff_ffff) as usize);
                        self.interp.start(self.options.fuel, self.options.stack);
                        let found = (|| -> Result<Seen, crate::EvalError> {
                            let Some(mine) = self.unique_values(id, e, rule)? else {
                                return Ok(Seen::Indeterminate);
                            };
                            'reps: for (other, theirs) in &reps {
                                for (a, b) in mine.iter().zip(theirs) {
                                    if self.interp.instance_eq(a, b, 0)? != Logical::True {
                                        continue 'reps;
                                    }
                                }
                                return Ok(Seen::Same(*other));
                            }
                            Ok(Seen::New(mine))
                        })();
                        match found {
                            Ok(Seen::Indeterminate) => {}
                            Ok(Seen::New(mine)) => reps.push((id, mine)),
                            Ok(Seen::Same(other)) => self.failure(
                                RuleKind::Unique,
                                Some(id),
                                &ent.name,
                                label(rule.label.as_ref(), k),
                                None,
                                Outcome::Violated,
                                Some(format!("same values as #{other}")),
                            ),
                            Err(err) => self.failure(
                                RuleKind::Unique,
                                Some(id),
                                &ent.name,
                                label(rule.label.as_ref(), k),
                                None,
                                Outcome::Error(err.0),
                                None,
                            ),
                        }
                    }
                }
                start = end;
            }
            done += size;
        }
        report(total, "");
    }

    /// Global rules and UNIQUE rules, once the population is known.
    fn population_rules(&mut self) {
        self.unique_duplicates();
        self.global_rules();
    }

    fn global_rules(&mut self) {
        let ir = self.ir;
        let total = ir.rules.len() as u64;
        let progress = self.options.progress.clone();
        let report = |done: usize, detail: &str| {
            if let Some(p) = &progress {
                p.call(RulePhase::Global, done as u64, total, detail);
            }
        };
        for (n, rule) in ir.rules.iter().enumerate() {
            report(n, &rule.name.name);
            // The extents are aggregates in memory while the rule runs: within
            // a budget, a rule whose extents do not fit is not evaluated.
            let lists: Vec<Option<&Stash<u64>>> = rule
                .entities
                .iter()
                .map(|name| {
                    self.interp
                        .entity_named(&name.name)
                        .and_then(|e| self.extent_of[e as usize])
                        .map(|x| &self.extents[x])
                })
                .collect();
            let size: u64 = lists.iter().flatten().map(|l| l.len() as u64).sum();
            let need = size.saturating_mul(std::mem::size_of::<Val>() as u64 * 2);
            if let Some(b) = self.extent_budget.filter(|&b| need > b as u64) {
                // A limit of this run, not a problem of the file.
                self.report.not_evaluated.push((
                    rule.name.name.clone(),
                    format!(
                        "its extents ({size} instances) do not fit in the memory budget ({} KiB)",
                        b >> 10
                    ),
                ));
                continue;
            }
            let extents: Vec<Val> = lists
                .iter()
                .map(|l| {
                    let items = match l {
                        Some(l) => (0..l.len())
                            .map(|i| Val::Inst(Inst::File(l.get(i))))
                            .collect(),
                        None => Vec::new(),
                    };
                    Val::Agg(Rc::new(Agg::new(AggKind::Set, items)))
                })
                .collect();
            // The work of a global rule grows with its population.
            let fuel = self.options.fuel.saturating_add(size.saturating_mul(1000));
            self.interp.start(fuel, self.options.stack);
            let mut env = match self.interp.run_rule(rule, extents) {
                Ok(env) => env,
                Err(err) => {
                    self.report.evaluations += 1;
                    self.report.by_kind[RuleKind::Global.index()] += 1;
                    self.failure(
                        RuleKind::Global,
                        None,
                        &rule.name.name,
                        "body".into(),
                        None,
                        Outcome::Error(err.0),
                        None,
                    );
                    continue;
                }
            };
            for (k, w) in rule.where_rules.iter().enumerate() {
                self.report.evaluations += 1;
                self.report.by_kind[RuleKind::Global.index()] += 1;
                let outcome = match self.interp.eval(&w.expr, &mut env) {
                    Ok(v) => self.verdict(&v),
                    Err(err) => Some(Outcome::Error(err.0)),
                };
                if let Some(outcome) = outcome {
                    self.failure(
                        RuleKind::Global,
                        None,
                        &rule.name.name,
                        label(w.label.as_ref(), k),
                        None,
                        outcome,
                        None,
                    );
                }
            }
        }
        report(ir.rules.len(), "");
    }
}

/// Where a value checked against its bounds comes from.
struct Place<'p> {
    id: u64,
    /// Entity declaring the attribute.
    entity: &'p str,
    attr: &'p str,
    inst: &'p Inst,
    /// Entity in which bound expressions are evaluated (SELF).
    scope: EntityId,
    /// Only bounds that depend on values (the others are checked when the
    /// file is validated).
    only_expr: bool,
}

/// An instance compared with the earlier ones of a UNIQUE rule.
enum Seen {
    /// One of its values is indeterminate.
    Indeterminate,
    /// Its values are new.
    New(Vec<Val>),
    /// Same values as this instance.
    Same(u64),
}

/// A 32-bit hash of the values of a UNIQUE rule.
fn unique_hash(values: &[Val], keys: &RandomState) -> u64 {
    let mut h: u64 = 0;
    for v in values {
        h = h.rotate_left(23) ^ hash_val(v, keys);
    }
    (h ^ (h >> 32)) & 0xffff_ffff
}

/// Marks the defined types for which `test` holds on their underlying
/// type (alias or select leaves), starting from `marked`, until stable.
fn fixpoint(
    ir: &SchemaIr,
    mut marked: Vec<bool>,
    test: impl Fn(&TypeRef, &[bool]) -> bool,
) -> Vec<bool> {
    loop {
        let mut changed = false;
        for t in &ir.types {
            if marked[t.id as usize] {
                continue;
            }
            let needs = match &t.underlying {
                Underlying::Alias { ty, .. } => test(ty, &marked),
                Underlying::Select { leaves, .. } => leaves.iter().any(|l| test(l, &marked)),
                Underlying::Enumeration { .. } => false,
            };
            if needs {
                marked[t.id as usize] = true;
                changed = true;
            }
        }
        if !changed {
            return marked;
        }
    }
}

/// Whether values of `ty` may hold a value of a type marked in `marked`.
fn reaches(ty: &TypeRef, marked: &[bool]) -> bool {
    match ty {
        TypeRef::Defined { id, .. } => marked[*id as usize],
        TypeRef::Aggregation(a) => reaches(&a.element, marked),
        TypeRef::Aggregate { of, .. } => reaches(of, marked),
        TypeRef::Generic { .. } => true,
        _ => false,
    }
}

/// Whether values of `ty` may hold a `SET` or `... OF UNIQUE` aggregate.
fn unique_agg(ty: &TypeRef, marked: &[bool]) -> bool {
    match ty {
        TypeRef::Defined { id, .. } => marked[*id as usize],
        TypeRef::Aggregation(a) => {
            a.unique || a.aggregation == ast::AggregationKind::Set || unique_agg(&a.element, marked)
        }
        _ => false,
    }
}

fn is_expr(b: &Bound) -> bool {
    matches!(b, Bound::Expr(_))
}

/// Whether values of `ty` may hold a bound or width depending on values.
fn expr_bound(ty: &TypeRef, marked: &[bool]) -> bool {
    match ty {
        TypeRef::Defined { id, .. } => marked[*id as usize],
        TypeRef::Aggregation(a) => {
            is_expr(&a.lower) || is_expr(&a.upper) || expr_bound(&a.element, marked)
        }
        TypeRef::String { width: Some(w) } | TypeRef::Binary { width: Some(w) } => {
            is_expr(&w.width)
        }
        _ => false,
    }
}

/// Whether values of `ty` may hold a bound or width that can fail.
fn any_bound(ty: &TypeRef, marked: &[bool]) -> bool {
    match ty {
        TypeRef::Defined { id, .. } => marked[*id as usize],
        TypeRef::Aggregation(a) => {
            let open = matches!(a.lower, Bound::Fixed(0) | Bound::Unbounded)
                && matches!(a.upper, Bound::Unbounded)
                && a.aggregation != ast::AggregationKind::Array;
            !open || any_bound(&a.element, marked)
        }
        TypeRef::String { width: Some(_) } | TypeRef::Binary { width: Some(_) } => true,
        _ => false,
    }
}

fn label(l: Option<&ast::Ident>, k: usize) -> String {
    match l {
        Some(l) => l.name.clone(),
        None => format!("#{}", k + 1),
    }
}

impl<S: ?Sized> Checker<'_, '_, S> {
    /// `None` when the rule holds (TRUE or UNKNOWN).
    fn verdict(&mut self, v: &Val) -> Option<Outcome> {
        match v.base() {
            Val::Logical(Logical::False) => Some(Outcome::Violated),
            Val::Logical(Logical::True) => None,
            Val::Logical(Logical::Unknown) | Val::Indet => {
                self.report.unknown += 1;
                None
            }
            o => Some(Outcome::Error(format!(
                "the rule gives {}, not a LOGICAL",
                o.kind_name()
            ))),
        }
    }
}
