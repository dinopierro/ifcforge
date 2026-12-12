// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Selecting instances (`givens/entities.py`, `steps/entity_selection.py`,
//! `steps/model_traversal.py`).

use std::collections::{HashMap, HashSet};

use super::{Defs, StepResult, fail, need, none, one, pass};
use crate::pattern::Args;
use crate::runner::Ctx;
use crate::val::Val;

pub(super) fn givens(d: &mut Defs) {
    d.select(&["All {insts} of {entity_opt_stmt}"], all_of);
    d.state(&["No .{entity}."], |ctx, _, a| {
        if !ctx.ifc.by_type(a.text("entity"), true).is_empty() {
            ctx.applicable = false;
        }
        none()
    });
    d.each(&["Its entity type"], |ctx, inst, _| {
        let inst = need(inst)?;
        match ctx.ifc.type_of(inst) {
            Some(t) => one(pass(Val::str(&t))),
            None => one(fail(
                inst.clone(),
                Some("entity_type".into()),
                Some("()".into()),
            )),
        }
    });
    d.each(&["All referenced instances"], |ctx, inst, _| {
        let inst = need(inst)?;
        let Some(id) = inst.as_inst() else {
            return Err("the value is not an instance".into());
        };
        one(pass(Val::list(
            traverse(ctx, id).into_iter().map(Val::Inst).collect(),
        )))
    });
}

/// `file.traverse(inst)`: the instance and every instance it references,
/// directly or not, depth first.
pub(crate) fn traverse(ctx: &Ctx<'_, '_>, id: u64) -> Vec<u64> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut stack = vec![id];
    while let Some(i) = stack.pop() {
        if !seen.insert(i) {
            continue;
        }
        out.push(i);
        let Ok(inst) = ctx.ifc.model.instance(i) else {
            continue;
        };
        let mut refs = Vec::new();
        for r in inst.body.records() {
            for p in &r.params {
                collect_refs(p, &mut refs);
            }
        }
        for r in refs.into_iter().rev() {
            if !seen.contains(&r) {
                stack.push(r);
            }
        }
    }
    out
}

fn collect_refs(v: &ifcforge_model::Value, out: &mut Vec<u64>) {
    match v {
        ifcforge_model::Value::Ref(r) => out.push(*r),
        ifcforge_model::Value::List(items) => items.iter().for_each(|i| collect_refs(i, out)),
        ifcforge_model::Value::Typed(_, inner) => collect_refs(inner, out),
        _ => {}
    }
}

fn all_of(ctx: &mut Ctx<'_, '_>, _: Option<&Val>, a: &Args) -> StepResult {
    let stmt = a.text("entity_opt_stmt");
    let instances = if stmt == "entity instance" {
        ctx.ifc.all()
    } else {
        let mut words = stmt.split_whitespace();
        let entity = words.next().unwrap_or("");
        let rest: Vec<&str> = words.collect();
        let rest = rest.join(" ").to_lowercase();
        let subtypes = !rest.contains("without");
        if !(rest.is_empty() || rest == "with subtypes" || rest == "without subtypes") {
            return Err(format!("cannot read '{stmt}'"));
        }
        ctx.ifc.by_type(entity, subtypes)
    };
    if instances.is_empty() {
        ctx.applicable = false;
    }
    ctx.selected = Some(instances.into_iter().map(Val::Inst).collect());
    Ok(Vec::new())
}

pub(super) fn selection(d: &mut Defs) {
    d.select(
        &[
            "An .{entity_opt_stmt}.",
            "An .{entity_opt_stmt}. ^{subtype_handling}^",
        ],
        an_entity,
    );
    d.state(
        &["a traversal over the full model originating from subtypes of .{entity_name}."],
        traversal,
    );
}

fn an_entity(ctx: &mut Ctx<'_, '_>, _: Option<&Val>, a: &Args) -> StepResult {
    let stmt = a.text("entity_opt_stmt");
    let instances: Vec<u64> = if stmt == "entity instance" {
        ctx.ifc.all()
    } else {
        match a.get("subtype_handling") {
            Some("without subtypes") => ctx
                .ifc
                .by_type(stmt, false)
                .into_iter()
                .filter(|i| ctx.ifc.entity_name(*i).eq_ignore_ascii_case(stmt))
                .collect(),
            _ => ctx.ifc.by_type(stmt, true),
        }
    };
    if instances.is_empty() {
        ctx.applicable = false;
    }
    ctx.selected = Some(instances.into_iter().map(Val::Inst).collect());
    Ok(Vec::new())
}

