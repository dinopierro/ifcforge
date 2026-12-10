// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Registry of every IFC schema version ifcforge knows about, from IFC 1.5.1
//! to the IFC 4.4 previews, and resolution of the `FILE_SCHEMA` names found
//! in IFC files.
//!
//! The registry is `schemas.tsv` at the root of this crate, embedded at
//! build time; `scripts/fetch-schemas.sh` reads the same file.

use std::sync::OnceLock;

const MANIFEST: &str = include_str!("../schemas.tsv");

/// Lifecycle of a schema release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    /// The latest official release of its line (IFC2x3 TC1, IFC4 ADD2 TC1, IFC4.3 ADD2).
    Current,
    /// An official release superseded by a later addendum or corrigendum.
    Retired,
    /// An early official release (IFC 1.x, 2.0, 2x, 2x2).
    Historic,
    /// Alpha, beta or release candidate, published before a final release.
    Candidate,
    /// A schema extending IFC for a project or domain (not an official release).
    Extension,
    /// A development snapshot or preview of a future release.
    Development,
}

impl Status {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "current" => Status::Current,
            "retired" => Status::Retired,
            "historic" => Status::Historic,
            "candidate" => Status::Candidate,
            "extension" => Status::Extension,
            "development" => Status::Development,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Status::Current => "current",
            Status::Retired => "retired",
            Status::Historic => "historic",
            Status::Candidate => "candidate",
            Status::Extension => "extension",
            Status::Development => "development",
        }
    }
}

/// One schema of the registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaEntry {
    /// Unique id; the local file is `schemas/<id>.exp`.
    pub id: &'static str,
    /// Name declared by `SCHEMA` in the EXPRESS file.
    pub express: &'static str,
    /// `FILE_SCHEMA` names for which this schema is the exact match.
    pub identifiers: Vec<&'static str>,
    /// `FILE_SCHEMA` names of unpublished schemas for which this is the
    /// closest available substitute.
    pub approximates: Vec<&'static str>,
    pub status: Status,
    /// The published file has defects (syntax deviations from ISO 10303-11
    /// or errors inside rules and functions): compile it with
    /// [`crate::ParseOptions::lenient`], which reports them as warnings.
    pub lenient: bool,
    pub release: &'static str,
    pub sha256: &'static str,
    pub url: &'static str,
}

impl SchemaEntry {
    /// File name of the schema inside the `schemas/` directory.
    pub fn file_name(&self) -> String {
        format!("{}.exp", self.id)
    }

    /// Parser options required by this schema.
    pub fn parse_options(&self) -> crate::ParseOptions {
        crate::ParseOptions {
            lenient: self.lenient,
        }
    }
}

/// How well a schema matches a `FILE_SCHEMA` name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Match {
    /// The schema is the one named by the file.
    Exact,
    /// The named schema was never published as EXPRESS; this is the closest
    /// available one. Reading may report differences.
    Approximate,
}

/// All registered schemas, in registry order (oldest first).
pub fn registry() -> &'static [SchemaEntry] {
    static REGISTRY: OnceLock<Vec<SchemaEntry>> = OnceLock::new();
    REGISTRY.get_or_init(|| parse_manifest(MANIFEST))
}

/// Looks up a schema by registry id (case-insensitive).
pub fn by_id(id: &str) -> Option<&'static SchemaEntry> {
    registry()
        .iter()
        .find(|e| e.id.eq_ignore_ascii_case(id.trim()))
}

/// Resolves the schema name found in the `FILE_SCHEMA` header of an IFC
/// file (case-insensitive, surrounding blanks and quotes ignored).
pub fn resolve_file_schema(name: &str) -> Option<(&'static SchemaEntry, Match)> {
    let name = name.trim().trim_matches('\'').trim();
    let eq = |s: &&str| s.eq_ignore_ascii_case(name);
    if let Some(e) = registry().iter().find(|e| e.identifiers.iter().any(eq)) {
        return Some((e, Match::Exact));
    }
    registry()
        .iter()
        .find(|e| e.approximates.iter().any(eq))
        .map(|e| (e, Match::Approximate))
}

fn list(field: &'static str) -> Vec<&'static str> {
    if field == "-" {
        Vec::new()
    } else {
        field.split(',').map(str::trim).collect()
    }
}

fn parse_manifest(text: &'static str) -> Vec<SchemaEntry> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|line| {
            let f: Vec<&'static str> = line.split('\t').collect();
            let [
                id,
                express,
                identifiers,
                approximates,
                status,
                lenient,
                release,
                sha256,
                url,
            ] = f.as_slice()
            else {
                return None;
            };
            Some(SchemaEntry {
                id,
                express,
                identifiers: list(identifiers),
                approximates: list(approximates),
                status: Status::parse(status)?,
                lenient: *lenient == "yes",
                release,
                sha256,
                url,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn manifest_is_consistent() {
        let rows = MANIFEST
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
            .count();
        assert_eq!(registry().len(), rows, "every row must parse");
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        for e in registry() {
            assert!(
                ids.insert(e.id.to_ascii_uppercase()),
                "duplicate id {}",
                e.id
            );
            assert_eq!(e.sha256.len(), 64, "{}", e.id);
            assert!(e.url.starts_with("https://"), "{}", e.id);
            for n in e.identifiers.iter().chain(&e.approximates) {
                assert!(names.insert(n.to_ascii_uppercase()), "{n} mapped twice");
            }
        }
    }

    #[test]
    fn resolves_file_schema_names() {
        let id = |n: &str| resolve_file_schema(n).map(|(e, m)| (e.id, m));
        assert_eq!(id("IFC2X3"), Some(("IFC2X3_TC1", Match::Exact)));
        assert_eq!(id(" 'ifc4' "), Some(("IFC4_ADD2_TC1", Match::Exact)));
        assert_eq!(id("IFC4X3_ADD2"), Some(("IFC4X3_ADD2", Match::Exact)));
        assert_eq!(id("IFC4X3"), Some(("IFC4X3_ADD2", Match::Approximate)));
        assert_eq!(id("IFC2X_FINAL"), Some(("IFC2X_ADD1", Match::Exact)));
        assert_eq!(id("IFC151"), Some(("IFC151", Match::Exact)));
        assert_eq!(id("IFC5"), None);
    }
}
