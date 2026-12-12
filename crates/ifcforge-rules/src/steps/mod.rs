// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The steps of the rules. Each one is written after the step of the same
//! text in the Python implementation of the validation service, and they
//! are registered in the same order, because the first step whose pattern
//! matches a text is the one that runs.

mod alignment;
mod attributes;
mod crs;
mod entities;
mod existence;
pub(crate) mod psets;
pub(crate) mod relations;
pub(crate) mod topology;
mod values;

use crate::pattern::{Args, Pattern};
use crate::runner::Ctx;
use crate::val::Val;

/// The result of a step for one value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sev {
    /// The value passes, or is the value the step gives (`Given`).
    Passed,
    Error,
}

#[derive(Debug, Clone)]
pub struct Res {
    pub sev: Sev,
    pub inst: Val,
    pub expected: Option<String>,
    pub observed: Option<String>,
}

pub(crate) type StepResult = Result<Vec<Res>, String>;
pub(crate) type StepFn = fn(&mut Ctx<'_, '_>, Option<&Val>, &Args) -> StepResult;

pub(crate) struct StepDef {
    pub patterns: Vec<Pattern>,
    /// The step is applied to each current value (it takes `inst`).
    pub inst: bool,
    /// A `Given` step without `inst` that yields the new instances.
    pub selects: bool,
    /// Applied once to all the values (`@global_rule`).
    pub global: bool,
    /// Receives the values of every layer (`@full_stack_rule`).
    pub full_stack: bool,
    pub f: StepFn,
}

/// Builds the definitions of a module.
pub(crate) struct Defs(pub Vec<StepDef>);

