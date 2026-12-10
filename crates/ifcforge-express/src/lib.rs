// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Lexer and parser for EXPRESS, the data modelling language of
//! ISO 10303-11:2004 used to define IFC and every other STEP schema.
//!
//! ```
//! let syntax = ifcforge_express::parse(
//!     "SCHEMA demo; ENTITY point; x, y : REAL; END_ENTITY; END_SCHEMA;",
//! ).unwrap();
//! assert_eq!(syntax.schemas[0].name.name, "demo");
//! ```
//!
//! The parser accepts the full grammar of Annex A, including functions,
//! procedures, rules and subtype constraints, and never panics on malformed
//! input: every problem is reported as an [`Error`] with its position.

pub mod ast;
pub mod error;
pub mod lexer;
pub mod parser;
pub mod span;

pub use error::{Error, ErrorKind};
pub use parser::{ParseOptions, Parsed, Warning, parse, parse_with};
pub use span::{LineCol, LineIndex, Span};
