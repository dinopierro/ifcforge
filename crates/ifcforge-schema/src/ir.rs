// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The Schema IR: a resolved, language-neutral description of an EXPRESS
//! schema. It is the contract shared by every ifcforge runtime and code
//! generator, in any language.
//!
//! Design rules:
//! - Every reference to a type or entity is resolved to a numeric id (an
//!   index into [`SchemaIr::types`] or [`SchemaIr::entities`]); the name is
//!   repeated only to keep the JSON readable.
//! - Types and entities are sorted by upper-case name, so ids are stable for
//!   a given schema and lookups by name are binary searches (no hash maps to
//!   build at load time).
//! - [`Entity::layout`] gives the complete, inherited attribute order used by
//!   STEP Part 21 instances, so a reader never walks the hierarchy.
//! - Rules, functions and derived expressions keep their syntax tree, ready
//!   for an EXPRESS interpreter.

use ifcforge_express::ast;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// Identifies the JSON document type.
pub const FORMAT_NAME: &str = "ifcforge-schema-ir";
/// Incremented on every incompatible change of the IR layout.
pub const FORMAT_VERSION: u32 = 1;

pub type TypeId = u32;
pub type EntityId = u32;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SchemaIr {
    pub format: String,
    pub format_version: u32,
    /// Schema name as declared, e.g. `IFC4X3_ADD2`.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Defined types, enumerations and selects. `TypeId` = index.
    pub types: Vec<DefinedType>,
    /// Entities. `EntityId` = index.
    pub entities: Vec<Entity>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constants: Vec<ast::Constant>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<ast::FunctionDecl>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub procedures: Vec<ast::ProcedureDecl>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<ast::RuleDecl>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtype_constraints: Vec<SubtypeConstraint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interfaces: Vec<ast::Interface>,
    /// Names given with `AS` to items interfaced from other schemas. The IR
    /// keeps original names; each alias resolves to one of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<NameAlias>,
}

/// `alias` is another name for the item named `target` in this IR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameAlias {
    pub alias: String,
    pub target: String,
}

impl SchemaIr {
    /// Looks a defined type up by name or `AS` alias (case-insensitive).
    pub fn type_by_name(&self, name: &str) -> Option<&DefinedType> {
        find_by_name(&self.types, name, |t| &t.name).or_else(|| {
            let a = self
                .aliases
                .iter()
                .find(|a| a.alias.eq_ignore_ascii_case(name))?;
            find_by_name(&self.types, &a.target, |t| &t.name)
        })
    }

    /// Looks an entity up by name or `AS` alias (case-insensitive).
    pub fn entity_by_name(&self, name: &str) -> Option<&Entity> {
        find_by_name(&self.entities, name, |e| &e.name).or_else(|| {
            let a = self
                .aliases
                .iter()
                .find(|a| a.alias.eq_ignore_ascii_case(name))?;
            find_by_name(&self.entities, &a.target, |e| &e.name)
        })
    }

    pub fn entity(&self, id: EntityId) -> &Entity {
        &self.entities[id as usize]
    }

    pub fn defined_type(&self, id: TypeId) -> &DefinedType {
        &self.types[id as usize]
    }

