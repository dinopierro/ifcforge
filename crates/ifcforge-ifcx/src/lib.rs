// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! IFC5 (IFCX), the JSON format of the IFC5 development of buildingSMART
//! (`ifcx_alpha`, github.com/buildingSMART/IFC5-development). It is not
//! based on EXPRESS: a file is a header, the schemas it imports (by URI)
//! and declares, and a list of nodes. A node has a `path` (a UUID),
//! `children` (named nodes below it: the tree of the project), `inherits`
//! (nodes whose data it takes: a type, a material, a style) and
//! `attributes` (namespaced values: `bsi::ifc::class`,
//! `bsi::ifc::prop::Name`, `usd::usdgeom::mesh`, `usd::xformop`...).
//! Several files are layers: the nodes of a later layer add to those of
//! the same path in earlier ones, and win where both say something.
//!
//! The format is still changing; this crate follows the published alpha
//! schemas and the buildingSMART examples.

pub mod ids;
mod json;
pub mod read;
pub mod scan;
pub mod write;

pub use read::{
    Composed, ReadError, ReadSummary, SCHEMA, check_note, compose, is_ifcx, is_ifcx_source,
    read_ifcx, summary_text, to_step,
};
pub use write::{IMPORTS, WriteOptions, WriteSummary, write_ifcx};
