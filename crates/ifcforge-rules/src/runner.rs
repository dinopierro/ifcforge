// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Runs a feature on a model, with the semantics of the validation
//! service (`validation_handling.py` of the rules):
//!
//! - `Given` steps set the instances the next steps work on. A step
//!   without an instance argument selects (`An .IfcWall.`); a step with one
//!   is applied to every value of the current instances, which may be
//!   nested tuples, keeping their shape (`None` where a value is filtered
//!   out), and pushes a new layer, so that later steps can look back at
//!   the values each one came from.
//! - `Then` steps check the values and give an error (a warning for
//!   industry practices) for each failing one. A scenario stops at the
//!   first `Then` step with errors.
//! - A rule is *activated* when a `Then` step runs on at least one value;
//!   a rule with no activation is not applicable to the model.

use crate::gherkin::{Feature, Step, StepKind};
use crate::ifc::Ifc;
use crate::pattern::Args;
use crate::steps::{Res, Sev, StepDef};
use crate::val::Val;

/// The severity of an outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// A `Then` step ran on at least one value: the rule applies.
    Executed,
    Warning,
    Error,
}

/// One result of a rule.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub severity: Severity,
    pub scenario: String,
    pub step: String,
    /// The instance the outcome is about.
    pub instance: Option<u64>,
    pub expected: Option<String>,
    pub observed: Option<String>,
}

/// The result of one rule on a model.
#[derive(Debug, Clone)]
pub struct RuleResult {
    /// `ALB001`.
    pub code: String,
    /// The name of the feature, `ALB001 - Alignment layout`.
    pub name: String,
    pub version: Option<u32>,
    /// The outcomes kept: the executed steps, and the first errors and
    /// warnings (all of them unless the rule was run keeping fewer).
    pub outcomes: Vec<Outcome>,
    /// Errors and warnings found beyond those kept.
    pub more_errors: u64,
    pub more_warnings: u64,
    /// Steps that could not be run: a step no implementation matches, or
    /// one that failed on the data. The rule may then be incomplete.
    pub problems: Vec<String>,
    /// Where the rule was run otherwise than the reference implementation
    /// (table rows it cannot read, read here once repaired).
    pub deviations: Vec<String>,
}

impl RuleResult {
    pub fn activated(&self) -> bool {
        self.outcomes
            .iter()
            .any(|o| o.severity == Severity::Executed)
    }

    pub fn errors(&self) -> impl Iterator<Item = &Outcome> {
        self.outcomes
            .iter()
            .filter(|o| o.severity >= Severity::Warning)
    }

    /// Errors and warnings found, kept or not.
    pub fn failures(&self) -> u64 {
        self.errors().count() as u64 + self.more_errors + self.more_warnings
    }

    /// Keeps an outcome, or only counts it beyond `keep` failures.
    fn push(&mut self, o: Outcome, keep: usize, kept: &mut usize) {
        match o.severity {
            Severity::Executed => self.outcomes.push(o),
            _ if *kept < keep => {
                *kept += 1;
                self.outcomes.push(o);
            }
            Severity::Error => self.more_errors += 1,
            Severity::Warning => self.more_warnings += 1,
        }
    }
}

pub(crate) struct Layer {
    pub instances: Option<Val>,
    /// The name the step that made the layer stores it under
    /// (`[stored as 'name']`).
    pub stored: Option<String>,
}

/// The state shared by the steps of a scenario.
pub struct Ctx<'a, 'm> {
    pub ifc: &'a Ifc<'m>,
    pub tags: Vec<String>,
    pub step: &'a Step,
    pub applicable: bool,
    pub(crate) layers: Vec<Layer>,
    /// For full stack steps: the value each layer gave, from the first.
    pub path: Vec<Val>,
    /// For full stack steps: the indices of the value in the instances.
    pub npath: Vec<usize>,
    /// The instances a traversal from the roots reached.
    pub visited: Option<Visited>,
    /// What a selecting step selected, when it gives it directly rather
    /// than as results (a million instances take less so).
    pub selected: Option<Vec<Val>>,
    /// The steps of the scenario, for steps that look at the one before.
    pub steps: &'a [Step],
}

impl Ctx<'_, '_> {
    /// The current instances (`context.instances`).
    pub fn instances(&self) -> Option<&Val> {
        self.layers.iter().rev().find_map(|l| l.instances.as_ref())
    }

