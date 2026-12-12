// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! EXPRESS evaluator (ISO 10303-11): expressions, statements, functions
//! and procedures, built-in functions, derived and inverse attributes, and
//! the rules of a schema (WHERE, UNIQUE, inverse cardinalities, unique
//! aggregate elements, global rules), run on a Part 21
//! population read by `ifcforge-step` and typed by the Schema IR.

mod api;
mod builtins;
mod fast;
mod interp;
mod like;
mod model;
mod rules;
mod val;

pub use api::{attribute, meets_type_rules, used_in};
pub use interp::{DEFAULT_FUEL, DEFAULT_STACK, EvalError};
pub use like::like;
pub use model::{Model, ReverseIndex};
pub use rules::{
    Outcome, RuleFailure, RuleKind, RuleOptions, RulePhase, RuleProgress, RuleReport,
    check_instance, check_rules,
};
pub use val::{Agg, AggKind, Inst, LocalInst, Logical, Val};
