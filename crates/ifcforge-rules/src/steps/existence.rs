// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Existence and counts (`thens/existence.py`).

use super::{Defs, StepResult, fail, need, none, one, pass, stmt_to_op, strip_split};
use crate::pattern::Args;
use crate::runner::Ctx;
use crate::val::Val;

pub(super) fn thens(d: &mut Defs) {
    d.each(
        &["There must be one {representation_id} shape representation"],
        |ctx, inst, a| {
            let inst = need(inst)?;
            let def = ctx.ifc.attr(inst, "Representation");
            if def.truthy() {
                let reps = ctx.ifc.attr(&def, "Representations");
                let present = reps.as_list().unwrap_or(&[]).iter().any(|r| {
                    ctx.ifc.attr(r, "RepresentationIdentifier").as_str()
                        == Some(a.text("representation_id"))
                });
                if !present {
                    return one(fail(inst.clone(), None, None));
                }
            }
            none()
        },
    );
    d.global(
        &["There must be {constraint} {num:d} instance(s) of .{entity}. ^{subtype_handling:include_or_exclude_subtypes}^"],
        count_instances,
    );
    d.global(
        &["There must be {constraint} {num:d} instance(s) of .{entity}."],
        count_instances,
    );
    d.each(
        &["A representation must have 2 items for PredefinedType of HELMERTCURVE and 1 item for all other values of PredefinedType"],
        |ctx, inst, _| {
            let inst = need(inst)?;
            let params = ctx.ifc.attr(inst, "DesignParameters");
            let ptype = ctx.ifc.attr(&params, "PredefinedType");
            let expected = if ptype.as_str() == Some("HELMERTCURVE") { 2 } else { 1 };
            let def = ctx.ifc.attr(inst, "Representation");
            let mut out = Vec::new();
            if !def.is_none() {
                for rep in ctx.ifc.attr(&def, "Representations").as_list().unwrap_or(&[]) {
                    let n = ctx.ifc.attr(rep, "Items").as_list().map_or(0, <[Val]>::len);
                    if n != expected {
                        out.push(fail(inst.clone(), Some(expected.to_string()), Some(n.to_string())));
                    }
                }
            }
            Ok(out)
        },
    );
    d.each(
        &["the alignment layouts must include [{prose_matching}]"],
        alignment_layouts,
    );
    d.global(&["Assert existence"], |ctx, inst, _| {
        let inst = need(inst)?;
        if inst.flatten().iter().all(|v| v.is_none()) {
            let expected = ctx.previous_step().map(str::to_string);
            return one(fail(inst.clone(), expected, Some("Nonexistent".into())));
        }
        none()
    });
    d.each(
        &["The IFC model contains information on {functional_part_description}"],
        |_, _, _| none(),
    );
}

fn count_instances(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let op = stmt_to_op(a.text("constraint"))?;
    let subtypes =
        a.get("subtype_handling").unwrap_or("including subtypes") == "including subtypes";
    let found = ctx.ifc.by_type(a.text("entity"), subtypes);
    let has_subtype_arg = a.get("subtype_handling").is_some();
    if !op(found.len() as f64, a.int("num").unwrap_or(0) as f64) {
        let observed = ctx
            .ifc
            .display(&Val::list(found.into_iter().map(Val::Inst).collect()));
        one(fail(inst.clone(), None, Some(observed)))
    } else if has_subtype_arg {
        none()
    } else {
        one(pass(inst.clone()))
    }
}

fn alignment_layouts(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let combos = strip_split(a.text("prose_matching"), " ", "] or [", true);
    let previous = ctx.previous_step().unwrap_or("").to_uppercase();
    if previous != "A RELATIONSHIP .IFCRELNESTS. FROM .IFCALIGNMENT. TO .IFCOBJECT." {
        return Err("the step must follow the nesting relationship".into());
    }
    let nested = ctx.ifc.attr(inst, "IsNestedBy");
    let first = nested
        .as_list()
        .and_then(|l| l.first())
        .cloned()
        .ok_or("tuple index out of range")?;
    let related = ctx.ifc.attr(&first, "RelatedObjects");
    let (mut h, mut v, mut c) = (0, 0, 0);
    for r in related.as_list().unwrap_or(&[]) {
        match ctx
            .ifc
            .type_of(r)
            .unwrap_or_default()
            .to_uppercase()
            .as_str()
        {
            "IFCALIGNMENTHORIZONTAL" => h += 1,
            "IFCALIGNMENTVERTICAL" => v += 1,
            "IFCALIGNMENTCANT" => c += 1,
            _ => {}
        }
    }
    let mut observed = String::new();
    for (n, abbr) in [(h, "horiz"), (v, "vert"), (c, "cant")] {
        if n > 0 {
            if !observed.is_empty() {
                observed.push_str(" and ");
            }
            observed.push_str(&format!("{n} {abbr}"));
        }
    }
    if observed.is_empty() {
        observed = "no alignment layouts".into();
    }
    if combos.contains(&observed) {
        none()
    } else {
        one(fail(
            inst.clone(),
            Some(format!("{combos:?}")),
            Some(observed),
        ))
    }
}
