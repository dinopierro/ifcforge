// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Compiles EXPRESS schemas into the ifcforge **Schema IR**, the resolved,
//! language-neutral description of a schema that drives every ifcforge
//! runtime and code generator.
//!
//! ```
//! let src = "SCHEMA demo;
//!   ENTITY base ABSTRACT SUPERTYPE; name : STRING; END_ENTITY;
//!   ENTITY wall SUBTYPE OF (base); height : REAL; END_ENTITY;
//! END_SCHEMA;";
//! let ir = ifcforge_schema::compile_source(src).unwrap();
//! let wall = ir.entity_by_name("WALL").unwrap();
//! let names: Vec<_> = wall.layout.iter().map(|s| s.name.as_str()).collect();
//! assert_eq!(names, ["name", "height"]);
//! ```

mod check;
pub mod compile;
mod instantiation;
mod interface;
pub mod ir;
pub mod registry;

pub use compile::{Diagnostic, compile, compile_in, compile_with};
pub use ifcforge_express::{ParseOptions, Warning};
pub use ir::*;

/// Errors of [`compile_source`].
#[derive(Debug)]
pub enum CompileError {
    Parse(ifcforge_express::Error),
    Semantic(Vec<Diagnostic>),
    /// The source declares several schemas and none of them is the only
    /// one not interfaced by the others: name it with
    /// [`compile_source_schema`].
    AmbiguousSchema(Vec<String>),
    /// The source declares no schema.
    NoSchema,
}

impl CompileError {
    /// Formats every error as `line:column: message`, one per line.
    pub fn display_with(&self, source: &str) -> String {
        match self {
            CompileError::Parse(e) => e.display_with(source),
            CompileError::Semantic(diags) => diags
                .iter()
                .map(|d| d.display_with(source))
                .collect::<Vec<_>>()
                .join("\n"),
            CompileError::AmbiguousSchema(names) => {
                format!(
                    "source declares several top-level schemas ({}): choose one",
                    names.join(", ")
                )
            }
            CompileError::NoSchema => "source declares no schema".to_owned(),
        }
    }
}

/// Parses and compiles an EXPRESS source strictly (ISO 10303-11). With
/// several schemas, compiles the one that no other schema interfaces,
/// resolving its `USE FROM` / `REFERENCE FROM` against the others.
pub fn compile_source(source: &str) -> Result<SchemaIr, CompileError> {
    compile_source_with(source, ParseOptions::default()).map(|(ir, _)| ir)
}

/// Like [`compile_source`], with options. With
/// [`ParseOptions::lenient`], syntax deviations and errors inside
/// expressions are returned as warnings alongside the IR.
pub fn compile_source_with(
    source: &str,
    options: ParseOptions,
) -> Result<(SchemaIr, Vec<Warning>), CompileError> {
    compile_source_schema(source, None, options)
}

/// Like [`compile_source_with`], compiling the schema named `schema` (or
/// the top-level schema when `None`).
pub fn compile_source_schema(
    source: &str,
    schema: Option<&str>,
    options: ParseOptions,
) -> Result<(SchemaIr, Vec<Warning>), CompileError> {
    let parsed = ifcforge_express::parse_with(source, options).map_err(CompileError::Parse)?;
    let name = match schema {
        Some(n) => n.to_owned(),
        None => top_level_schema(&parsed.syntax)?,
    };
    let (ir, semantic) = compile::compile_in(&parsed.syntax, &name, options.lenient)
        .map_err(CompileError::Semantic)?;
    let mut warnings = parsed.warnings;
    warnings.extend(semantic.into_iter().map(|d| Warning {
        message: d.message,
        span: d.span,
    }));
    warnings.sort_by_key(|w| w.span.start);
    Ok((ir, warnings))
}

/// The only schema of `syntax` that no other schema interfaces.
pub fn top_level_schema(syntax: &ifcforge_express::ast::Syntax) -> Result<String, CompileError> {
    let tops: Vec<String> = syntax
        .schemas
        .iter()
        .filter(|s| {
            !syntax.schemas.iter().any(|o| {
                o.interfaces
                    .iter()
                    .any(|i| i.schema.name.eq_ignore_ascii_case(&s.name.name))
            })
        })
        .map(|s| s.name.name.clone())
        .collect();
    match tops.as_slice() {
        [one] => Ok(one.clone()),
        [] if syntax.schemas.is_empty() => Err(CompileError::NoSchema),
        // Every schema is interfaced by another (a cycle) or several are
        // independent: the caller must choose.
        _ => Err(CompileError::AmbiguousSchema(
            syntax.schemas.iter().map(|s| s.name.name.clone()).collect(),
        )),
    }
}