impl Defs {
    fn add(&mut self, patterns: &[&'static str], f: StepFn) -> &mut StepDef {
        // Stacked decorators register from the bottom: the last pattern
        // written first.
        self.0.push(StepDef {
            patterns: patterns.iter().rev().map(|p| Pattern::new(p)).collect(),
            inst: true,
            selects: false,
            global: false,
            full_stack: false,
            f,
        });
        self.0.last_mut().unwrap()
    }

    /// A step applied to each value.
    pub fn each(&mut self, patterns: &[&'static str], f: StepFn) {
        self.add(patterns, f);
    }

    /// A `Given` step that selects new instances.
    pub fn select(&mut self, patterns: &[&'static str], f: StepFn) {
        let d = self.add(patterns, f);
        d.inst = false;
        d.selects = true;
    }

    /// A step that only changes the state (applicability).
    pub fn state(&mut self, patterns: &[&'static str], f: StepFn) {
        let d = self.add(patterns, f);
        d.inst = false;
    }

    pub fn global(&mut self, patterns: &[&'static str], f: StepFn) {
        self.add(patterns, f).global = true;
    }

    pub fn full_stack(&mut self, patterns: &[&'static str], f: StepFn) {
        self.add(patterns, f).full_stack = true;
    }
}

pub(crate) fn registry() -> Vec<StepDef> {
    let mut d = Defs(Vec::new());
    // The order of the imports in `steps.py`.
    attributes::givens(&mut d);
    entities::givens(&mut d);
    alignment::givens(&mut d);
    relations::givens(&mut d);
    values::givens(&mut d);
    attributes::thens(&mut d);
    relations::nesting(&mut d);
    relations::thens(&mut d);
    values::thens(&mut d);
    existence::thens(&mut d);
    topology::thens(&mut d);
    alignment::thens(&mut d);
    attributes::selection(&mut d);
    attributes::value(&mut d);
    entities::selection(&mut d);
    psets::psets(&mut d);
    psets::representation(&mut d);
    crs::steps(&mut d);
    d.0
}

// Helpers shared by the steps.

pub(crate) fn pass(inst: Val) -> Res {
    Res {
        sev: Sev::Passed,
        inst,
        expected: None,
        observed: None,
    }
}

pub(crate) fn fail(inst: Val, expected: Option<String>, observed: Option<String>) -> Res {
    Res {
        sev: Sev::Error,
        inst,
        expected,
        observed,
    }
}

pub(crate) fn one(r: Res) -> StepResult {
    Ok(vec![r])
}

pub(crate) fn none() -> StepResult {
    Ok(Vec::new())
}

/// The value a step applied to each value receives.
pub(crate) fn need(inst: Option<&Val>) -> Result<&Val, String> {
    inst.ok_or_else(|| "the step needs a value".to_string())
}

/// `misc.strip_split`: split on `splt`, strip the characters of `strp`
/// from each part, lower case when `lower`.
pub(crate) fn strip_split(s: &str, strp: &str, splt: &str, lower: bool) -> Vec<String> {
    let s = if lower {
        s.to_lowercase()
    } else {
        s.to_string()
    };
    s.split(splt)
        .map(|p| p.trim_matches(|c| strp.contains(c)).to_string())
        .collect()
}

/// `misc.stmt_to_op`: `at least`, `more than`, `exactly`...
pub(crate) fn stmt_to_op(stmt: &str) -> Result<fn(f64, f64) -> bool, String> {
    let s = stmt.replace("is", "");
    Ok(match s.trim().to_lowercase().as_str() {
        "" | "equal to" | "exactly" => |a, b| a == b,
        "not" => |a, b| a != b,
        "at least" => |a, b| a >= b,
        "more than" => |a, b| a > b,
        "at most" => |a, b| a <= b,
        "less than" => |a, b| a < b,
        other => return Err(format!("unknown constraint '{other}'")),
    })
}

/// A Python literal as `ast.literal_eval` reads it: strings, numbers,
/// `True`, `False`, `None` and tuples or lists of them.
pub(crate) fn literal(s: &str) -> Option<Val> {
    let s = s.trim();
    if s.len() >= 2 {
        let (a, b) = (s.as_bytes()[0], s.as_bytes()[s.len() - 1]);
        if (a == b'\'' || a == b'"') && a == b {
            let inner = &s[1..s.len() - 1];
            if !inner.contains(a as char) {
                return Some(Val::str(inner));
            }
        }
        if (a == b'(' && b == b')') || (a == b'[' && b == b']') {
            let inner = s[1..s.len() - 1].trim();
            if inner.is_empty() {
                return Some(Val::empty());
            }
            let mut items = Vec::new();
            for part in split_top(inner) {
                let p = part.trim();
                if p.is_empty() {
                    continue;
                }
                items.push(literal(p)?);
            }
            return Some(Val::list(items));
        }
    }
    match s {
        "True" => return Some(Val::Bool(true)),
        "False" => return Some(Val::Bool(false)),
        "None" => return Some(Val::None),
        _ => {}
    }
    if let Ok(i) = s.parse::<i64>() {
        return Some(Val::Int(i));
    }
    if s.chars().any(|c| c.is_ascii_digit()) {
        if let Ok(x) = s.parse::<f64>() {
            return Some(Val::Real(x));
        }
    }
    None
}

/// Splits on the commas outside quotes and brackets.
fn split_top(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut quote, mut start) = (0i32, None, 0);
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '(' | '[') => depth += 1,
            (None, ')' | ']') => depth -= 1,
            (None, ',') if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

/// `recursive_unpack_value`: the first non-empty value of nested tuples.
pub(crate) fn unpack(v: &Val) -> Val {
    match v {
        Val::List(items) => {
            if items.is_empty() {
                Val::None
            } else if items.len() == 1 || !items[0].truthy() {
                if items.len() > 1 {
                    unpack(&items[1])
                } else {
                    unpack(&items[0])
                }
            } else {
                items[0].clone()
            }
        }
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals() {
        assert!(literal("'IfcWall'").unwrap().py_eq(&Val::str("IfcWall")));
        assert!(literal("1").unwrap().py_eq(&Val::Int(1)));
        assert!(literal("()").unwrap().py_eq(&Val::empty()));
        assert!(literal("IfcWall").is_none());
        assert!(
            literal("('a', 2)")
                .unwrap()
                .py_eq(&Val::list(vec![Val::str("a"), Val::Int(2)]))
        );
    }
}