const RESOURCE_LEVEL_INVERSES: &[&str] = &[
    "Relates",
    "ApprovedResources",
    "IsPointedTo",
    "PropertyDependsOn",
    "ExternalReferenceForResources",
    "IsRelatedWith",
    "PropertyForDependance",
    "HasApprovals",
    "PropertiesForConstraint",
    "IsPointer",
    "RelatesTo",
    "HasExternalReference",
    "IsRelatedBy",
    "HasConstraints",
    "HasExternalReferences",
];

const OTHER_INVERSES: &[&str] = &[
    "StyledByItem",
    "HasCoordinateOperation",
    "LayerAssignments",
    "LayerAssignment",
    "HasSubContexts",
    "HasProperties",
    "HasRepresentation",
    "HasColours",
    "HasTextures",
    "HasShapeAspects",
    "WellKnownText",
];

/// The attributes a traversal follows from an entity: the explicit ones
/// that can refer to instances, and the allowed inverse ones.
fn followed(ctx: &Ctx<'_, '_>, entity: &str) -> Vec<String> {
    let ir = ctx.ifc.model.schema();
    let mut out = Vec::new();
    for part in entity.split('+') {
        if let Some(e) = ir.entity_by_name(part) {
            for s in &e.layout {
                if !s.derived
                    && crate::schema::refers_to_instances(ir, &s.ty, 0)
                    && !out.contains(&s.name)
                {
                    out.push(s.name.clone());
                }
            }
        }
        let Ok(attrs) = ctx.ifc.model.attributes(part) else {
            continue;
        };
        for a in attrs {
            if a.kind == ifcforge_model::AttributeKind::Inverse
                && (RESOURCE_LEVEL_INVERSES.contains(&a.name.as_str())
                    || OTHER_INVERSES.contains(&a.name.as_str()))
                && !out.contains(&a.name)
            {
                out.push(a.name);
            }
        }
    }
    out
}

fn traversal(ctx: &mut Ctx<'_, '_>, _: Option<&Val>, a: &Args) -> StepResult {
    let mut precomputed: HashMap<u64, Vec<u64>> = HashMap::new();
    for l in ctx.ifc.by_type("IfcPresentationLayerAssignment", true) {
        if let Some(items) = ctx.ifc.attr(&Val::Inst(l), "AssignedItems").as_list() {
            for v in items {
                if let Some(i) = v.as_inst() {
                    precomputed.entry(i).or_default().push(l);
                }
            }
        }
    }
    for s in ctx.ifc.by_type("IfcStyledItem", true) {
        if let Some(i) = ctx.ifc.attr(&Val::Inst(s), "Item").as_inst() {
            precomputed.entry(i).or_default().push(s);
        }
    }
    let mut names: HashMap<String, Vec<String>> = HashMap::new();
    let model = ctx.ifc.model;
    let pos = |id: u64| ifcforge_step::Population::position(model, id);
    let mut visited = crate::runner::Visited::new(ifcforge_step::Population::len(model));
    let mut stack: Vec<u64> = ctx
        .ifc
        .by_type(a.text("entity_name"), true)
        .into_iter()
        .rev()
        .collect();
    while let Some(id) = stack.pop() {
        match pos(id) {
            Some(p) if visited.insert(p) => {}
            _ => continue,
        }
        let inst = Val::Inst(id);
        if ctx.ifc.is_a(&inst, "IfcResourceLevelRelationship") {
            continue;
        }
        let entity = ctx.ifc.entity_name(id).to_string();
        let attrs = names
            .entry(entity.clone())
            .or_insert_with(|| followed(ctx, &entity))
            .clone();
        let mut next = Vec::new();
        for attr in attrs {
            if matches!(
                attr.as_str(),
                "LayerAssignments" | "LayerAssignment" | "StyledByItem"
            ) {
                next.extend(precomputed.get(&id).cloned().unwrap_or_default());
            } else {
                for v in ctx.ifc.attr(&inst, &attr).flatten() {
                    if let Some(r) = v.as_inst() {
                        next.push(r);
                    }
                }
            }
        }
        for r in next.into_iter().rev() {
            if pos(r).is_some_and(|p| !visited.contains(p)) {
                stack.push(r);
            }
        }
    }
    ctx.visited = Some(visited);
    none()
}
