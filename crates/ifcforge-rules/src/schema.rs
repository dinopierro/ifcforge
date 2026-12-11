// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Questions on the schema the steps ask.

use ifcforge_schema::{DefinedType, SchemaIr, TypeRef, Underlying};

/// Whether values of a type can be (or hold) entity instances.
pub(crate) fn refers_to_instances(ir: &SchemaIr, ty: &TypeRef, depth: u32) -> bool {
    if depth > 32 {
        return false;
    }
    match ty {
        TypeRef::Entity { .. } => true,
        TypeRef::Aggregation(a) => refers_to_instances(ir, &a.element, depth + 1),
        TypeRef::Defined { id, .. } => defined(ir, ir.defined_type(*id), depth + 1),
        _ => false,
    }
}

fn defined(ir: &SchemaIr, t: &DefinedType, depth: u32) -> bool {
    match &t.underlying {
        Underlying::Alias { ty, .. } => refers_to_instances(ir, ty, depth),
        Underlying::Enumeration { .. } => false,
        Underlying::Select { items, .. } => items.iter().any(|i| refers_to_instances(ir, i, depth)),
    }
}