    /// The instances of every layer, from the first, without empty ones
    /// (`get_stack_tree()[::-1]`).
    pub fn stack_tree(&self) -> Vec<Val> {
        self.layers
            .iter()
            .filter_map(|l| l.instances.clone())
            .filter(Val::truthy)
            .collect()
    }

    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t.eq_ignore_ascii_case(tag))
    }

    /// The value stored under `name` by an earlier step
    /// (`[stored as 'name']`), at the indices of the current value.
    pub fn stored(&self, name: &str) -> Option<Val> {
        let layer = self
            .layers
            .iter()
            .rev()
            .find(|l| l.stored.as_deref() == Some(name))?;
        let mut v = layer.instances.clone()?;
        for &i in &self.npath {
            match v {
                Val::List(ref items) if i < items.len() => {
                    let next = items[i].clone();
                    v = next;
                }
                _ => break,
            }
        }
        Some(v)
    }

    /// The text of the step before this one in its scenario.
    pub fn previous_step(&self) -> Option<&str> {
        let i = self
            .steps
            .iter()
            .position(|s| s.text.eq_ignore_ascii_case(&self.step.text))?;
        (i > 0).then(|| self.steps[i - 1].text.as_str())
    }
}

/// `at depth N` at the end of a step.
fn depth_of(text: &str) -> Option<usize> {
    let t = text.trim_end();
    let i = t.rfind("at depth ")?;
    t[i + 9..]
        .trim()
        .parse()
        .ok()
        .filter(|_| t[i + 9..].trim().chars().all(|c| c.is_ascii_digit()))
}

enum StepEnd {
    Continue,
    /// The scenario stops (errors, or a step that could not run).
    Stop,
}

/// Runs a rule, keeping its first `keep` errors and warnings (the others
/// are counted: a rule may fail on each of a million instances).
pub(crate) fn run_feature(
    ifc: &Ifc<'_>,
    feature: &Feature,
    registry: &[StepDef],
    keep: usize,
) -> RuleResult {
    let mut result = RuleResult {
        code: feature.code().to_string(),
        name: feature.name.clone(),
        version: feature.version(),
        outcomes: Vec::new(),
        more_errors: 0,
        more_warnings: 0,
        problems: Vec::new(),
        deviations: Vec::new(),
    };
    crate::steps::psets::take_repaired();
    let mut kept = 0;
    for scenario in &feature.scenarios {
        let steps: Vec<Step> = feature
            .background
            .iter()
            .chain(scenario.steps.iter())
            .cloned()
            .collect();
        let mut tags = feature.tags.clone();
        tags.extend(scenario.tags.iter().cloned());
        let mut visited = None;
        let mut applicable = true;
        let mut layers = vec![Layer {
            instances: None,
            stored: None,
        }];
        for step in &steps {
            let Some((def, args)) = registry.iter().find_map(|d| {
                d.patterns
                    .iter()
                    .find_map(|p| p.matches(&step.text))
                    .map(|a| (d, a))
            }) else {
                result
                    .problems
                    .push(format!("no implementation of the step '{}'", step.text));
                break;
            };
            if !applicable {
                continue;
            }
            let mut ctx = Ctx {
                ifc,
                tags: tags.clone(),
                step,
                applicable,
                layers: std::mem::take(&mut layers),
                path: Vec::new(),
                npath: Vec::new(),
                visited: visited.take(),
                selected: None,
                steps: &steps,
            };
            let end = match step.kind {
                StepKind::Given | StepKind::When => given(&mut ctx, def, &args),
                StepKind::Then => then(
                    &mut ctx,
                    def,
                    &args,
                    &scenario.name,
                    &mut result,
                    (keep, &mut kept),
                ),
            };
            applicable = ctx.applicable;
            layers = ctx.layers;
            visited = ctx.visited;
            match end {
                Ok(StepEnd::Continue) => {}
                Ok(StepEnd::Stop) => break,
                Err(e) => {
                    result.problems.push(format!("{}: {e}", step.text));
                    break;
                }
            }
        }
    }
    let subtypes = crate::steps::relations::take_group_subtypes();
    if !subtypes.is_empty() {
        result.deviations.push(format!(
            "groups of subtypes of IfcGroup were checked, which the reference implementation fails on (KeyError) and leaves unchecked (buildingSMART/ifc-gherkin-rules#570): {}",
            subtypes.join(", ")
        ));
    }
    let repaired = crate::steps::psets::take_repaired();
    if !repaired.is_empty() {
        result.deviations.push(format!(
            "{} rows of the property set definitions are not readable by the reference implementation and were read repaired: {}",
            repaired.len(),
            repaired.join(", ")
        ));
    }
    result
}

