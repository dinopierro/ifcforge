// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Types of the schema in EXPRESS-like notation, for descriptions.

use ifcforge_express::ast::AggregationKind;
use ifcforge_schema::{Bound, InverseAttribute, SchemaIr, TypeRef};

fn bound(b: &Bound) -> String {
    match b {
        Bound::Fixed(n) => n.to_string(),
        Bound::Unbounded => "?".into(),
        Bound::Expr(_) => "<expr>".into(),
    }
}

fn kind(k: &AggregationKind) -> &'static str {
    match k {
        AggregationKind::Array => "ARRAY",
        AggregationKind::Bag => "BAG",
        AggregationKind::List => "LIST",
        AggregationKind::Set => "SET",
    }
}

/// `IfcLabel`, `LIST [1:?] OF IfcCartesianPoint`, `STRING(22) FIXED`.
pub(crate) fn type_text(ir: &SchemaIr, t: &TypeRef) -> String {
    let _ = ir;
    match t {
        TypeRef::Binary { width } => match width {
            Some(w) => format!(
                "BINARY({}){}",
                bound(&w.width),
                if w.fixed { " FIXED" } else { "" }
            ),
            None => "BINARY".into(),
        },
        TypeRef::Boolean => "BOOLEAN".into(),
        TypeRef::Integer => "INTEGER".into(),
        TypeRef::Logical => "LOGICAL".into(),
        TypeRef::Number => "NUMBER".into(),
        TypeRef::Real { precision } => match precision {
            Some(p) => format!("REAL({})", bound(p)),
            None => "REAL".into(),
        },
        TypeRef::String { width } => match width {
            Some(w) => format!(
                "STRING({}){}",
                bound(&w.width),
                if w.fixed { " FIXED" } else { "" }
            ),
            None => "STRING".into(),
        },
        TypeRef::Defined { name, .. } | TypeRef::Entity { name, .. } => name.clone(),
        TypeRef::Aggregation(a) => format!(
            "{} [{}:{}] OF {}{}{}",
            kind(&a.aggregation),
            bound(&a.lower),
            bound(&a.upper),
            if a.optional { "OPTIONAL " } else { "" },
            if a.unique { "UNIQUE " } else { "" },
            type_text(ir, &a.element)
        ),
        TypeRef::Generic { .. } => "GENERIC".into(),
        TypeRef::GenericEntity { .. } => "GENERIC_ENTITY".into(),
        TypeRef::Aggregate { of, .. } => format!("AGGREGATE OF {}", type_text(ir, of)),
    }
}

/// `SET [0:?] OF IfcRelDefinesByProperties FOR RelatedObjects`.
pub(crate) fn inverse_text(inv: &InverseAttribute) -> String {
    match &inv.aggregate {
        Some(a) => format!(
            "{} [{}:{}] OF {} FOR {}",
            kind(&a.aggregation),
            bound(&a.lower),
            bound(&a.upper),
            inv.entity.name,
            inv.for_attribute
        ),
        None => format!("{} FOR {}", inv.entity.name, inv.for_attribute),
    }
}
