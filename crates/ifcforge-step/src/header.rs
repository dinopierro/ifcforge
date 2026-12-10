// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The HEADER section (ISO 10303-21, clause 8).

use crate::value::{Record, Value};

/// Every header entity, in file order, with typed accessors for the three
/// mandatory ones (FILE_DESCRIPTION, FILE_NAME, FILE_SCHEMA). Optional and
/// edition 3 entities (FILE_POPULATION, SECTION_LANGUAGE, SECTION_CONTEXT,
/// user-defined ones) are kept as records.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Header {
    pub entities: Vec<Record>,
}

fn string(v: Option<&Value>) -> Option<&str> {
    match v {
        Some(Value::String(s)) => Some(s),
        _ => None,
    }
}

fn strings(v: Option<&Value>) -> Vec<&str> {
    match v {
        Some(Value::List(items)) => items.iter().filter_map(|i| string(Some(i))).collect(),
        _ => Vec::new(),
    }
}

impl Header {
    pub fn entity(&self, name: &str) -> Option<&Record> {
        self.entities
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case(name))
    }

    fn param(&self, entity: &str, i: usize) -> Option<&Value> {
        self.entity(entity)?.params.get(i)
    }

    /// FILE_DESCRIPTION.description
    pub fn description(&self) -> Vec<&str> {
        strings(self.param("FILE_DESCRIPTION", 0))
    }

    /// FILE_DESCRIPTION.implementation_level, e.g. `2;1`.
    pub fn implementation_level(&self) -> Option<&str> {
        string(self.param("FILE_DESCRIPTION", 1))
    }

    /// Edition of ISO 10303-21 from the implementation level: `1` for
    /// `1;1`, `2` for `2;1`, `3` for `3;1` (edition 3 keeps `2;1` when no
    /// edition 3 feature is used).
    pub fn edition(&self) -> Option<u32> {
        self.implementation_level()?
            .split(';')
            .next()?
            .trim()
            .parse()
            .ok()
    }

    /// FILE_NAME.name
    pub fn name(&self) -> Option<&str> {
        string(self.param("FILE_NAME", 0))
    }

    /// FILE_NAME.time_stamp
    pub fn time_stamp(&self) -> Option<&str> {
        string(self.param("FILE_NAME", 1))
    }

    /// FILE_NAME.author
    pub fn author(&self) -> Vec<&str> {
        strings(self.param("FILE_NAME", 2))
    }

    /// FILE_NAME.organization
    pub fn organization(&self) -> Vec<&str> {
        strings(self.param("FILE_NAME", 3))
    }

    /// FILE_NAME.preprocessor_version
    pub fn preprocessor_version(&self) -> Option<&str> {
        string(self.param("FILE_NAME", 4))
    }

    /// FILE_NAME.originating_system
    pub fn originating_system(&self) -> Option<&str> {
        string(self.param("FILE_NAME", 5))
    }

    /// FILE_NAME.authorization
    pub fn authorization(&self) -> Option<&str> {
        string(self.param("FILE_NAME", 6))
    }

    /// FILE_SCHEMA.schema_identifiers
    pub fn schemas(&self) -> Vec<&str> {
        strings(self.param("FILE_SCHEMA", 0))
    }

    /// Checks the mandatory entities and their parameter counts.
    pub(crate) fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (name, count) in [
            ("FILE_DESCRIPTION", 2),
            ("FILE_NAME", 7),
            ("FILE_SCHEMA", 1),
        ] {
            match self.entity(name) {
                None => out.push(format!("the header has no {name}")),
                Some(r) if r.params.len() != count => out.push(format!(
                    "{name} has {} parameters instead of {count}",
                    r.params.len()
                )),
                Some(_) => {}
            }
        }
        let order: Vec<&str> = self
            .entities
            .iter()
            .map(|r| r.name.as_str())
            .filter(|n| matches!(*n, "FILE_DESCRIPTION" | "FILE_NAME" | "FILE_SCHEMA"))
            .collect();
        if order.len() == 3 && order != ["FILE_DESCRIPTION", "FILE_NAME", "FILE_SCHEMA"] {
            out.push(
                "FILE_DESCRIPTION, FILE_NAME and FILE_SCHEMA are not in this order".to_owned(),
            );
        }
        if self.entity("FILE_SCHEMA").is_some() && self.schemas().is_empty() {
            out.push("FILE_SCHEMA names no schema".to_owned());
        }
        out
    }
}
