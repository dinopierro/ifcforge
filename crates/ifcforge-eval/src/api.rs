// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Evaluation entry points for programs (the model runtime, bindings):
//! the value of any attribute of an instance (explicit, derived or
//! inverse) and the instances that use an instance.

use ifcforge_step::Population;

use ifcforge_schema::{TypeId, TypeRef, Underlying};

use crate::interp::{DEFAULT_FUEL, DEFAULT_STACK, Env, EvalError, Interp};
use crate::model::Model;
use crate::val::{Agg, Inst, Logical, Val};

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

/// Whether `value` (a plain value: integer, real, string...) meets the
/// WHERE rules of defined type `t` and of the defined types it is declared
/// as: `false` when a rule gives FALSE or cannot be evaluated, `true` when
/// each gives TRUE or UNKNOWN.
pub fn meets_type_rules<S: Population + ?Sized>(
    model: &Model<'_, S>,
    t: TypeId,
    value: &Val,
) -> bool {
    let ir = model.ir;
    let interp = Interp::new(model);
    let mut t = t;
    for _ in 0..32 {
        let Some(d) = ir.types.get(t as usize) else {
            return false;
        };
        let this = Val::Defined(t, std::rc::Rc::new(value.clone()));
        for rule in &d.where_rules {
            interp.start(DEFAULT_FUEL, DEFAULT_STACK);
            let mut env = Env::new(Some(this.clone()), None);
            match interp.eval(&rule.expr, &mut env) {
                Ok(v) => match v.base() {
                    Val::Logical(Logical::False) => return false,
                    Val::Logical(_) | Val::Indet => {}
                    _ => return false,
                },
                Err(_) => return false,
            }
        }
        match &d.underlying {
            Underlying::Alias {
                ty: TypeRef::Defined { id, .. },
                ..
            } => t = *id,
            _ => return true,
        }
    }
    false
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