fn first_passed(results: Vec<Res>) -> Val {
    results
        .into_iter()
        .find(|r| r.sev == Sev::Passed)
        .map(|r| r.inst)
        .unwrap_or(Val::None)
}

fn given(ctx: &mut Ctx<'_, '_>, def: &StepDef, args: &Args) -> Result<StepEnd, String> {
    if !def.inst {
        let results = (def.f)(ctx, None, args)?;
        if def.selects {
            let insts: Vec<Val> = match ctx.selected.take() {
                Some(v) => v,
                None => results
                    .into_iter()
                    .filter(|r| r.sev == Sev::Passed)
                    .map(|r| r.inst)
                    .collect(),
            };
            set_instances(ctx, Val::list(insts));
        }
        return Ok(StepEnd::Continue);
    }
    let depth = depth_of(&ctx.step.text);
    let current = ctx.instances().cloned().unwrap_or(Val::None);
    ctx.layers.push(Layer {
        instances: None,
        stored: stored_name(&ctx.step.text),
    });
    let mut path = Vec::new();
    let new = map_given(ctx, def, args, &current, depth, 0, &mut path)?;
    ctx.layers.last_mut().unwrap().instances = Some(new);
    Ok(StepEnd::Continue)
}

/// The name in `[stored as 'name']` of a step text.
fn stored_name(text: &str) -> Option<String> {
    let rest = &text[text.find("[stored as '")? + "[stored as '".len()..];
    Some(rest[..rest.find('\'')?].to_string())
}

fn set_instances(ctx: &mut Ctx<'_, '_>, v: Val) {
    ctx.layers.last_mut().unwrap().instances = Some(v);
}

/// The value at `path` in each layer, from the first.
fn value_path(ctx: &Ctx<'_, '_>, path: &[usize]) -> Vec<Val> {
    let mut out = Vec::new();
    // Every layer but the one being built.
    let tree: Vec<Val> = ctx.stack_tree();
    for layer in tree {
        let mut v = layer;
        for &i in path {
            match v {
                Val::List(ref items) if i < items.len() => {
                    let next = items[i].clone();
                    v = next;
                }
                _ => break,
            }
        }
        out.push(v);
    }
    out
}

fn map_given(
    ctx: &mut Ctx<'_, '_>,
    def: &StepDef,
    args: &Args,
    values: &Val,
    depth: Option<usize>,
    current: usize,
    path: &mut Vec<usize>,
) -> Result<Val, String> {
    if values.is_none() {
        return Ok(Val::None);
    }
    if depth == Some(current) || (depth.is_none() && !values.is_list()) {
        if def.full_stack {
            ctx.path = value_path(ctx, path);
            ctx.npath = path.clone();
        }
        let r = (def.f)(ctx, Some(values), args)?;
        return Ok(first_passed(r));
    }
    // The list is shared, not copied: it may hold a million instances.
    let items = match values {
        Val::List(items) => items.clone(),
        _ => std::rc::Rc::new(Vec::new()),
    };
    let mut out = Vec::with_capacity(items.len());
    for (i, v) in items.iter().enumerate() {
        path.push(i);
        let r = map_given(ctx, def, args, v, depth, current + 1, path);
        path.pop();
        out.push(r?);
    }
    Ok(Val::list(out))
}

