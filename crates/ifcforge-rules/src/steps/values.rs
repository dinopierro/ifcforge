// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Values (`givens/values.py`, `thens/values.py`).

use std::collections::HashSet;

use super::{Defs, StepResult, fail, need, none, one, pass, strip_split, unpack};
use crate::pattern::Args;
use crate::runner::Ctx;
use crate::val::Val;

pub(super) fn givens(d: &mut Defs) {
    d.each(
        &["Its values", "Its values excluding {excluding}"],
        its_values,
    );
    d.each(
        &["The values grouped pairwise at depth {ignored:d}"],
        |_, inst, _| {
            let items = need(inst)?.as_list().unwrap_or(&[]).to_vec();
            one(pass(Val::list(
                items.windows(2).map(|w| Val::list(w.to_vec())).collect(),
            )))
        },
    );
    d.each(
        &["The determinant of the placement matrix"],
        crate::geometry::placement_determinant,
    );
    d.full_stack(&["the instances '{n_steps:d}' steps up"], |ctx, _, a| {
        let n = a.int("n_steps").unwrap_or(1).max(1) as usize;
        let path: Vec<Val> = ctx.path.iter().rev().cloned().collect();
        path.get(n - 1)
            .cloned()
            .map(|v| one(pass(v)))
            .unwrap_or_else(|| Err("list index out of range".into()))
    });
}

