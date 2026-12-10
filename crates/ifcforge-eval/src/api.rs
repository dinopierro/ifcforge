// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Evaluation entry points for programs (the model runtime, bindings):
//! the value of any attribute of an instance (explicit, derived or
//! inverse) and the instances that use an instance.

use ifcforge_step::Population;

use crate::interp::{DEFAULT_FUEL, DEFAULT_STACK, EvalError, Interp};
use crate::model::Model;
use crate::val::{Agg, Inst, Val};

/// Attribute `name` of instance `#id`: explicit, derived (evaluated) or
/// inverse (from the reverse reference index, built on first use). `name`
/// may be qualified, `ENTITY.attribute`, to pick the attribute of one
/// supertype.
pub fn attribute<S: Population + ?Sized>(
    model: &Model<'_, S>,
    id: u64,
    name: &str,
) -> Result<Val, EvalError> {
    let interp = Interp::new(model);
    interp.start(DEFAULT_FUEL, DEFAULT_STACK);
    let (scope, attr) = match name.split_once('.') {
        Some((entity, attr)) => {
            let e = interp
                .entity_named(entity)
                .ok_or_else(|| EvalError(format!("unknown entity {entity}")))?;
            (Some(e), attr)
        }
        None => (None, name),
    };
    interp.attribute(&Inst::File(id), scope, attr)
}

/// The instances that reference `#id` (USEDIN): all of them for an empty
/// `role`, else those referencing it through attribute `role`, written
/// `SCHEMA.ENTITY.ATTRIBUTE` or `ENTITY.ATTRIBUTE`.
pub fn used_in<S: Population + ?Sized>(
    model: &Model<'_, S>,
    id: u64,
    role: &str,
) -> Result<Vec<u64>, EvalError> {
    let interp = Interp::new(model);
    interp.start(DEFAULT_FUEL, DEFAULT_STACK);
    let role = if role.is_empty() || role.matches('.').count() >= 2 {
        role.to_string()
    } else {
        format!("{}.{role}", model.ir.name)
    };
    let v = interp.builtin(
        "USEDIN",
        vec![Val::Inst(Inst::File(id)), Val::string(&role)],
    )?;
    let mut out = Vec::new();
    if let Val::Agg(a) = v.base() {
        collect(a, &mut out);
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

fn collect(a: &Agg, out: &mut Vec<u64>) {
    for item in &a.items {
        if let Some(Inst::File(id)) = item.as_inst() {
            out.push(*id);
        }
    }
}
