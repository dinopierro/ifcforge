// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Relationships (`givens/relationships.py`, `thens/nesting.py`,
//! `thens/relations.py`).

use std::collections::HashSet;

use super::{Defs, StepResult, fail, need, none, one, pass, stmt_to_op};
use crate::pattern::Args;
use crate::runner::Ctx;
use crate::val::Val;

pub(super) fn givens(d: &mut Defs) {
    d.each(
        &[
            "A relationship .{relationship}. {dir1:from_to} .{entity}. {dir2:from_to} .{other_entity}.",
            "A relationship .{relationship}. ^{exist_or_not_exist:exist_or_not_exist}^ {dir1:from_to} .{entity}. {dir2:from_to} .{other_entity}.",
            "A relationship .{relationship}. ^{exist_or_not_exist:exist_or_not_exist}^ {dir1:from_to} .{entity}. {dir2:from_to} .{other_entity}. {tail:maybe_and_following_that}",
            "A relationship .{relationship}. {dir1:from_to} .{entity}. {dir2:from_to} .{other_entity}. {tail:maybe_and_following_that}",
            "A *{required}* relationship .{relationship}. {dir1:from_to} .{entity}. {dir2:from_to} .{other_entity}.",
            "A *{required}* relationship .{relationship}. {dir1:from_to} .{entity}. {dir2:from_to} .{other_entity}. {tail:maybe_and_following_that}",
        ],
        relationship,
    );
    d.each(
        &["The element ^{relationship_type}^ an .{entity}."],
        |ctx, inst, a| {
            let inst = need(inst)?;
            let (attr, obj) = match a.text("relationship_type") {
                "nests" => ("Nests", "RelatingObject"),
                "is nested by" => ("IsNestedBy", "RelatedObjects"),
                other => return Err(format!("unknown relationship type '{other}'")),
            };
            let rels = ctx.ifc.attr(inst, attr);
            let first = rels
                .as_list()
                .and_then(|l| l.first())
                .cloned()
                .ok_or("tuple index out of range")?;
            let target = ctx.ifc.attr(&first, obj);
            let is = match &target {
                Val::List(_) => return Err("'tuple' object has no attribute 'is_a'".into()),
                t => ctx.ifc.is_a(t, a.text("entity")),
            };
            if is { one(pass(inst.clone())) } else { none() }
        },
    );
    d.each(
        &["the instance is used in the context of an .{entity}."],
        |ctx, inst, a| {
            let inst = need(inst)?;
            let Some(id) = inst.as_inst() else {
                return none();
            };
            let used = ctx
                .ifc
                .referencing(id)
                .iter()
                .any(|r| ctx.ifc.is_a(&Val::Inst(*r), a.text("entity")));
            if used {
                one(pass(inst.clone()))
            } else {
                none()
            }
        },
    );
}

fn as_list(v: Val) -> Vec<Val> {
    match v {
        Val::List(items) => items.to_vec(),
        other => vec![other],
    }
}

fn relationship(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let (dir1, dir2) = (a.text("dir1"), a.text("dir2"));
    if dir1 == dir2 {
        return Err("the two directions are the same".into());
    }
    let exist = a.get("exist_or_not_exist").unwrap_or("exists");
    let required = !matches!(exist, "does not exist" | "must not exist");
    let mut tail = a.get("tail").is_some_and(|t| t == "and following that");
    if exist == "must exist" {
        tail = true;
    }
    let relationship = a.text("relationship");
    let mut instances = Vec::new();
    let mut out = Vec::new();
    let Some(id) = inst.as_inst() else {
        return Err("the value is not an instance".into());
    };
    // `get_inverse(inst, with_attribute_indices=True, allow_duplicate=True)`:
    // one entry per attribute (and aggregate position) holding the instance.
    for &r in ctx.ifc.referencing(id).iter() {
        let rel = Val::Inst(r);
        if !ctx.ifc.is_a(&rel, relationship) {
            continue;
        }
        let rel_type = ctx.ifc.entity_name(r);
        let mut to_entity = crate::tables::relating_attribute(&rel_type)
            .ok_or_else(|| format!("no relating attribute for {rel_type}"))?;
        let mut to_other = crate::tables::related_entries()
            .iter()
            .find(|(k, _)| ctx.ifc.is_a(&rel, k))
            .map(|(_, v)| v.as_str())
            .ok_or_else(|| format!("no related attribute for {rel_type}"))?;
        if dir1 == "to" {
            std::mem::swap(&mut to_entity, &mut to_other);
        }
        // The attributes of the relationship holding the instance.
        let holding = holding_attributes(ctx, r, id);
        for attr in holding {
            if attr != to_entity {
                continue;
            }
            for other in a.text("other_entity").split(" or ") {
                let to: Vec<Val> = as_list(ctx.ifc.attr(&rel, to_other))
                    .into_iter()
                    .filter(|i| ctx.ifc.is_a(i, other))
                    .collect();
                if tail {
                    instances.extend(to);
                } else {
                    instances.push(inst.clone());
                }
            }
        }
    }
    let found = !instances.is_empty();
    let result = if found {
        Val::list(instances)
    } else {
        inst.clone()
    };
    out.push(if found == required {
        pass(result)
    } else {
        fail(result, None, None)
    });
    Ok(out)
}