    /// `true` if `entity` is `ancestor` or one of its (transitive) subtypes.
    pub fn is_subtype_of(&self, entity: EntityId, ancestor: EntityId) -> bool {
        let mut seen = vec![false; self.entities.len()];
        let mut stack = vec![entity];
        while let Some(e) = stack.pop() {
            if e == ancestor {
                return true;
            }
            match seen.get_mut(e as usize) {
                Some(v) if !*v => *v = true,
                _ => continue,
            }
            stack.extend(self.entities[e as usize].supertypes.iter().map(|s| s.id));
        }
        false
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// Loads an IR from JSON. The IR may come from anywhere: its format is
    /// checked and every internal reference is validated, so that the
    /// accessors of a loaded IR can never index out of range.
    pub fn from_json(json: &str) -> Result<Self, IrError> {
        let ir: Self = serde_json::from_str(json).map_err(IrError::Json)?;
        if ir.format != FORMAT_NAME {
            return Err(IrError::Invalid(format!(
                "not an ifcforge Schema IR: format '{}'",
                ir.format
            )));
        }
        if ir.format_version != FORMAT_VERSION {
            return Err(IrError::Invalid(format!(
                "unsupported format version {} (expected {FORMAT_VERSION})",
                ir.format_version
            )));
        }
        ir.validate().map_err(IrError::Invalid)?;
        Ok(ir)
    }

    /// Checks ids, names and the acyclicity of the inheritance graph.
    fn validate(&self) -> Result<(), String> {
        let (nt, ne) = (self.types.len(), self.entities.len());
        let entity = |r: &EntityRef| -> Result<(), String> {
            match self.entities.get(r.id as usize) {
                Some(e) if e.name == r.name => Ok(()),
                _ => Err(format!("invalid entity reference {} '{}'", r.id, r.name)),
            }
        };
        let origin = |o: &AttributeOrigin| -> Result<(), String> {
            if (o.entity as usize) < ne {
                Ok(())
            } else {
                Err(format!("invalid attribute origin {}", o.entity))
            }
        };
        fn ty(t: &TypeRef, ir: &SchemaIr, depth: u32) -> Result<(), String> {
            if depth > 64 {
                return Err("type nested too deeply".into());
            }
            match t {
                TypeRef::Defined { id, name } => match ir.types.get(*id as usize) {
                    Some(d) if &d.name == name => Ok(()),
                    _ => Err(format!("invalid type reference {id} '{name}'")),
                },
                TypeRef::Entity { id, name } => match ir.entities.get(*id as usize) {
                    Some(e) if &e.name == name => Ok(()),
                    _ => Err(format!("invalid entity reference {id} '{name}'")),
                },
                TypeRef::Aggregation(a) => ty(&a.element, ir, depth + 1),
                TypeRef::Aggregate { of, .. } => ty(of, ir, depth + 1),
                _ => Ok(()),
            }
        }
        fn sup(e: &SupertypeExpr, ir: &SchemaIr, depth: u32) -> Result<(), String> {
            if depth > 64 {
                return Err("supertype expression nested too deeply".into());
            }
            match e {
                SupertypeExpr::Entity(r) => match ir.entities.get(r.id as usize) {
                    Some(x) if x.name == r.name => Ok(()),
                    _ => Err(format!("invalid entity reference {} '{}'", r.id, r.name)),
                },
                SupertypeExpr::OneOf(v) | SupertypeExpr::And(v) | SupertypeExpr::AndOr(v) => {
                    v.iter().try_for_each(|x| sup(x, ir, depth + 1))
                }
            }
        }
        for (i, t) in self.types.iter().enumerate() {
            if t.id as usize != i {
                return Err(format!("type '{}' has id {} at index {i}", t.name, t.id));
            }
            match &t.underlying {
                Underlying::Alias { ty: a, ultimate } => {
                    ty(a, self, 0)?;
                    ty(ultimate, self, 0)?;
                }
                Underlying::Enumeration { based_on, .. } => {
                    if based_on.is_some_and(|b| b as usize >= nt) {
                        return Err(format!("type '{}' is based on an invalid type", t.name));
                    }
                }
                Underlying::Select {
                    based_on,
                    items,
                    leaves,
                    ..
                } => {
                    if based_on.is_some_and(|b| b as usize >= nt) {
                        return Err(format!("type '{}' is based on an invalid type", t.name));
                    }
                    items
                        .iter()
                        .chain(leaves)
                        .try_for_each(|x| ty(x, self, 0))?;
                }
            }
        }
        for (i, e) in self.entities.iter().enumerate() {
            if e.id as usize != i {
                return Err(format!("entity '{}' has id {} at index {i}", e.name, e.id));
            }
            e.supertypes
                .iter()
                .chain(&e.subtypes)
                .try_for_each(entity)?;
            if let Some(c) = &e.supertype_constraint {
                sup(c, self, 0)?;
            }
            for a in &e.explicit {
                ty(&a.ty, self, 0)?;
                a.redeclares.as_ref().map_or(Ok(()), origin)?;
            }
            for a in &e.derived {
                ty(&a.ty, self, 0)?;
                a.redeclares.as_ref().map_or(Ok(()), origin)?;
            }
            for a in &e.inverse {
                entity(&a.entity)?;
                a.redeclares.as_ref().map_or(Ok(()), origin)?;
            }
            for s in &e.layout {
                ty(&s.ty, self, 0)?;
                origin(&s.origin)?;
            }
        }
        for c in &self.subtype_constraints {
            entity(&c.entity)?;
            c.total_over.iter().try_for_each(entity)?;
            if let Some(x) = &c.expr {
                sup(x, self, 0)?;
            }
        }
        // Inheritance must be acyclic (Kahn's algorithm over supertypes).
        let mut pending: Vec<usize> = self.entities.iter().map(|e| e.supertypes.len()).collect();
        let mut ready: Vec<usize> = (0..ne).filter(|&i| pending[i] == 0).collect();
        let mut done = 0;
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); ne];
        for (i, e) in self.entities.iter().enumerate() {
            for s in &e.supertypes {
                children[s.id as usize].push(i);
            }
        }
        while let Some(i) = ready.pop() {
            done += 1;
            for &c in &children[i] {
                pending[c] -= 1;
                if pending[c] == 0 {
                    ready.push(c);
                }
            }
        }
        if done != ne {
            return Err("the inheritance graph contains a cycle".into());
        }
        Ok(())
    }
}

