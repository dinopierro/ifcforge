// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Which combinations of entity types can form one instance (ISO 10303-11,
//! 9.2.5 and Annex B).
//!
//! Annex B defines the instantiable *complex entity data types* by
//! expanding every supertype expression. Expanding is exponential in
//! `ANDOR`, so the set is never materialized: a candidate combination, such
//! as the partial entities of a Part 21 complex instance `#1=(A()B()C());`,
//! is checked directly against the same rules. The cost is linear in the
//! size of the combination and of the supertype expressions involved, with
//! no allocation proportional to the schema.

use crate::ir::{EntityId, SchemaIr, SupertypeExpr};

impl SchemaIr {
    /// `entity` and all its supertypes, sorted by id: the partial entities
    /// of a plain instance of `entity`.
    pub fn supertype_closure(&self, entity: EntityId) -> Vec<EntityId> {
        let mut out = Vec::new();
        let mut stack = vec![entity];
        while let Some(e) = stack.pop() {
            if (e as usize) < self.entities.len() && !out.contains(&e) {
                out.push(e);
                stack.extend(self.entities[e as usize].supertypes.iter().map(|s| s.id));
            }
        }
        out.sort_unstable();
        out
    }

    /// Whether a plain instance of `entity` is allowed.
    pub fn is_instantiable(&self, entity: EntityId) -> bool {
        self.check_combination(&self.supertype_closure(entity))
            .is_ok()
    }

    /// Checks that `entities` (in any order, duplicates ignored) are exactly
    /// the partial entities of one valid instance: closed under supertypes,
    /// connected, and satisfying `ABSTRACT`, every `SUPERTYPE OF`
    /// expression, every `SUBTYPE_CONSTRAINT` and `TOTAL_OVER`.
    pub fn check_combination(&self, entities: &[EntityId]) -> Result<(), String> {
        let mut set = entities.to_vec();
        set.sort_unstable();
        set.dedup();
        let Some(&last) = set.last() else {
            return Err("an instance needs at least one entity".into());
        };
        if last as usize >= self.entities.len() {
            return Err(format!("unknown entity id {last}"));
        }
        let has = |e: EntityId| set.binary_search(&e).is_ok();
        let name = |e: EntityId| self.entities[e as usize].name.as_str();

        for &e in &set {
            for s in &self.entities[e as usize].supertypes {
                if !has(s.id) {
                    return Err(format!("'{}' requires its supertype '{}'", name(e), s.name));
                }
            }
        }

        // One instance: the entities are linked through inheritance.
        let mut reached = vec![set[0]];
        let mut i = 0;
        while i < reached.len() {
            let ent = &self.entities[reached[i] as usize];
            for r in ent.supertypes.iter().chain(&ent.subtypes) {
                if has(r.id) && !reached.contains(&r.id) {
                    reached.push(r.id);
                }
            }
            i += 1;
        }
        if reached.len() != set.len() {
            let apart = set
                .iter()
                .find(|e| !reached.contains(e))
                .copied()
                .unwrap_or(last);
            return Err(format!(
                "'{}' and '{}' are not related and cannot form one instance",
                name(set[0]),
                name(apart)
            ));
        }

        for &e in &set {
            let ent = &self.entities[e as usize];
            if ent.is_abstract && !ent.subtypes.iter().any(|s| has(s.id)) {
                return Err(format!(
                    "'{}' is abstract: it needs one of its subtypes",
                    ent.name
                ));
            }
            if let Some(x) = &ent.supertype_constraint {
                self.satisfies(x, &has, 0)?;
            }
        }
        for c in &self.subtype_constraints {
            if !has(c.entity.id) {
                continue;
            }
            if let Some(x) = &c.expr {
                self.satisfies(x, &has, 0)?;
            }
            if !c.total_over.is_empty() && !c.total_over.iter().any(|t| has(t.id)) {
                let list: Vec<&str> = c.total_over.iter().map(|t| t.name.as_str()).collect();
                return Err(format!(
                    "'{}' must be one of {} (TOTAL_OVER of '{}')",
                    c.entity.name,
                    list.join(", "),
                    c.name
                ));
            }
        }
        Ok(())
    }

    /// Evaluates a supertype expression against the combination. Returns
    /// whether any entity of `x` is present, or why the combination is
    /// not allowed.
    fn satisfies(
        &self,
        x: &SupertypeExpr,
        has: &dyn Fn(EntityId) -> bool,
        depth: u32,
    ) -> Result<bool, String> {
        if depth > 64 {
            return Err("supertype expression nested too deeply".into());
        }
        let operands = |v: &[SupertypeExpr]| -> Result<Vec<bool>, String> {
            v.iter()
                .map(|o| self.satisfies(o, has, depth + 1))
                .collect()
        };
        Ok(match x {
            SupertypeExpr::Entity(r) => has(r.id),
            SupertypeExpr::OneOf(v) => {
                let present = operands(v)?;
                let chosen: Vec<String> = v
                    .iter()
                    .zip(&present)
                    .filter(|(_, p)| **p)
                    .map(|(o, _)| first_name(o))
                    .collect();
                if chosen.len() > 1 {
                    return Err(format!(
                        "{} cannot be combined (ONEOF)",
                        chosen
                            .iter()
                            .map(|n| format!("'{n}'"))
                            .collect::<Vec<_>>()
                            .join(" and ")
                    ));
                }
                chosen.len() == 1
            }
            SupertypeExpr::And(v) => {
                let present = operands(v)?;
                let any = present.iter().any(|p| *p);
                if any && !present.iter().all(|p| *p) {
                    let missing = v
                        .iter()
                        .zip(&present)
                        .find(|(_, p)| !**p)
                        .map(|(o, _)| first_name(o))
                        .unwrap_or_default();
                    return Err(format!("'{missing}' is required too (AND)"));
                }
                any
            }
            SupertypeExpr::AndOr(v) => operands(v)?.iter().any(|p| *p),
        })
    }
}

/// Name of the first entity of an expression, for messages.
fn first_name(x: &SupertypeExpr) -> String {
    match x {
        SupertypeExpr::Entity(r) => r.name.clone(),
        SupertypeExpr::OneOf(v) | SupertypeExpr::And(v) | SupertypeExpr::AndOr(v) => {
            v.first().map(first_name).unwrap_or_default()
        }
    }
}