/// The names of the explicit attributes of `rel` holding `id`, once for
/// each place it appears.
fn holding_attributes(ctx: &Ctx<'_, '_>, rel: u64, id: u64) -> Vec<String> {
    let mut out = Vec::new();
    let entity = ctx.ifc.entity_name(rel);
    let ir = ctx.ifc.model.schema();
    let Some(e) = ir.entity_by_name(&entity) else {
        return out;
    };
    for s in e.layout.iter().filter(|s| !s.derived) {
        let v = ctx.ifc.attr(&Val::Inst(rel), &s.name);
        let n = v
            .flatten()
            .iter()
            .filter(|x| x.as_inst() == Some(id))
            .count();
        for _ in 0..n {
            out.push(s.name.clone());
        }
    }
    out
}

pub(super) fn nesting(d: &mut Defs) {
    d.each(
        &["It [must be nested by] ^{constraint}^ [{num:d}] instance(s) of .{other_entity}."],
        |ctx, inst, a| {
            let inst = need(inst)?;
            let op: fn(usize, usize) -> bool = match a.text("constraint") {
                "exactly" => |x, y| x == y,
                "at most" => |x, y| x <= y,
                c => return Err(format!("unknown constraint '{c}'")),
            };
            let nested = nested_objects(ctx, inst);
            let of_type: Vec<Val> = nested
                .into_iter()
                .filter(|i| ctx.ifc.is_a(i, a.text("other_entity")))
                .collect();
            if op(of_type.len(), a.int("num").unwrap_or(0) as usize) {
                none()
            } else {
                one(fail(
                    inst.clone(),
                    None,
                    Some(ctx.ifc.display(&Val::list(of_type))),
                ))
            }
        },
    );
    d.each(
        &["It [must be nested by only the following entities]: .{other_entities}."],
        |ctx, inst, a| {
            let inst = need(inst)?;
            let allowed: HashSet<String> = a
                .text("other_entities")
                .split(',')
                .map(|s| s.trim().to_string())
                .collect();
            let mut types: Vec<String> = Vec::new();
            for i in nested_objects(ctx, inst) {
                if let Some(t) = ctx.ifc.type_of(&i) {
                    if !types.contains(&t) {
                        types.push(t);
                    }
                }
            }
            Ok(types
                .into_iter()
                .filter(|t| !allowed.contains(t))
                .map(|t| fail(inst.clone(), None, Some(t)))
                .collect())
        },
    );
}

fn nested_objects(ctx: &Ctx<'_, '_>, inst: &Val) -> Vec<Val> {
    let mut out = Vec::new();
    for rel in as_list(ctx.ifc.attr(inst, "IsNestedBy")) {
        out.extend(as_list(ctx.ifc.attr(&rel, "RelatedObjects")));
    }
    out
}

thread_local! {
    /// Subtypes of IfcGroup checked by GRP001, since the last
    /// `take_group_subtypes`.
    static SUBTYPES: std::cell::RefCell<std::collections::BTreeSet<String>> = Default::default();
}

/// The subtypes of IfcGroup that GRP001 checked since the last call (the
/// reference implementation fails on them).
pub(crate) fn take_group_subtypes() -> Vec<String> {
    SUBTYPES.with(|s| std::mem::take(&mut *s.borrow_mut()).into_iter().collect())
}

