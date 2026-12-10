// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Finding and compiling the schema of a file: the EXPRESS texts of the
//! registered IFC releases are read from a directory (`<id>.exp`, as
//! `scripts/fetch-schemas.sh` or the `ifcforge` console application
//! download them), verified by SHA-256 and compiled once.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ifcforge_schema::SchemaIr;
use ifcforge_schema::registry::{self, SchemaEntry};

use crate::ModelError;

/// Compiled schemas, by registry id.
#[derive(Debug, Default)]
pub struct SchemaLibrary {
    dirs: Vec<PathBuf>,
    compiled: HashMap<&'static str, Rc<SchemaIr>>,
    /// Texts given by the program, by registry id.
    texts: HashMap<&'static str, String>,
}

impl SchemaLibrary {
    /// A library reading `<dir>/<id>.exp`.
    pub fn new(dir: impl AsRef<Path>) -> Self {
        Self {
            dirs: vec![dir.as_ref().to_path_buf()],
            ..Self::default()
        }
    }

    /// A library with no directory: schemas come from
    /// [`SchemaLibrary::add_text`] only (WebAssembly, embedded uses).
    pub fn empty() -> Self {
        Self::default()
    }

    /// Also looks in `dir`.
    pub fn add_dir(&mut self, dir: impl AsRef<Path>) {
        self.dirs.push(dir.as_ref().to_path_buf());
    }

    /// Gives the EXPRESS text of a registered schema (verified against the
    /// registry's SHA-256 when it is first compiled).
    pub fn add_text(&mut self, id: &str, text: String) -> Result<(), ModelError> {
        let entry = registry::by_id(id)
            .ok_or_else(|| ModelError::Schema(format!("'{id}' is not a registered schema")))?;
        self.texts.insert(entry.id, text);
        self.compiled.remove(entry.id);
        Ok(())
    }

    /// The registry entry for a name a file declares (FILE_SCHEMA or the
    /// ifcXML namespace), like `IFC4`, `IFC2X3`, `IFC4X3_ADD2`.
    pub fn entry_for(declared: &str) -> Result<&'static SchemaEntry, ModelError> {
        registry::resolve_file_schema(declared)
            .map(|(e, _)| e)
            .ok_or_else(|| ModelError::Schema(format!("'{declared}' is not a known IFC schema")))
    }

    /// The compiled schema a file declaring `declared` uses.
    pub fn for_file_schema(&mut self, declared: &str) -> Result<Rc<SchemaIr>, ModelError> {
        let entry = Self::entry_for(declared)?;
        self.get(entry)
    }

    /// The compiled schema of a registry id, like `IFC4_ADD2_TC1`.
    pub fn by_id(&mut self, id: &str) -> Result<Rc<SchemaIr>, ModelError> {
        let entry = registry::by_id(id)
            .ok_or_else(|| ModelError::Schema(format!("'{id}' is not a registered schema")))?;
        self.get(entry)
    }

    fn get(&mut self, entry: &'static SchemaEntry) -> Result<Rc<SchemaIr>, ModelError> {
        if let Some(ir) = self.compiled.get(entry.id) {
            return Ok(ir.clone());
        }
        let text = match self.texts.get(entry.id) {
            Some(t) => t.clone(),
            None => self.read(entry)?,
        };
        let sum = ifcforge_check::sha256::sha256_hex(text.as_bytes());
        if sum != entry.sha256 {
            return Err(ModelError::Schema(format!(
                "the EXPRESS text of {} has SHA-256 {sum}, expected {}",
                entry.id, entry.sha256
            )));
        }
        let (ir, _) = ifcforge_check::compile_schema(&text, entry.lenient)
            .map_err(|e| ModelError::Schema(format!("{}: {e}", entry.id)))?;
        let ir = Rc::new(ir);
        self.compiled.insert(entry.id, ir.clone());
        Ok(ir)
    }

    fn read(&self, entry: &SchemaEntry) -> Result<String, ModelError> {
        for dir in &self.dirs {
            if let Ok(text) = std::fs::read_to_string(dir.join(entry.file_name())) {
                return Ok(text);
            }
        }
        Err(ModelError::Schema(format!(
            "the EXPRESS text of {} ({}) is not available: download it with scripts/fetch-schemas.sh or `ifcforge check` from {}",
            entry.id,
            entry.file_name(),
            entry.url
        )))
    }
}

/// Compiles an EXPRESS schema that is not in the registry (any STEP
/// application protocol, a project schema).
pub fn compile_express(text: &str) -> Result<SchemaIr, ModelError> {
    ifcforge_check::compile_schema(text, false)
        .map(|(ir, _)| ir)
        .map_err(ModelError::Schema)
}
