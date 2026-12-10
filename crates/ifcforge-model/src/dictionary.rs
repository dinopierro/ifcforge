// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The schema as data (the SDAI dictionary): its entities, defined types
//! and global rules, for tools that discover a schema at run time.

use ifcforge_schema::Underlying;

use crate::model::AttributeInfo;
use crate::{Model, ModelError};

/// An entity of the schema.
#[derive(Debug, Clone, PartialEq)]
pub struct EntityInfo {
    pub name: String,
    pub is_abstract: bool,
    /// Direct supertypes and subtypes.
    pub supertypes: Vec<String>,
    pub subtypes: Vec<String>,
    /// Every attribute, inherited ones included ([`Model::attributes`]).
    pub attributes: Vec<AttributeInfo>,
    /// Labels of the WHERE rules declared in the entity.
    pub where_rules: Vec<String>,
    /// UNIQUE rules declared in the entity: label and attributes.
    pub unique_rules: Vec<(String, Vec<String>)>,
}

/// What a defined type is.
#[derive(Debug, Clone, PartialEq)]
pub enum TypeKind {
    /// `TYPE t = <type>`, in EXPRESS-like notation.
    Defined(String),
    /// Every item, `BASED_ON` chain included.
    Enumeration(Vec<String>),
    /// Every member type, `BASED_ON` chain included.
    Select(Vec<String>),
}

/// A defined type of the schema.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeInfo {
    pub name: String,
    pub kind: TypeKind,
    pub where_rules: Vec<String>,
}

/// A global rule of the schema.
#[derive(Debug, Clone, PartialEq)]
pub struct GlobalRuleInfo {
    pub name: String,
    /// The entities it applies to (`FOR` list).
    pub entities: Vec<String>,
    pub where_rules: Vec<String>,
}

fn label(l: &Option<ifcforge_express::ast::Ident>, k: usize) -> String {
    l.as_ref()
        .map_or_else(|| format!("#{}", k + 1), |i| i.name.clone())
}

impl Model {
    /// The names of every entity of the schema.
    pub fn schema_entity_names(&self) -> Vec<String> {
        self.schema()
            .entities
            .iter()
            .map(|e| e.name.clone())
            .collect()
    }

    /// The names of every defined type, enumeration and select of the
    /// schema.
    pub fn schema_type_names(&self) -> Vec<String> {
        self.schema().types.iter().map(|t| t.name.clone()).collect()
    }

    /// Entity `name` of the schema.
    pub fn entity_info(&self, name: &str) -> Result<EntityInfo, ModelError> {
        let ir = self.schema();
        let e = ir.entity(self.entity_id(name)?);
        Ok(EntityInfo {
            name: e.name.clone(),
            is_abstract: e.is_abstract,
            supertypes: e
                .supertypes
                .iter()
                .map(|s| ir.entity(s.id).name.clone())
                .collect(),
            subtypes: e
                .subtypes
                .iter()
                .map(|s| ir.entity(s.id).name.clone())
                .collect(),
            attributes: self.attributes(&e.name)?,
            where_rules: e
                .where_rules
                .iter()
                .enumerate()
                .map(|(k, r)| label(&r.label, k))
                .collect(),
            unique_rules: e
                .unique
                .iter()
                .enumerate()
                .map(|(k, u)| {
                    let attrs = u
                        .attributes
                        .iter()
                        .map(|a| match &a.entity {
                            Some(q) => format!("SELF\\{}.{}", q.name, a.attribute.name),
                            None => a.attribute.name.clone(),
                        })
                        .collect();
                    (label(&u.label, k), attrs)
                })
                .collect(),
        })
    }

    /// Defined type, enumeration or select `name` of the schema.
    pub fn type_info(&self, name: &str) -> Result<TypeInfo, ModelError> {
        let ir = self.schema();
        let t = ir
            .type_by_name(name)
            .ok_or_else(|| ModelError::Schema(format!("{name} is not a type of {}", ir.name)))?;
        let kind = match &t.underlying {
            Underlying::Alias { ty, .. } => TypeKind::Defined(crate::types::type_text(ir, ty)),
            Underlying::Enumeration { all_items, .. } => TypeKind::Enumeration(all_items.clone()),
            Underlying::Select { .. } => {
                // Members declared through the BASED_ON chain.
                let mut members = Vec::new();
                let mut cur = Some(t.id);
                for _ in 0..64 {
                    let Some(id) = cur else { break };
                    let d = ir.defined_type(id);
                    let Underlying::Select {
                        items, based_on, ..
                    } = &d.underlying
                    else {
                        break;
                    };
                    for i in items {
                        members.push(crate::types::type_text(ir, i));
                    }
                    cur = *based_on;
                }
                TypeKind::Select(members)
            }
        };
        Ok(TypeInfo {
            name: t.name.clone(),
            kind,
            where_rules: t
                .where_rules
                .iter()
                .enumerate()
                .map(|(k, r)| label(&r.label, k))
                .collect(),
        })
    }

    /// The global rules of the schema.
    pub fn global_rules(&self) -> Vec<GlobalRuleInfo> {
        self.schema()
            .rules
            .iter()
            .map(|r| GlobalRuleInfo {
                name: r.name.name.clone(),
                entities: r.entities.iter().map(|e| e.name.clone()).collect(),
                where_rules: r
                    .where_rules
                    .iter()
                    .enumerate()
                    .map(|(k, w)| label(&w.label, k))
                    .collect(),
            })
            .collect()
    }
}