/// Error loading a Schema IR.
#[derive(Debug)]
pub enum IrError {
    Json(serde_json::Error),
    Invalid(String),
}

impl std::fmt::Display for IrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IrError::Json(e) => write!(f, "invalid JSON: {e}"),
            IrError::Invalid(m) => write!(f, "invalid Schema IR: {m}"),
        }
    }
}

impl std::error::Error for IrError {}

/// Case-insensitive ordering used to sort and search names.
pub fn cmp_names(a: &str, b: &str) -> Ordering {
    a.bytes()
        .map(|c| c.to_ascii_uppercase())
        .cmp(b.bytes().map(|c| c.to_ascii_uppercase()))
}

fn find_by_name<'a, T>(items: &'a [T], name: &str, key: impl Fn(&T) -> &String) -> Option<&'a T> {
    items
        .binary_search_by(|item| cmp_names(key(item), name))
        .ok()
        .map(|i| &items[i])
}

// ---------------------------------------------------------------------------
// Type references
// ---------------------------------------------------------------------------

/// A resolved type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TypeRef {
    Binary {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<Width>,
    },
    Boolean,
    Integer,
    Logical,
    Number,
    Real {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        precision: Option<Bound>,
    },
    String {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<Width>,
    },
    /// A defined type, enumeration or select.
    Defined {
        id: TypeId,
        name: String,
    },
    Entity {
        id: EntityId,
        name: String,
    },
    Aggregation(Box<Aggregation>),
    /// `GENERIC [: label]` (function parameters only).
    Generic {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// `GENERIC_ENTITY [: label]` (function parameters only).
    GenericEntity {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// `AGGREGATE [: label] OF ...` (function parameters only).
    Aggregate {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        of: Box<TypeRef>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Aggregation {
    pub aggregation: ast::AggregationKind,
    pub lower: Bound,
    pub upper: Bound,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unique: bool,
    pub element: TypeRef,
}

/// A bound, width or precision. Almost always a constant; kept as an
/// expression when it depends on values known only at run time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bound {
    Fixed(i64),
    /// `?`
    Unbounded,
    Expr(Box<ast::Expr>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Width {
    pub width: Bound,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fixed: bool,
}

/// A named reference to an entity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityRef {
    pub id: EntityId,
    pub name: String,
}

// ---------------------------------------------------------------------------
// Defined types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DefinedType {
    pub id: TypeId,
    pub name: String,
    pub underlying: Underlying,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub where_rules: Vec<ast::DomainRule>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Underlying {
    /// `TYPE t = <type>`. `ultimate` follows chains of defined types down to
    /// the first type that is not a plain alias (simple, aggregation,
    /// enumeration, select or entity).
    Alias { ty: TypeRef, ultimate: TypeRef },
    Enumeration {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        extensible: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        based_on: Option<TypeId>,
        /// Items declared here.
        items: Vec<String>,
        /// Items of the whole `BASED_ON` chain followed by `items`.
        all_items: Vec<String>,
    },
    Select {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        extensible: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        generic_entity: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        based_on: Option<TypeId>,
        /// Items declared here (entities or defined types).
        items: Vec<TypeRef>,
        /// Every non-select type reachable through this select (and its
        /// `BASED_ON` chain), de-duplicated, in first-seen order.
        leaves: Vec<TypeRef>,
    },
}

// ---------------------------------------------------------------------------
// Entities
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entity {
    pub id: EntityId,
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_abstract: bool,
    /// Interfaced from another schema with `REFERENCE FROM` only: usable
    /// as the type of attributes, but not independently instantiable
    /// (ISO 10303-11, 11.4.2).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub referenced_only: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supertypes: Vec<EntityRef>,
    /// Direct subtypes, sorted by id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtypes: Vec<EntityRef>,
    /// `SUPERTYPE OF (...)` constraint among the subtypes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supertype_constraint: Option<SupertypeExpr>,
    /// Explicit attributes declared in this entity, redeclarations included.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub explicit: Vec<ExplicitAttribute>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub derived: Vec<DerivedAttribute>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inverse: Vec<InverseAttribute>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unique: Vec<ast::UniqueRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub where_rules: Vec<ast::DomainRule>,
    /// All explicit attributes of the entity, inherited ones first, in the
    /// order of a STEP Part 21 instance (ISO 10303-21, 12.2.5).
    pub layout: Vec<Slot>,
}

/// Where an attribute was originally declared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttributeOrigin {
    pub entity: EntityId,
    pub attribute: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExplicitAttribute {
    /// Visible name (the new name if `RENAMED`).
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    pub ty: TypeRef,
    /// Set for `SELF\entity.attribute` redeclarations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redeclares: Option<AttributeOrigin>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DerivedAttribute {
    pub name: String,
    pub ty: TypeRef,
    pub expr: ast::Expr,
    /// Set when the derived attribute redeclares an inherited explicit one
    /// (it is then written as `*` in Part 21 instances).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redeclares: Option<AttributeOrigin>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InverseAttribute {
    pub name: String,
    /// `SET`/`BAG` and bounds; absent for a single-valued inverse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aggregate: Option<InverseAggregate>,
    /// The entity that holds the forward reference.
    pub entity: EntityRef,
    /// The forward attribute in `entity` (or in the entity named by an
    /// explicit `FOR entity.attribute` qualifier).
    pub for_attribute: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redeclares: Option<AttributeOrigin>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InverseAggregate {
    pub aggregation: ast::AggregationKind,
    pub lower: Bound,
    pub upper: Bound,
}

/// One position of a Part 21 entity instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    /// Name visible in this entity (after any `RENAMED`).
    pub name: String,
    /// Where the attribute was first declared.
    pub origin: AttributeOrigin,
    /// The most specific type, after redeclarations.
    pub ty: TypeRef,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    /// Redeclared as derived in this entity or a supertype: the value is
    /// written as `*` in Part 21.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub derived: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", content = "operands", rename_all = "snake_case")]
pub enum SupertypeExpr {
    Entity(EntityRef),
    OneOf(Vec<SupertypeExpr>),
    And(Vec<SupertypeExpr>),
    AndOr(Vec<SupertypeExpr>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtypeConstraint {
    pub name: String,
    pub entity: EntityRef,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub abstract_supertype: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub total_over: Vec<EntityRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expr: Option<SupertypeExpr>,
}