pub(super) fn thens(d: &mut Defs) {
    d.each(&["It must be {relationship} as per {table}"], as_per_table);
    d.each(
        &["It must be assigned to the .{relating}."],
        |ctx, inst, a| {
            let inst = need(inst)?;
            let mut out = Vec::new();
            for rel in as_list(ctx.ifc.attr(inst, "Decomposes")) {
                if rel.is_none() {
                    continue;
                }
                let obj = ctx.ifc.attr(&rel, "RelatingObject");
                if !ctx.ifc.is_a(&obj, a.text("relating")) {
                    out.push(fail(
                        inst.clone(),
                        Some(a.text("relating").to_string()),
                        Some(ctx.ifc.display(&obj)),
                    ));
                }
            }
            Ok(out)
        },
    );
    d.each(
        &["It {decision} be {aggregated_or_contained_or_positioned:aggregated_or_contained_or_positioned} {preposition} {other_entity} {condition}"],
        aggregated_or_contained,
    );
    d.each(
        &["It must not be referenced by itself directly or indirectly"],
        |ctx, inst, _| {
            let inst = need(inst)?;
            // The reference implementation keys its table with the exact
            // class, so it fails (KeyError) on every subtype of IfcGroup and
            // checks no zone or system (buildingSMART/ifc-gherkin-rules
            // issue 570, fixed by pull request 563): they are checked here,
            // and noted.
            let entity = ctx.ifc.type_of(inst).unwrap_or_default();
            if entity != "IfcGroup" {
                SUBTYPES.with(|s| s.borrow_mut().insert(entity));
            }
            let mut seen = HashSet::new();
            let mut stack = vec![inst.clone()];
            while let Some(i) = stack.pop() {
                for rel in as_list(ctx.ifc.attr(&i, "HasAssignments")) {
                    if !ctx.ifc.is_a(&rel, "IfcRelAssignsToGroup") {
                        continue;
                    }
                    let container = ctx.ifc.attr(&rel, "RelatingGroup");
                    if container.py_eq(inst) {
                        return one(fail(inst.clone(), None, None));
                    }
                    if let Some(c) = container.as_inst() {
                        if seen.insert(c) {
                            stack.push(container);
                        }
                    }
                }
            }
            none()
        },
    );
    d.each(
        &["The current directional relationship must not contain multiple entities at depth 1"],
        |ctx, inst, _| {
            let inst = need(inst)?;
            if let Val::List(items) = inst {
                if items.iter().any(|i| i.as_inst().is_some()) && items.len() > 1 {
                    let types: Vec<String> =
                        items.iter().filter_map(|i| ctx.ifc.type_of(i)).collect();
                    return one(fail(
                        inst.clone(),
                        Some("1".into()),
                        Some(format!("{types:?}")),
                    ));
                }
            }
            none()
        },
    );
    d.each(
        &["it must be referenced by an entity instance inheriting from IfcRoot directly or indirectly"],
        |ctx, inst, _| {
            let inst = need(inst)?;
            let visited = ctx.visited.as_ref().ok_or("no traversal before this step")?;
            match inst.as_inst() {
                Some(id)
                    if ifcforge_step::Population::position(ctx.ifc.model, id)
                        .is_some_and(|p| visited.contains(p)) =>
                {
                    none()
                }
                Some(_) => one(fail(inst.clone(), None, None)),
                None => Err("the value is not an instance".into()),
            }
        },
    );
    d.each(
        &["^{stmt}^ {num:d} of the following relationships must be non-empty: '{inverse_attrs}'"],
        |ctx, inst, a| {
            let inst = need(inst)?;
            let count = a
                .text("inverse_attrs")
                .split(',')
                .map(|s| s.trim().trim_matches('\''))
                .filter(|attr| ctx.ifc.attr(inst, attr).truthy())
                .count();
            let op = stmt_to_op(a.text("stmt"))?;
            if op(count as f64, a.int("num").unwrap_or(0) as f64) {
                one(pass(Val::Model))
            } else {
                one(fail(inst.clone(), None, Some(count.to_string())))
            }
        },
    );
}