/// `inst.get_info(recursive=True, include_identifier=False, ignore=...)`:
/// the attribute values of an instance, with the instances it refers to
/// replaced by their own values, as a tuple of (name, value) pairs.
fn its_values(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let ignore: Vec<&str> = a
        .get("excluding")
        .map(|e| e.split(',').map(str::trim).collect())
        .unwrap_or_default();
    fn info(ctx: &Ctx<'_, '_>, v: &Val, ignore: &[&str], depth: u32) -> Val {
        if depth > 64 {
            return Val::None;
        }
        match v {
            Val::Inst(id) => {
                let entity = ctx.ifc.entity_name(*id).to_string();
                let mut pairs = vec![Val::list(vec![Val::str("type"), Val::str(&entity)])];
                let ir = ctx.ifc.model.schema();
                if let Some(e) = ir.entity_by_name(&entity) {
                    for s in &e.layout {
                        if ignore.contains(&s.name.as_str()) {
                            continue;
                        }
                        let value = ctx.ifc.attr(v, &s.name);
                        pairs.push(Val::list(vec![
                            Val::str(&s.name),
                            info(ctx, &value, ignore, depth + 1),
                        ]));
                    }
                }
                Val::list(pairs)
            }
            Val::List(items) => Val::list(
                items
                    .iter()
                    .map(|i| info(ctx, i, ignore, depth + 1))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
    one(pass(info(ctx, inst, &ignore, 0)))
}

pub(super) fn thens(d: &mut Defs) {
    d.each(
        &[
            "The {i:value_or_type} must be in '{csv_file}.csv'",
            "The {i:values_or_types} must be in '{csv_file}.csv'",
        ],
        in_csv,
    );
    d.each(
        &[
            "At least '{num:d}' value must {constraint}",
            "At least '{num:d}' values must {constraint}",
        ],
        at_least,
    );
    d.each(
        &["The values must be {unique_or_identical:unique_or_identical} at depth {depth_level:d}"],
        unique_or_identical,
    );
    d.each(&["The {i:value_or_type} must be '{value}'"], must_be);
    d.each(&["All {i:values_or_types} must be '{value}."], all_must_be);
    d.full_stack(
        &["the value '{varname1}' must be ^{op}^ the value '{varname2}'"],
        compare_stored,
    );
}

fn in_csv(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    if !inst.truthy() {
        return none();
    }
    let schema = ctx.ifc.schema();
    let valid = crate::tables::values(&schema, a.text("csv_file"))
        .ok_or_else(|| format!("no table {schema}/{}.csv", a.text("csv_file")))?;
    let ok = match inst {
        Val::Inst(_) | Val::Typed(..) => valid.iter().any(|v| ctx.ifc.is_a(inst, v)),
        Val::Str(s) => valid.iter().any(|v| v == &**s),
        _ => false,
    };
    if ok {
        none()
    } else {
        one(fail(
            inst.clone(),
            Some(format!("{valid:?}")),
            Some(ctx.ifc.display(inst)),
        ))
    }
}

fn at_least(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let constraint = a.text("constraint");
    let values: Vec<String> = constraint
        .split(" or ")
        .map(|s| s.trim_matches('"').to_string())
        .collect();
    // The layers from the last (`get_stack_tree`, top first).
    let tree: Vec<Val> = ctx.stack_tree().into_iter().rev().collect();
    if tree.is_empty() {
        return none();
    }
    let n = tree[0].as_list().map_or(0, <[Val]>::len);
    let mut valid = 0;
    for i in 0..n {
        let first = tree[0]
            .as_list()
            .and_then(|l| l.get(i))
            .cloned()
            .unwrap_or(Val::None);
        if let Val::Str(s) = &first {
            if values.iter().any(|v| v == &**s) {
                valid += 1;
            }
        }
    }
    if valid < a.int("num").unwrap_or(0) {
        one(fail(
            inst.clone(),
            Some(constraint.to_string()),
            Some(format!("Not {constraint}")),
        ))
    } else {
        none()
    }
}

fn unique_or_identical(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    if !inst.truthy() {
        return none();
    }
    let items = inst
        .as_list()
        .map(<[Val]>::to_vec)
        .unwrap_or_else(|| vec![inst.clone()]);
    match a.text("unique_or_identical") {
        "identical" => {
            if !items.iter().all(|i| i.py_eq(&items[0])) {
                return one(fail(
                    inst.clone(),
                    Some("identical".into()),
                    Some(ctx.ifc.display(inst)),
                ));
            }
        }
        _ => {
            let mut seen = HashSet::new();
            if items.iter().any(|i| !seen.insert(i.key())) {
                return one(fail(
                    inst.clone(),
                    Some("unique".into()),
                    Some(ctx.ifc.display(inst)),
                ));
            }
        }
    }
    none()
}

fn must_be(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let values = strip_split(a.text("value"), "\"", " or ", true);
    let v = unpack(inst);
    let s = match &v {
        Val::Inst(_) | Val::Typed(..) => ctx.ifc.type_of(&v).unwrap_or_default(),
        Val::Str(s) => s.to_string(),
        other => {
            return Err(format!(
                "'{}' has no attribute 'lower'",
                ctx.ifc.display(other)
            ));
        }
    };
    if values.contains(&s.to_lowercase()) {
        none()
    } else {
        one(fail(
            Val::str(&s),
            Some(a.text("value").to_string()),
            Some(s),
        ))
    }
}

fn all_must_be(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let value = a.text("value");
    let items = inst.as_list().map(<[Val]>::to_vec).unwrap_or_default();
    let unique: HashSet<String> = items.iter().map(Val::key).collect();
    if unique.len() > 1 {
        return one(fail(
            inst.clone(),
            Some(value.to_string()),
            Some(format!("{} unique values", unique.len())),
        ));
    }
    let v = unpack(inst);
    let s = match &v {
        Val::Inst(_) | Val::Typed(..) => ctx.ifc.type_of(&v).unwrap_or_default(),
        Val::Str(s) => s.to_string(),
        other => ctx.ifc.display(other),
    };
    if s != value {
        one(fail(v, Some(value.to_string()), Some(s)))
    } else {
        none()
    }
}

/// `the value 'a' must be ^op^ the value 'b'`: two values stored by earlier
/// steps, compared as Python does.
fn compare_stored(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let get = |k: &str| {
        let name = a.text(k);
        ctx.stored(name)
            .ok_or_else(|| format!("no value stored as '{name}'"))
    };
    let (v1, v2) = (get("varname1")?, get("varname2")?);
    let op = a.text("op");
    let order = || -> Result<std::cmp::Ordering, String> {
        let unordered = || format!("'{op}' is not supported between these values");
        match (v1.as_f64(), v2.as_f64(), v1.as_str(), v2.as_str()) {
            (Some(x), Some(y), _, _) => x.partial_cmp(&y).ok_or_else(unordered),
            (_, _, Some(x), Some(y)) => Ok(x.cmp(y)),
            _ => Err(unordered()),
        }
    };
    let passed = match op {
        "equal to" => v1.py_eq(&v2),
        "not equal to" => !v1.py_eq(&v2),
        "greater than" => order()?.is_gt(),
        "less than" => order()?.is_lt(),
        "greater than or equal to" => order()?.is_ge(),
        "less than or equal to" => order()?.is_le(),
        other => return Err(format!("unknown operator '{other}'")),
    };
    if passed {
        one(pass(inst.cloned().unwrap_or(Val::None)))
    } else {
        one(fail(
            inst.cloned().unwrap_or(Val::None),
            Some(ctx.ifc.display(&v2)),
            Some(ctx.ifc.display(&v1)),
        ))
    }
}