fn then(
    ctx: &mut Ctx<'_, '_>,
    def: &StepDef,
    args: &Args,
    scenario: &str,
    result: &mut RuleResult,
    (keep, kept): (usize, &mut usize),
) -> Result<StepEnd, String> {
    let instances = match ctx.instances() {
        Some(v) if v.truthy() => v.clone(),
        _ => match args.get("entity") {
            Some(e) => Val::list(
                ctx.ifc
                    .by_type(e, true)
                    .into_iter()
                    .map(Val::Inst)
                    .collect(),
            ),
            None => Val::empty(),
        },
    };
    let tree = ctx.stack_tree();
    let activation = tree.first().cloned().unwrap_or_else(|| instances.clone());
    let activated = if instances.truthy() {
        instances.any_leaf(Val::truthy)
    } else {
        ctx.applicable
    };
    if activated && !ctx.has_tag("no-activation") {
        result.push(
            Outcome {
                severity: Severity::Executed,
                scenario: scenario.to_string(),
                step: ctx.step.text.clone(),
                instance: None,
                expected: None,
                observed: None,
            },
            keep,
            kept,
        );
    }
    let severity = if ctx.has_tag("industry-practice") {
        Severity::Warning
    } else {
        Severity::Error
    };
    let before = result.failures();
    let depth = depth_of(&ctx.step.text);
    let mut emit =
        |ctx: &mut Ctx<'_, '_>, inst: &Val, path: Option<&[usize]>| -> Result<(), String> {
            if inst.is_none() {
                return Ok(());
            }
            if def.full_stack {
                let p = path.unwrap_or(&[]);
                ctx.path = value_path(ctx, p);
                ctx.npath = p.to_vec();
            }
            let results = (def.f)(ctx, Some(inst), args)?;
            let shown = match path.and_then(|p| p.first()) {
                Some(&top) => match activation.as_list().and_then(|a| a.get(top)) {
                    Some(a) if !a.is_none() => a.clone(),
                    _ => inst.clone(),
                },
                None => inst.clone(),
            };
            let display_inst = ctx
                .step
                .text
                .to_lowercase()
                .contains("and display entity instance");
            for r in results.into_iter().filter(|r| r.sev == Sev::Error) {
                let target = if display_inst { inst } else { &shown };
                result.push(
                    Outcome {
                        severity,
                        scenario: scenario.to_string(),
                        step: ctx.step.text.clone(),
                        instance: target.as_inst().or_else(|| r.inst.as_inst()),
                        expected: r.expected,
                        observed: r.observed,
                    },
                    keep,
                    kept,
                );
            }
            Ok(())
        };
    if def.global {
        emit(ctx, &Val::list(vec![instances]), None)?;
    } else {
        map_then(ctx, &instances, depth, 0, &mut Vec::new(), &mut emit)?;
    }
    if result.failures() > before {
        Ok(StepEnd::Stop)
    } else {
        Ok(StepEnd::Continue)
    }
}

type Emit<'e, 'a, 'm> =
    dyn FnMut(&mut Ctx<'a, 'm>, &Val, Option<&[usize]>) -> Result<(), String> + 'e;

fn map_then<'a, 'm>(
    ctx: &mut Ctx<'a, 'm>,
    items: &Val,
    depth: Option<usize>,
    current: usize,
    path: &mut Vec<usize>,
    emit: &mut Emit<'_, 'a, 'm>,
) -> Result<(), String> {
    if (depth.is_none() && !items.is_list()) || depth == Some(current) {
        return emit(ctx, items, Some(path));
    }
    if depth.is_none() || depth.is_some_and(|d| d > current) {
        if let Val::List(list) = items {
            // Shared, not copied: it may hold a million instances.
            let list = list.clone();
            for (i, v) in list.iter().enumerate() {
                path.push(i);
                let r = map_then(ctx, v, depth, current + 1, path, emit);
                path.pop();
                r?;
            }
        }
        return Ok(());
    }
    emit(ctx, items, None)
}

/// Instances reached, by position in the file: one bit each.
pub struct Visited {
    bits: Vec<u64>,
}

impl Visited {
    pub fn new(n: usize) -> Self {
        Visited {
            bits: vec![0; n.div_ceil(64)],
        }
    }

    /// Marks position `p`; false when it was marked already (or is out of
    /// range).
    pub fn insert(&mut self, p: usize) -> bool {
        let Some(w) = self.bits.get_mut(p / 64) else {
            return false;
        };
        let m = 1u64 << (p % 64);
        let new = *w & m == 0;
        *w |= m;
        new
    }

    pub fn contains(&self, p: usize) -> bool {
        self.bits
            .get(p / 64)
            .is_some_and(|w| w & (1u64 << (p % 64)) != 0)
    }
}
