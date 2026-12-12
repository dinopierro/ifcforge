// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The ifcforge model runtime: an SDAI-style API (ISO 10303-22) over IFC
//! and any EXPRESS-defined population.
//!
//! ```no_run
//! use ifcforge_model::{Model, OpenOptions, SchemaLibrary, Value};
//!
//! let mut schemas = SchemaLibrary::new("schemas");
//! let mut model = Model::open("house.ifc", &mut schemas, OpenOptions::default())?;
//! for id in model.instances_of("IfcWall", true)? {
//!     let name = model.get(id, "Name")?;
//!     println!("#{id} {name:?}");
//! }
//! let wall = model.instances_of("IfcWall", true)?[0];
//! model.set(wall, "Name", Value::String("Renamed".into()))?;
//! let report = model.validate(true)?;
//! println!("valid: {}", report.is_valid());
//! model.save("house-edited.ifc")?;
//! # Ok::<(), ifcforge_model::ModelError>(())
//! ```
//!
//! Everything comes from the schema: no IFC release is special. Memory
//! stays bounded: the file is indexed (16 bytes per instance, spilled
//! beyond the budget), instances are decoded on demand, and edits are kept
//! as Part 21 text in a log that spills too.

mod aggregates;
mod dictionary;
pub mod federate;
pub mod migrate;
mod model;
mod schemas;
mod time;
mod types;
pub mod xml;
pub mod zipped;

pub use dictionary::{EntityInfo, GlobalRuleInfo, TypeInfo, TypeKind};
pub use ifcforge_eval::{Outcome, RuleFailure, RuleKind, RuleReport};
pub use ifcforge_schema::{SchemaIr, TypeRef};
pub use ifcforge_step::{Binary, Header, Instance, InstanceBody, Record, Value};
pub use model::{
    AttributeInfo, AttributeKind, Model, ModelValidation, OpenOptions, Query, Section, Source,
    WriteProgress,
};
pub use schemas::{SchemaLibrary, compile_express};

/// What went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelError {
    /// Reading or writing bytes.
    Io(String),
    /// The file cannot be read (format, ISO 10303-21 in strict mode).
    Read(String),
    /// The schema is unknown, unavailable or does not declare a name.
    Schema(String),
    /// No such instance.
    NotFound(String),
    /// An instance cannot be decoded.
    Decode(String),
    /// A value does not fit the attribute, or the operation is not allowed.
    Value(String),
    /// Evaluating a derived or inverse attribute failed.
    Eval(String),
}

impl std::fmt::Display for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (kind, m) = match self {
            ModelError::Io(m) => ("i/o", m),
            ModelError::Read(m) => ("read", m),
            ModelError::Schema(m) => ("schema", m),
            ModelError::NotFound(m) => ("not found", m),
            ModelError::Decode(m) => ("decode", m),
            ModelError::Value(m) => ("value", m),
            ModelError::Eval(m) => ("evaluation", m),
        };
        write!(f, "{kind}: {m}")
    }
}

impl std::error::Error for ModelError {}

impl ModelError {
    /// A stable numeric code, for the C API.
    pub fn code(&self) -> i32 {
        match self {
            ModelError::Io(_) => 1,
            ModelError::Read(_) => 2,
            ModelError::Schema(_) => 3,
            ModelError::NotFound(_) => 4,
            ModelError::Decode(_) => 5,
            ModelError::Value(_) => 6,
            ModelError::Eval(_) => 7,
        }
    }
}