fn as_per_table(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    if a.text("relationship") != "aggregated" {
        return Err(format!("unknown relationship '{}'", a.text("relationship")));
    }
    let text = crate::tables::find(a.text("table"))
        .ok_or_else(|| format!("no table {}", a.text("table")))?;
    let (header, rows) = crate::tables::ordered(text);
    if header.len() < 2 {
        return Err("the table needs two columns".into());
    }
    let mut out = Vec::new();
    // Forward: the part decomposes one of the listed wholes; reversed: the
    // whole is decomposed by one of the listed parts.
    for (required, inverse, attr, key_col, val_col) in [
        (true, "Decomposes", header[1].clone(), 0usize, 1usize),
        (false, "IsDecomposedBy", "RelatedObjects".to_string(), 1, 0),
    ] {
        let context = if required {
            "to be a part that decomposes"
        } else {
            "to be the whole that is decomposed by"
        };
        let mut table: Vec<(String, Vec<String>)> = Vec::new();
        for r in &rows {
            let (k, v) = (
                r.get(key_col).cloned().unwrap_or_default(),
                r.get(val_col).cloned().unwrap_or_default(),
            );
            match table.iter_mut().find(|(e, _)| *e == k) {
                Some((_, vs)) => vs.push(v),
                None => table.push((k, vec![v])),
            }
        }
        let applicable: Vec<&(String, Vec<String>)> = table
            .iter()
            .filter(|(e, _)| ctx.ifc.is_a(inst, e))
            .collect();
        if applicable.is_empty() {
            continue;
        }
        let mut expected: Vec<String> = applicable
            .iter()
            .flat_map(|(_, v)| v.iter().cloned())
            .collect();
        expected.sort();
        expected.dedup();
        let rels = as_list(ctx.ifc.attr(inst, inverse));
        let Some(relation) = rels.into_iter().find(|v| !v.is_none()) else {
            if required {
                out.push(fail(
                    inst.clone(),
                    Some(format!("oneOf {expected:?}, {context}")),
                    None,
                ));
            }
            continue;
        };
        for obj in as_list(ctx.ifc.attr(&relation, &attr)) {
            if !expected.iter().any(|e| ctx.ifc.is_a(&obj, e)) {
                out.push(fail(
                    inst.clone(),
                    Some(format!("oneOf {expected:?}, {context}")),
                    Some(ctx.ifc.display(&obj)),
                ));
            }
        }
    }
    Ok(out)
}

fn aggregated_or_contained(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let decision = a.text("decision");
    if !matches!(decision, "must" | "must not") {
        return Err(format!("unknown decision '{decision}'"));
    }
    let (reference, relating) = match a.text("aggregated_or_contained_or_positioned") {
        "aggregated" => ("Decomposes", "RelatingObject"),
        "contained" => ("ContainedInStructure", "RelatingStructure"),
        _ => ("PositionedRelativeTo", "RelatingPositioningElement"),
    };
    let condition = a.text("condition");
    if !matches!(
        condition,
        "directly" | "indirectly" | "directly or indirectly" | "indirectly or directly"
    ) {
        return Err(format!("unknown condition '{condition}'"));
    }
    let required: HashSet<&str> = if condition.contains(" or ") {
        ["directly", "indirectly"].into()
    } else {
        [condition].into()
    };
    let other = a.text("other_entity");
    let mut observed: HashSet<&str> = HashSet::new();
    let mut out = Vec::new();
    let first = as_list(ctx.ifc.attr(inst, reference));
    if let Some(rel) = first.first().filter(|r| !r.is_none()) {
        let mut element = ctx.ifc.attr(rel, relating);
        if ctx.ifc.is_a(&element, other) {
            observed.insert("directly");
            if decision == "must not" {
                out.push(fail(inst.clone(), None, None));
            }
        }
        if ctx.ifc.has_attr(&element, reference) {
            let mut guard = 0;
            loop {
                let next = as_list(ctx.ifc.attr(&element, reference));
                let Some(rel) = next.first().filter(|r| !r.is_none()).cloned() else {
                    break;
                };
                guard += 1;
                if guard > 10_000 {
                    return Err("the relationships form a cycle".into());
                }
                element = ctx.ifc.attr(&rel, relating);
                if ctx.ifc.is_a(&element, other) {
                    observed.insert("indirectly");
                    break;
                }
            }
        }
    }
    let achieved = required.intersection(&observed).next().is_some();
    if achieved != (decision == "must") {
        out.push(fail(inst.clone(), None, None));
    }
    Ok(out)
}
