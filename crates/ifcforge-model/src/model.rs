// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The model: a population of entity instances read from a file (any
//! format) or created from nothing, edited in place, validated and written.
//!
//! Memory stays bounded by the file's compact index and by the edits:
//! instances that are not changed are decoded from the file on demand and
//! never kept; a changed or created instance is kept as its Part 21 text in
//! an append-only log that spills to the store beyond the memory budget,
//! plus about 40 bytes of bookkeeping (and one bit per position for the
//! changed and deleted marks).

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::Path;
use std::rc::Rc;

use ifcforge_check::{CheckOptions, Payload};
use ifcforge_eval::{RuleOptions, RuleReport, Val};
use ifcforge_schema::{EntityId, SchemaIr, TypeRef};
use ifcforge_step::spill::{SpillFactory, SpillVec};
use ifcforge_step::{
    Anchor, ByteSource, COMPLEX, DELETED, DecodeError, Diagnostics, ExternalReference, FileSource,
    Header, Instance, InstanceBody, Population, ReadOptions, Record, StepFile, StepWriter,
    Validation, Value, check_value, decode_instance, encode_instance,
};

use crate::{ModelError, SchemaLibrary};

/// A source of bytes the model reads from.
pub type Source = Box<dyn ByteSource>;

/// Told how writing advances: instances written, and their total.
pub type WriteProgress = Rc<dyn Fn(u64, u64)>;

type Base = StepFile<Payload<Source>>;

/// How to open a file.
#[derive(Clone)]
pub struct OpenOptions {
    /// Reject any deviation from ISO 10303-21 instead of reading on.
    pub strict: bool,
    /// Bytes of memory for the structures that grow with the file (the
    /// index, decompressed or transcoded data, the edit log, the reverse
    /// reference index); the rest is spilled (`None`: no limit).
    pub memory_budget: Option<usize>,
    /// Makes spill stores: temporary files by default where there is a
    /// file system.
    pub spill: Option<SpillFactory>,
    /// Told of each stage of opening (decompressing, transcoding,
    /// indexing), with work done, total (0 when unknown) and a detail.
    pub progress: Option<ifcforge_check::ProgressFn>,
    /// Open for reading only (SDAI read-only access): every change is
    /// refused until [`Model::set_read_only`]`(false)`.
    pub read_only: bool,
}

impl std::fmt::Debug for OpenOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenOptions")
            .field("strict", &self.strict)
            .field("memory_budget", &self.memory_budget)
            .field("progress", &self.progress.is_some())
            .field("read_only", &self.read_only)
            .finish()
    }
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self {
            strict: false,
            memory_budget: None,
            spill: ReadOptions::default().spill,
            progress: None,
            read_only: false,
        }
    }
}

/// A DATA section of the model.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    /// Name of an edition 3 section (`None`: the default section).
    pub name: Option<String>,
    pub schemas: Vec<String>,
    /// Positions `first..first + count` of the file's instances; created
    /// instances go to the last section.
    first: usize,
    count: usize,
}

/// A changed or created instance: where its text is in the log.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Edit {
    pos: usize,
    off: u64,
    len: u32,
    ty: u32,
}

/// One bit per position.
#[derive(Debug, Default, Clone)]
struct Bits(Vec<u64>);

impl Bits {
    fn get(&self, i: usize) -> bool {
        self.0.get(i / 64).is_some_and(|w| w >> (i % 64) & 1 == 1)
    }

    fn set(&mut self, i: usize, on: bool) {
        let w = i / 64;
        if w >= self.0.len() {
            if !on {
                return;
            }
            self.0.resize(w + 1, 0);
        }
        if on {
            self.0[w] |= 1 << (i % 64);
        } else {
            self.0[w] &= !(1 << (i % 64));
        }
    }

    fn bytes(&self) -> usize {
        self.0.capacity() * 8
    }
}

/// What a transaction changed, to undo it ([`Model::rollback`]).
#[derive(Debug, Clone)]
struct Journal {
    /// The state of each instance before its first change: position, edit,
    /// edited and deleted marks.
    changes: HashMap<u64, (usize, Option<Edit>, bool, bool)>,
    added: usize,
    next_id: u64,
    deleted_count: usize,
    header: Header,
    anchors: Vec<Anchor>,
}

/// Where an attribute is in an instance.
#[derive(Debug, Clone)]
pub(crate) enum Place {
    /// Parameter `index` of record `record`, of type `ty`; `derived` if the
    /// slot is redeclared as derived (`*`).
    Param {
        record: usize,
        index: usize,
        ty: TypeRef,
        derived: bool,
    },
    /// A derived or inverse attribute, or one the evaluator must find.
    Evaluated,
}

/// What [`Model::validate`] found.
#[derive(Debug, Clone)]
pub struct ModelValidation {
    /// Instances against the schema (ISO 10303-21 and the declarations).
    pub instances: Validation,
    /// The rules of the schema (WHERE, UNIQUE, inverse cardinalities,
    /// global rules...), when asked for.
    pub rules: Option<RuleReport>,
}

impl ModelValidation {
    /// No error in the instances and no rule violated.
    pub fn is_valid(&self) -> bool {
        self.instances.diagnostics.errors == 0
            && self.instances.unknown_types.is_empty()
            && self.rules.as_ref().is_none_or(RuleReport::is_ok)
    }
}

/// Description of an attribute of an entity.
#[derive(Debug, Clone, PartialEq)]
pub struct AttributeInfo {
    pub name: String,
    /// Entity declaring it.
    pub entity: String,
    pub kind: AttributeKind,
    /// The type, in EXPRESS-like notation (`IfcLabel`, `LIST [1:?] OF
    /// IfcCartesianPoint`, `SET OF IfcRelDefinesByProperties`).
    pub ty: String,
    pub optional: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributeKind {
    /// Written in the file, at this parameter position.
    Explicit(usize),
    /// Computed by an expression (a slot redeclared as derived is written
    /// `*` at its position).
    Derived,
    /// The instances referencing this one through an attribute.
    Inverse,
}

/// An IFC (or any EXPRESS-defined) population with its schema.
pub struct Model {
    ir: Rc<SchemaIr>,
    base: Option<Base>,
    base_len: usize,
    /// The HEADER section, written as it is.
    pub header: Header,
    sections: Vec<Section>,
    /// ANCHOR section (edition 3).
    pub anchors: Vec<Anchor>,
    /// REFERENCE section (edition 3).
    pub references: Vec<ExternalReference>,
    options: ReadOptions,
    type_names: Vec<String>,
    type_lookup: HashMap<String, u32>,
    edits: HashMap<u64, Edit>,
    edited: Bits,
    deleted: Bits,
    deleted_count: usize,
    added: Vec<u64>,
    log: SpillVec<u8>,
    next_id: u64,
    format: String,
    transcoding: Option<Diagnostics>,
    /// The reverse reference index of the last query, until an edit.
    reverse: std::cell::RefCell<Option<ifcforge_eval::ReverseIndex>>,
    read_only: bool,
    journal: Option<Journal>,
    write_progress: std::cell::RefCell<Option<WriteProgress>>,
}

impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("schema", &self.ir.name)
            .field("format", &self.format)
            .field("instances", &self.len())
            .field("edits", &self.edits.len())
            .field("read_only", &self.read_only)
            .field("in_transaction", &self.journal.is_some())
            .finish()
    }
}

pub(crate) fn not_found(id: u64) -> ModelError {
    ModelError::NotFound(format!("#{id} does not exist"))
}

pub(crate) fn decode_err(id: u64, e: DecodeError) -> ModelError {
    ModelError::Decode(format!("#{id}: {}", e.message))
}

impl Model {
    /// An empty model of schema `ir`, with a header naming it.
    pub fn new(ir: Rc<SchemaIr>) -> Self {
        Self::new_with(ir, OpenOptions::default())
    }

    /// [`Model::new`] with a memory budget, a spill store and an access
    /// mode (`strict` and `progress` do not apply).
    pub fn new_with(ir: Rc<SchemaIr>, options: OpenOptions) -> Self {
        let header = Header {
            entities: vec![
                Record {
                    name: "FILE_DESCRIPTION".into(),
                    params: vec![
                        Value::List(vec![Value::String("ViewDefinition [ReferenceView]".into())]),
                        Value::String("2;1".into()),
                    ],
                },
                Record {
                    name: "FILE_NAME".into(),
                    params: vec![
                        Value::String(String::new()),
                        Value::String(crate::time::now_iso8601().unwrap_or_default()),
                        Value::List(vec![Value::String(String::new())]),
                        Value::List(vec![Value::String(String::new())]),
                        Value::String(format!("ifcforge {}", env!("CARGO_PKG_VERSION"))),
                        Value::String(format!("ifcforge {}", env!("CARGO_PKG_VERSION"))),
                        Value::String(String::new()),
                    ],
                },
                Record {
                    name: "FILE_SCHEMA".into(),
                    params: vec![Value::List(vec![Value::String(ir.name.clone())])],
                },
            ],
        };
        Self::assemble(ir, None, header, options, "new".into(), None)
    }

    /// Opens a file in any format (STEP, ifcXML, ifcZIP), finding its
    /// schema in `schemas`.
    pub fn open(
        path: impl AsRef<Path>,
        schemas: &mut SchemaLibrary,
        options: OpenOptions,
    ) -> Result<Self, ModelError> {
        let source = FileSource::open(path.as_ref())
            .map_err(|e| ModelError::Io(format!("cannot open {}: {e}", path.as_ref().display())))?;
        Self::open_source(Box::new(source), schemas, options)
    }

    /// [`Model::open`] on any source of bytes (memory, a host callback).
    pub fn open_source(
        source: Source,
        schemas: &mut SchemaLibrary,
        options: OpenOptions,
    ) -> Result<Self, ModelError> {
        let mut resolve = |declared: Option<&str>| {
            let d = declared.ok_or("the file declares no schema")?;
            schemas.for_file_schema(d).map_err(|e| e.to_string())
        };
        Self::open_with(source, options, &mut resolve)
    }

    /// [`Model::open`] with the schema given by `resolve` (from the name
    /// the file declares, if any): for schemas outside the registry.
    pub fn open_with(
        source: Source,
        options: OpenOptions,
        resolve: &mut ifcforge_check::SchemaResolver<'_>,
    ) -> Result<Self, ModelError> {
        let check_options = CheckOptions {
            strict: options.strict,
            memory_budget: options.memory_budget,
            spill: options.spill.clone(),
            progress: options.progress.clone(),
            ..CheckOptions::default()
        };
        let mut why = None;
        let mut wrapped =
            |declared: Option<&str>| resolve(declared).inspect_err(|e| why = Some(e.clone()));
        let opened =
            ifcforge_check::open(source, &check_options, &mut wrapped).map_err(ModelError::Read)?;
        let ir = opened.schema.ok_or_else(|| {
            ModelError::Schema(why.unwrap_or_else(|| "the schema of the file is unknown".into()))
        })?;
        if opened.file.diagnostics.errors > 0 && options.strict {
            let first = opened.file.diagnostics.list.first().map(|d| d.to_string());
            return Err(ModelError::Read(first.unwrap_or_default()));
        }
        let header = opened.file.header.clone();
        let format = opened.identified.describe();
        Ok(Self::assemble(
            ir,
            Some(opened.file),
            header,
            options,
            format,
            opened.transcoding,
        ))
    }

    fn assemble(
        ir: Rc<SchemaIr>,
        base: Option<Base>,
        header: Header,
        options: OpenOptions,
        format: String,
        transcoding: Option<Diagnostics>,
    ) -> Self {
        let read_options = ReadOptions {
            strict: options.strict,
            memory_budget: options.memory_budget,
            spill: options.spill.clone(),
            ..ReadOptions::default()
        };
        let (base_len, type_names, sections, anchors, references, next_id) = match &base {
            Some(f) => {
                let mut max = 0;
                for pos in 0..f.len() {
                    max = max.max(f.id(pos));
                }
                let sections = if f.sections.is_empty() {
                    vec![Section {
                        name: None,
                        schemas: vec![],
                        first: 0,
                        count: f.len(),
                    }]
                } else {
                    f.sections
                        .iter()
                        .map(|s| Section {
                            name: s.name.clone(),
                            schemas: s.schemas.clone(),
                            first: s.first,
                            count: s.count,
                        })
                        .collect()
                };
                (
                    f.len(),
                    f.type_names().to_vec(),
                    sections,
                    f.anchors.clone(),
                    f.references.clone(),
                    max + 1,
                )
            }
            None => (
                0,
                Vec::new(),
                vec![Section {
                    name: None,
                    schemas: vec![],
                    first: 0,
                    count: 0,
                }],
                Vec::new(),
                Vec::new(),
                1,
            ),
        };
        let type_lookup = type_names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.clone(), i as u32))
            .collect();
        // The log gets an eighth of the budget.
        let log = SpillVec::new(
            options.memory_budget.map(|b| (b / 8).max(1 << 16)),
            options.spill.clone(),
        );
        Self {
            ir,
            base,
            base_len,
            header,
            sections,
            anchors,
            references,
            options: read_options,
            type_names,
            type_lookup,
            edits: HashMap::new(),
            edited: Bits::default(),
            deleted: Bits::default(),
            deleted_count: 0,
            added: Vec::new(),
            log,
            next_id,
            format,
            transcoding,
            reverse: std::cell::RefCell::new(None),
            read_only: options.read_only,
            journal: None,
            write_progress: std::cell::RefCell::new(None),
        }
    }

    /// Calls `progress` (instances written, total) while every writer of
    /// the model runs (STEP, ifcXML, ifcZIP); `None` stops it.
    pub fn set_write_progress(&self, progress: Option<WriteProgress>) {
        *self.write_progress.borrow_mut() = progress;
    }

    /// Tells the write progress that `done` instances are written.
    pub(crate) fn wrote(&self, done: u64) {
        if let Some(p) = self.write_progress.borrow().as_ref() {
            p(done, self.len() as u64);
        }
    }

    /// Whether changes are refused (SDAI read-only access).
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Switches between read-only and read-write access.
    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    pub(crate) fn writable(&self) -> Result<(), ModelError> {
        if self.read_only {
            Err(ModelError::Value(
                "the model is open for reading only".into(),
            ))
        } else {
            Ok(())
        }
    }

    /// Starts a transaction: the changes made until [`Model::commit`] can
    /// be undone together with [`Model::rollback`]. Without a transaction
    /// each change is final.
    pub fn begin(&mut self) -> Result<(), ModelError> {
        self.writable()?;
        if self.journal.is_some() {
            return Err(ModelError::Value("a transaction is already open".into()));
        }
        self.journal = Some(Journal {
            changes: HashMap::new(),
            added: self.added.len(),
            next_id: self.next_id,
            deleted_count: self.deleted_count,
            header: self.header.clone(),
            anchors: self.anchors.clone(),
        });
        Ok(())
    }

    /// Whether a transaction is open.
    pub fn in_transaction(&self) -> bool {
        self.journal.is_some()
    }

    /// Keeps the changes of the open transaction.
    pub fn commit(&mut self) -> Result<(), ModelError> {
        self.journal
            .take()
            .map(|_| ())
            .ok_or_else(|| ModelError::Value("no transaction is open".into()))
    }

    /// Undoes every change of the open transaction. (The text of undone
    /// edits keeps its place in the edit log until the model is dropped.)
    pub fn rollback(&mut self) -> Result<(), ModelError> {
        let j = self
            .journal
            .take()
            .ok_or_else(|| ModelError::Value("no transaction is open".into()))?;
        self.reverse.get_mut().take();
        for (id, (pos, edit, edited, deleted)) in j.changes {
            match edit {
                Some(e) => {
                    self.edits.insert(id, e);
                }
                None => {
                    self.edits.remove(&id);
                }
            }
            self.edited.set(pos, edited);
            self.deleted.set(pos, deleted);
        }
        self.added.truncate(j.added);
        self.next_id = j.next_id;
        self.deleted_count = j.deleted_count;
        self.header = j.header;
        self.anchors = j.anchors;
        Ok(())
    }

    /// Records the state of `#id` before its first change in a transaction.
    fn note(&mut self, id: u64, pos: usize) {
        if let Some(j) = &mut self.journal {
            j.changes.entry(id).or_insert_with(|| {
                (
                    pos,
                    self.edits.get(&id).copied(),
                    self.edited.get(pos),
                    self.deleted.get(pos),
                )
            });
        }
    }

    /// Replaces the HEADER section.
    pub fn set_header(&mut self, header: Header) -> Result<(), ModelError> {
        self.writable()?;
        self.header = header;
        Ok(())
    }

    /// The schema.
    pub fn schema(&self) -> &SchemaIr {
        &self.ir
    }

    pub fn schema_rc(&self) -> Rc<SchemaIr> {
        self.ir.clone()
    }

    /// The format read (`STEP (ISO 10303-21)`, `ifcZIP holding ifcXML
    /// (ISO 10303-28)`, `new`).
    pub fn format(&self) -> &str {
        &self.format
    }

    /// Problems met while reading the file (ISO 10303-21 deviations), and
    /// while transcoding ifcXML.
    pub fn reading_diagnostics(&self) -> (Option<&Diagnostics>, Option<&Diagnostics>) {
        (
            self.base.as_ref().map(|b| &b.diagnostics),
            self.transcoding.as_ref(),
        )
    }

    /// The DATA sections.
    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    /// Number of instances (deleted ones excluded).
    pub fn len(&self) -> usize {
        self.base_len + self.added.len() - self.deleted_count
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether instance `#id` exists.
    pub fn contains(&self, id: u64) -> bool {
        Population::position(self, id).is_some()
    }

    /// The ids of the instances, in file order (created ones last).
    pub fn ids(&self) -> impl Iterator<Item = u64> + '_ {
        (0..Population::len(self))
            .filter(|&p| !self.deleted.get(p))
            .map(|p| Population::id(self, p))
    }

    /// Bytes of memory used by the model's own structures (the file index
    /// is in [`Model::index_bytes`]).
    pub fn edit_bytes(&self) -> usize {
        self.edits.capacity() * 48
            + self.added.capacity() * 8
            + self.edited.bytes()
            + self.deleted.bytes()
            + self.log.resident_bytes()
    }

    /// Bytes of the file index in memory.
    pub fn index_bytes(&self) -> usize {
        self.base.as_ref().map_or(0, |b| b.index_bytes())
    }

    fn id_at(&self, pos: usize) -> u64 {
        if pos < self.base_len {
            self.base.as_ref().map_or(0, |b| b.id(pos))
        } else {
            self.added[pos - self.base_len]
        }
    }

    fn edit_at(&self, pos: usize) -> Option<&Edit> {
        if self.edited.get(pos) {
            self.edits.get(&self.id_at(pos))
        } else {
            None
        }
    }

    fn statement(&self, e: &Edit) -> Vec<u8> {
        let mut buf = vec![0u8; e.len as usize];
        // A failed read leaves zeros, which do not decode: reported.
        let _ = self.log.read_range(e.off as usize, &mut buf);
        buf
    }

    fn type_index_of(&mut self, body: &InstanceBody) -> u32 {
        match body {
            InstanceBody::Complex(_) => COMPLEX,
            InstanceBody::Simple(r) => {
                let name = r.name.to_ascii_uppercase();
                if let Some(&t) = self.type_lookup.get(&name) {
                    return t;
                }
                let t = self.type_names.len() as u32;
                self.type_names.push(name.clone());
                self.type_lookup.insert(name, t);
                t
            }
        }
    }

    /// Stores the new body of instance `#id` at `pos`.
    pub(crate) fn store(
        &mut self,
        id: u64,
        pos: usize,
        body: &InstanceBody,
    ) -> Result<(), ModelError> {
        self.writable()?;
        self.reverse.get_mut().take();
        let mut text = String::new();
        encode_instance(id, body, &mut text).map_err(|e| ModelError::Value(e.0))?;
        let off = self.log.len() as u64;
        for &b in text.as_bytes() {
            self.log
                .push(b)
                .map_err(|e| ModelError::Io(format!("storing an edit: {e}")))?;
        }
        let ty = self.type_index_of(body);
        self.note(id, pos);
        self.edits.insert(
            id,
            Edit {
                pos,
                off,
                len: text.len() as u32,
                ty,
            },
        );
        self.edited.set(pos, true);
        Ok(())
    }

    /// The decoded instance `#id`.
    pub fn instance(&self, id: u64) -> Result<Instance, ModelError> {
        let pos = Population::position(self, id).ok_or_else(|| not_found(id))?;
        Population::decode_at(self, pos).map_err(|e| decode_err(id, e))
    }

    /// The entity types of instance `#id` (one, or the partial entities of
    /// a complex instance), as named in the schema.
    pub fn entities(&self, id: u64) -> Result<Vec<String>, ModelError> {
        let inst = self.instance(id)?;
        Ok(inst
            .body
            .records()
            .iter()
            .map(|r| {
                self.ir
                    .entity_by_name(&r.name)
                    .map_or_else(|| r.name.clone(), |e| e.name.clone())
            })
            .collect())
    }

    /// The entity type of instance `#id` (`A+B` for a complex instance).
    pub fn entity_name(&self, id: u64) -> Result<String, ModelError> {
        Ok(self.entities(id)?.join("+"))
    }

    pub(crate) fn entity_id(&self, name: &str) -> Result<EntityId, ModelError> {
        self.ir.entity_by_name(name).map(|e| e.id).ok_or_else(|| {
            ModelError::Schema(format!("{name} is not an entity of {}", self.ir.name))
        })
    }

    /// Whether `#id` is an instance of `entity` or of one of its subtypes.
    pub fn is_kind_of(&self, id: u64, entity: &str) -> Result<bool, ModelError> {
        let target = self.entity_id(entity)?;
        let inst = self.instance(id)?;
        Ok(inst.body.records().iter().any(|r| {
            self.ir
                .entity_by_name(&r.name)
                .is_some_and(|e| self.ir.is_subtype_of(e.id, target))
        }))
    }

    /// The ids of the instances of `entity` (and of its subtypes when
    /// `subtypes`), in file order. Only complex instances are decoded.
    pub fn instances_of(&self, entity: &str, subtypes: bool) -> Result<Vec<u64>, ModelError> {
        let target = self.entity_id(entity)?;
        let matches = |name: &str| {
            self.ir.entity_by_name(name).is_some_and(|e| {
                if subtypes {
                    self.ir.is_subtype_of(e.id, target)
                } else {
                    e.id == target
                }
            })
        };
        let mut by_type: Vec<Option<bool>> = vec![None; self.type_names.len()];
        let mut out = Vec::new();
        for pos in 0..Population::len(self) {
            let t = Population::type_index(self, pos);
            let hit = match t {
                DELETED => false,
                COMPLEX => match Population::decode_at(self, pos) {
                    Ok(inst) => inst.body.records().iter().any(|r| matches(&r.name)),
                    Err(_) => false,
                },
                t => *by_type[t as usize]
                    .get_or_insert_with(|| matches(&self.type_names[t as usize])),
            };
            if hit {
                out.push(Population::id(self, pos));
            }
        }
        Ok(out)
    }

    /// Every attribute of `entity`: the explicit ones in parameter order
    /// (inherited first), then the derived and inverse ones.
    pub fn attributes(&self, entity: &str) -> Result<Vec<AttributeInfo>, ModelError> {
        let e = self.ir.entity(self.entity_id(entity)?);
        let mut out = Vec::new();
        for (i, s) in e.layout.iter().enumerate() {
            out.push(AttributeInfo {
                name: s.name.clone(),
                entity: self.ir.entity(s.origin.entity).name.clone(),
                kind: if s.derived {
                    AttributeKind::Derived
                } else {
                    AttributeKind::Explicit(i)
                },
                ty: crate::types::type_text(&self.ir, &s.ty),
                optional: s.optional,
            });
        }
        for sup in self.ir.supertype_closure(e.id) {
            let s = self.ir.entity(sup);
            for d in &s.derived {
                if d.redeclares.is_none() && !out.iter().any(|a| a.name == d.name) {
                    out.push(AttributeInfo {
                        name: d.name.clone(),
                        entity: s.name.clone(),
                        kind: AttributeKind::Derived,
                        ty: crate::types::type_text(&self.ir, &d.ty),
                        optional: false,
                    });
                }
            }
            for inv in &s.inverse {
                if !out.iter().any(|a| a.name == inv.name) {
                    out.push(AttributeInfo {
                        name: inv.name.clone(),
                        entity: s.name.clone(),
                        kind: AttributeKind::Inverse,
                        ty: crate::types::inverse_text(inv),
                        optional: inv
                            .aggregate
                            .as_ref()
                            .is_some_and(|a| matches!(a.lower, ifcforge_schema::Bound::Fixed(0))),
                    });
                }
            }
        }
        Ok(out)
    }

    /// Where attribute `name` (or `ENTITY.name`) is in `body`.
    pub(crate) fn place(&self, body: &InstanceBody, name: &str) -> Result<Place, ModelError> {
        let (scope, attr) = match name.split_once('.') {
            Some((e, a)) => (Some(self.entity_id(e)?), a),
            None => (None, name),
        };
        let in_scope = |origin: EntityId| {
            scope.is_none_or(|s| self.ir.is_subtype_of(origin, s) || origin == s)
        };
        match body {
            InstanceBody::Simple(r) => {
                let e = self
                    .ir
                    .entity_by_name(&r.name)
                    .ok_or_else(|| ModelError::Schema(format!("{} is not an entity", r.name)))?;
                for (i, s) in e.layout.iter().enumerate() {
                    if s.name.eq_ignore_ascii_case(attr) && in_scope(s.origin.entity) {
                        if s.derived {
                            return Ok(Place::Evaluated);
                        }
                        return Ok(Place::Param {
                            record: 0,
                            index: i,
                            ty: s.ty.clone(),
                            derived: false,
                        });
                    }
                }
            }
            InstanceBody::Complex(records) => {
                for (k, r) in records.iter().enumerate() {
                    let Some(e) = self.ir.entity_by_name(&r.name) else {
                        continue;
                    };
                    if !in_scope(e.id) {
                        continue;
                    }
                    let own = e.explicit.iter().filter(|a| a.redeclares.is_none());
                    for (i, a) in own.enumerate() {
                        if a.name.eq_ignore_ascii_case(attr) {
                            let derived = matches!(r.params.get(i), Some(Value::Derived));
                            return Ok(Place::Param {
                                record: k,
                                index: i,
                                ty: a.ty.clone(),
                                derived,
                            });
                        }
                    }
                }
            }
        }
        Ok(Place::Evaluated)
    }

    /// The declared type of explicit attribute `name` of `#id` (for
    /// converting values given in another form, like JSON).
    pub fn attribute_type(&self, id: u64, name: &str) -> Result<TypeRef, ModelError> {
        let inst = self.instance(id)?;
        match self.place(&inst.body, name)? {
            Place::Param {
                ty, derived: false, ..
            } => Ok(ty),
            _ => Err(ModelError::Value(format!(
                "{name} is not an explicit attribute of {}",
                self.entity_name(id)?
            ))),
        }
    }

    /// The declared type of explicit attribute `name` of `entity`.
    pub fn entity_attribute_type(&self, entity: &str, name: &str) -> Result<TypeRef, ModelError> {
        let e = self.ir.entity(self.entity_id(entity)?);
        e.layout
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name) && !s.derived)
            .map(|s| s.ty.clone())
            .ok_or_else(|| {
                ModelError::Value(format!("{name} is not an explicit attribute of {}", e.name))
            })
    }

    /// Attribute `name` of `#id`: an explicit value as written (`$` when
    /// unset), or a derived or inverse value computed by the evaluator. For
    /// many derived or inverse values, use one [`Model::query`].
    pub fn get(&self, id: u64, name: &str) -> Result<Value, ModelError> {
        let inst = self.instance(id)?;
        match self.place(&inst.body, name)? {
            Place::Param {
                record,
                index,
                derived: false,
                ..
            } => Ok(inst.body.records()[record]
                .params
                .get(index)
                .cloned()
                .unwrap_or(Value::Null)),
            _ => {
                // A derived or inverse attribute: a name that none of the
                // entities of the instance has is an error, not `$`.
                let attr = name.rsplit_once('.').map_or(name, |(_, a)| a);
                let mut known = false;
                for r in inst.body.records() {
                    if self
                        .attributes(&r.name)?
                        .iter()
                        .any(|a| a.name.eq_ignore_ascii_case(attr))
                    {
                        known = true;
                        break;
                    }
                }
                if !known {
                    return Err(ModelError::Value(format!(
                        "{name} is not an attribute of {}",
                        self.entity_name(id)?
                    )));
                }
                self.query().get(id, name)
            }
        }
    }

    /// Sets explicit attribute `name` of `#id` (`Value::Null` unsets it).
    /// The value is checked against the attribute's type: kinds,
    /// enumeration items, SELECT members (a defined type in a SELECT is
    /// written `Value::Typed`), aggregate bounds, and references to
    /// existing instances of a compatible entity.
    pub fn set(&mut self, id: u64, name: &str, value: Value) -> Result<(), ModelError> {
        self.writable()?;
        let pos = Population::position(self, id).ok_or_else(|| not_found(id))?;
        let mut inst = Population::decode_at(self, pos).map_err(|e| decode_err(id, e))?;
        let Place::Param {
            record,
            index,
            ty,
            derived,
            ..
        } = self.place(&inst.body, name)?
        else {
            return Err(ModelError::Value(format!(
                "{name} is not an explicit attribute of {}",
                self.entity_name(id)?
            )));
        };
        if derived {
            return Err(ModelError::Value(format!(
                "{name} is derived in {}: it cannot be set",
                self.entity_name(id)?
            )));
        }
        if !matches!(value, Value::Null) {
            check_value(self, &self.ir, &value, &ty)
                .map_err(|e| ModelError::Value(format!("{name}: {e}")))?;
        }
        let r = match &mut inst.body {
            InstanceBody::Simple(r) => r,
            InstanceBody::Complex(rs) => &mut rs[record],
        };
        if r.params.len() <= index {
            r.params.resize(index + 1, Value::Null);
        }
        r.params[index] = value;
        self.store(id, pos, &inst.body)
    }

    /// Unsets explicit attribute `name` (`$`).
    pub fn unset(&mut self, id: u64, name: &str) -> Result<(), ModelError> {
        self.set(id, name, Value::Null)
    }

    /// Creates an instance of `entity` with the given attribute values (by
    /// name); the others are `$` (`*` where redeclared as derived).
    /// Returns its id.
    pub fn create(&mut self, entity: &str, values: &[(&str, Value)]) -> Result<u64, ModelError> {
        self.writable()?;
        let e = self.ir.entity(self.entity_id(entity)?);
        if e.is_abstract {
            return Err(ModelError::Value(format!(
                "{} is abstract: create an instance of a subtype",
                e.name
            )));
        }
        let mut params: Vec<Value> = e
            .layout
            .iter()
            .map(|s| {
                if s.derived {
                    Value::Derived
                } else {
                    Value::Null
                }
            })
            .collect();
        for (name, v) in values {
            let k = e
                .layout
                .iter()
                .position(|s| s.name.eq_ignore_ascii_case(name) && !s.derived)
                .ok_or_else(|| {
                    ModelError::Value(format!("{name} is not an explicit attribute of {}", e.name))
                })?;
            params[k] = v.clone();
        }
        self.create_positional(entity, params)
    }

    /// Creates an instance of `entity` with all its parameters, in order
    /// (as in a Part 21 file). Returns its id.
    pub fn create_positional(
        &mut self,
        entity: &str,
        params: Vec<Value>,
    ) -> Result<u64, ModelError> {
        let e = self.ir.entity(self.entity_id(entity)?);
        if params.len() != e.layout.len() {
            return Err(ModelError::Value(format!(
                "{} has {} parameters, {} given",
                e.name,
                e.layout.len(),
                params.len()
            )));
        }
        for (s, v) in e.layout.iter().zip(&params) {
            match v {
                Value::Null => {}
                Value::Derived if s.derived => {}
                Value::Derived => {
                    return Err(ModelError::Value(format!(
                        "{}: '*' for an explicit attribute",
                        s.name
                    )));
                }
                v if s.derived => {
                    return Err(ModelError::Value(format!(
                        "{} is derived in {}: write '*' ({v:?} given)",
                        s.name, e.name
                    )));
                }
                v => check_value(self, &self.ir, v, &s.ty)
                    .map_err(|err| ModelError::Value(format!("{}: {err}", s.name)))?,
            }
        }
        let body = InstanceBody::Simple(Record {
            name: e.name.to_ascii_uppercase(),
            params,
        });
        self.add(body)
    }

    /// Creates a complex instance (external mapping, ISO 10303-21 clause
    /// 11.2.5.3): one record per partial entity, in alphabetical order,
    /// each with the entity's own explicit attributes. Returns its id.
    pub fn create_complex(&mut self, mut records: Vec<Record>) -> Result<u64, ModelError> {
        self.writable()?;
        for r in &mut records {
            let e = self.ir.entity(self.entity_id(&r.name)?);
            r.name = e.name.to_ascii_uppercase();
            let own = e.explicit.iter().filter(|a| a.redeclares.is_none()).count();
            if r.params.len() != own {
                return Err(ModelError::Value(format!(
                    "{} has {} explicit attributes, {} given",
                    e.name,
                    own,
                    r.params.len()
                )));
            }
        }
        records.sort_by(|a, b| a.name.cmp(&b.name));
        self.add(InstanceBody::Complex(records))
    }

    fn add(&mut self, body: InstanceBody) -> Result<u64, ModelError> {
        self.writable()?;
        let id = self.next_id;
        let pos = self.base_len + self.added.len();
        self.added.push(id);
        if let Err(e) = self.store(id, pos, &body) {
            self.added.pop();
            return Err(e);
        }
        self.next_id += 1;
        Ok(id)
    }

    /// Replaces the whole body of `#id` (no type check: validate after).
    pub fn replace(&mut self, id: u64, body: InstanceBody) -> Result<(), ModelError> {
        let pos = Population::position(self, id).ok_or_else(|| not_found(id))?;
        self.store(id, pos, &body)
    }

    /// Deletes `#id` and, as SDAI does, removes the references to it: an
    /// attribute referencing it becomes `$`, an aggregate loses the
    /// elements referencing it, and an ANCHOR naming it is removed. A
    /// mandatory attribute left unset is reported by validation.
    pub fn delete(&mut self, id: u64) -> Result<(), ModelError> {
        self.writable()?;
        let pos = Population::position(self, id).ok_or_else(|| not_found(id))?;
        let mut users = self.query().used_in(id, "")?;
        users.sort_unstable();
        users.dedup();
        for user in users {
            if user == id {
                continue;
            }
            let Some(upos) = Population::position(self, user) else {
                continue;
            };
            let mut inst = Population::decode_at(self, upos).map_err(|e| decode_err(user, e))?;
            let mut changed = false;
            for r in inst.body.records_mut() {
                for p in &mut r.params {
                    changed |= unreference(p, id, 0);
                }
            }
            if changed {
                self.store(user, upos, &inst.body)?;
            }
        }
        // A transaction saved the anchors when it began.
        self.anchors.retain(|a| !refers_to(&a.value, id, 0));
        self.delete_only(id, pos);
        Ok(())
    }

    /// Deletes `#id` at `pos`, leaving references to it as they are.
    fn delete_only(&mut self, id: u64, pos: usize) {
        self.note(id, pos);
        self.reverse.get_mut().take();
        self.edits.remove(&id);
        self.edited.set(pos, false);
        self.deleted.set(pos, true);
        self.deleted_count += 1;
    }

    /// The memory budget the model was opened with, in bytes.
    pub fn memory_budget(&self) -> Option<usize> {
        self.options.memory_budget
    }

    /// Drops the reverse reference index kept between queries, freeing its
    /// memory for what comes next (the next query builds it again).
    pub fn release_reverse_index(&self) {
        self.reverse.borrow_mut().take();
    }

    /// The evaluator over the model, for derived and inverse attributes and
    /// USEDIN; it keeps the reverse reference index between calls, so use
    /// one query for many lookups (it borrows the model: edits wait).
    pub fn query(&self) -> Query<'_> {
        let budget = self.options.memory_budget.map(|b| b / 2);
        let mut eval = ifcforge_eval::Model::with_budget(self, &self.ir, budget);
        if let Some(r) = self.reverse.borrow_mut().take() {
            eval.set_reverse(r);
        }
        Query { eval, model: self }
    }

    /// Validates the model: every instance against the schema and, when
    /// `rules`, every rule of the schema.
    pub fn validate(&self, rules: bool) -> Result<ModelValidation, ModelError> {
        self.validate_with(rules, None)
    }

    /// [`Model::validate`], telling `progress` how it advances (stages
    /// `Validate`, then `Rules`, `ReverseIndex`, `Unique` and `Global`).
    pub fn validate_with(
        &self,
        rules: bool,
        progress: Option<ifcforge_check::ProgressFn>,
    ) -> Result<ModelValidation, ModelError> {
        use ifcforge_check::Stage;
        let total = self.len() as u64;
        let counted = progress.clone().map(|p| {
            p(Stage::Validate, 0, total, "");
            ifcforge_step::Progress::new(move |n| p(Stage::Validate, n, total, ""))
        });
        let instances = ifcforge_step::validate_with(self, &self.ir, counted.as_ref())
            .map_err(|e| ModelError::Io(e.to_string()))?;
        if let Some(p) = &progress {
            p(Stage::Validate, total, total, "");
        }
        let rules = if rules {
            let options = RuleOptions {
                memory_budget: self.options.memory_budget,
                progress: progress.map(|p| {
                    ifcforge_eval::RuleProgress::new(move |phase, done, total, detail| {
                        let stage = match phase {
                            ifcforge_eval::RulePhase::Instances => Stage::Rules,
                            ifcforge_eval::RulePhase::ReverseIndex => Stage::ReverseIndex,
                            ifcforge_eval::RulePhase::Unique => Stage::Unique,
                            ifcforge_eval::RulePhase::Global => Stage::Global,
                        };
                        p(stage, done, total, detail)
                    })
                }),
                ..RuleOptions::default()
            };
            Some(
                ifcforge_eval::check_rules(self, &self.ir, &options)
                    .map_err(|e| ModelError::Io(e.to_string()))?,
            )
        } else {
            None
        };
        Ok(ModelValidation { instances, rules })
    }

    /// Validates instance `#id` alone: against the schema, and the rules
    /// that concern it alone (WHERE rules of its entity and of the types of
    /// its values, inverse cardinalities, unique aggregate elements, bounds
    /// and derived values; UNIQUE and global rules need [`Model::validate`]).
    pub fn validate_instance(&self, id: u64) -> Result<ModelValidation, ModelError> {
        let instances =
            ifcforge_step::validate_instance(self, &self.ir, id).ok_or_else(|| not_found(id))?;
        let options = RuleOptions {
            memory_budget: self.options.memory_budget,
            ..RuleOptions::default()
        };
        let rules = ifcforge_eval::check_instance(self, &self.ir, id, &options);
        Ok(ModelValidation {
            instances,
            rules: Some(rules),
        })
    }

    /// Writes the model as a Part 21 file: the header, the DATA sections
    /// (unchanged instances copied as read, created ones at the end of the
    /// last section), the ANCHOR and REFERENCE sections. Signatures are
    /// not kept (the data they signed may have changed).
    pub fn write_step<W: Write>(&self, out: W) -> io::Result<W> {
        let mut w = StepWriter::new(out);
        w.header(&self.header)?;
        let mut written = 0u64;
        self.wrote(0);
        let tick = |n: &mut u64| {
            *n += 1;
            if *n & 0x3ff == 0 {
                self.wrote(*n);
            }
        };
        let last = self.sections.len() - 1;
        let mut err: Option<io::Error> = None;
        let mut section = 0usize;
        let mut open = false;
        let begin = |w: &mut StepWriter<W>, k: usize| -> io::Result<()> {
            let s = &self.sections[k];
            w.begin_data(s.name.as_deref(), &s.schemas)
        };
        if let Some(base) = &self.base {
            base.for_each_raw(|pos, bytes| {
                let r = (|| -> io::Result<()> {
                    while section < last
                        && pos >= self.sections[section].first + self.sections[section].count
                    {
                        if open {
                            w.end_data()?;
                            open = false;
                        } else {
                            begin(&mut w, section)?;
                            w.end_data()?;
                        }
                        section += 1;
                    }
                    if !open {
                        begin(&mut w, section)?;
                        open = true;
                    }
                    if self.deleted.get(pos) {
                        return Ok(());
                    }
                    tick(&mut written);
                    match self.edit_at(pos) {
                        Some(e) => w.raw_instance(&self.statement(e)),
                        None => w.raw_instance(bytes),
                    }
                })();
                match r {
                    Ok(()) => true,
                    Err(e) => {
                        err = Some(e);
                        false
                    }
                }
            })?;
            if let Some(e) = err {
                return Err(e);
            }
        }
        while section < last {
            if !open {
                begin(&mut w, section)?;
            }
            w.end_data()?;
            open = false;
            section += 1;
        }
        if !open {
            begin(&mut w, section)?;
        }
        for (k, &id) in self.added.iter().enumerate() {
            let pos = self.base_len + k;
            if self.deleted.get(pos) {
                continue;
            }
            if let Some(e) = self.edits.get(&id) {
                tick(&mut written);
                w.raw_instance(&self.statement(e))?;
            }
        }
        self.wrote(written);
        w.end_data()?;
        w.anchors(&self.anchors)?;
        w.references(&self.references)?;
        w.finish()
    }

    /// Writes the model to `path`: Part 21 for `.ifc`, `.stp`, `.step`,
    /// `.p21`; ifcXML for `.ifcxml` and `.xml`; ifcZIP for `.ifczip` and
    /// `.zip`.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), ModelError> {
        let path = path.as_ref();
        let io = |e: io::Error| ModelError::Io(format!("writing {}: {e}", path.display()));
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let file = std::fs::File::create(path).map_err(io)?;
        let out = io::BufWriter::new(file);
        match ext.as_str() {
            "ifcxml" | "xml" => {
                crate::xml::write_ifcxml(self, out).map_err(io)?;
            }
            "ifczip" | "zip" => {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("model")
                    .to_string();
                let entry = format!("{stem}.ifc");
                crate::zipped::write_ifczip(self, out, &entry, crate::zipped::Inner::Step)
                    .map_err(io)?;
            }
            _ => {
                self.write_step(out).map_err(io)?;
            }
        }
        Ok(())
    }
}

/// Whether `v` holds a reference to `#id`.
fn refers_to(v: &Value, id: u64, depth: u32) -> bool {
    if depth > 64 {
        return false;
    }
    match v {
        Value::Ref(r) => *r == id,
        Value::Typed(_, inner) => refers_to(inner, id, depth + 1),
        Value::List(items) => items.iter().any(|x| refers_to(x, id, depth + 1)),
        _ => false,
    }
}

/// Removes the references to `#id` from `v`: `$` in its place, or the
/// elements of aggregates holding one. Whether anything changed.
fn unreference(v: &mut Value, id: u64, depth: u32) -> bool {
    if !refers_to(v, id, depth) {
        return false;
    }
    match v {
        Value::List(items) => {
            let before = items.len();
            items.retain(|x| !matches!(x, Value::Ref(r) if *r == id));
            items.retain(|x| !matches!(x, Value::Typed(..)) || !refers_to(x, id, depth + 1));
            let mut changed = items.len() != before;
            for x in items.iter_mut() {
                changed |= unreference(x, id, depth + 1);
            }
            changed
        }
        _ => {
            *v = Value::Null;
            true
        }
    }
}

/// The evaluator over a model ([`Model::query`]).
pub struct Query<'m> {
    eval: ifcforge_eval::Model<'m, Model>,
    model: &'m Model,
}

impl Drop for Query<'_> {
    fn drop(&mut self) {
        // The index stays valid until the model changes, which cannot
        // happen while the query borrows it.
        if let Some(r) = self.eval.take_reverse() {
            *self.model.reverse.borrow_mut() = Some(r);
        }
    }
}

impl std::fmt::Debug for Query<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Query")
    }
}

impl Query<'_> {
    /// Any attribute of `#id`, explicit, derived or inverse (`name` may be
    /// `ENTITY.name`). Values the evaluator builds (an instance made by an
    /// entity constructor in a derived expression) come back as
    /// `Value::Typed(ENTITY, List(attributes))`.
    pub fn get(&self, id: u64, name: &str) -> Result<Value, ModelError> {
        if self.eval.file.position(id).is_none() {
            return Err(not_found(id));
        }
        let v =
            ifcforge_eval::attribute(&self.eval, id, name).map_err(|e| ModelError::Eval(e.0))?;
        Ok(to_value(self.eval.ir, &v, 0))
    }

    /// The instances referencing `#id`: all of them for an empty `role`,
    /// else those referencing it through `ENTITY.attribute`.
    pub fn used_in(&self, id: u64, role: &str) -> Result<Vec<u64>, ModelError> {
        if self.eval.file.position(id).is_none() {
            return Err(not_found(id));
        }
        ifcforge_eval::used_in(&self.eval, id, role).map_err(|e| ModelError::Eval(e.0))
    }
}

/// A run-time value as a Part 21 value.
fn to_value(ir: &SchemaIr, v: &Val, depth: u32) -> Value {
    if depth > 64 {
        return Value::Null;
    }
    match v {
        Val::Indet => Value::Null,
        Val::Integer(i) => Value::Integer(*i),
        Val::Real(x) => Value::Real(*x),
        Val::String(s) => Value::String(s.to_string()),
        Val::Binary(bits) => {
            let n = bits.len();
            let mut bytes = vec![0u8; n.div_ceil(8)];
            let pad = bytes.len() * 8 - n;
            for (i, &b) in bits.iter().enumerate() {
                if b {
                    let k = pad + i;
                    bytes[k / 8] |= 0x80 >> (k % 8);
                }
            }
            Value::Binary(ifcforge_step::Binary { bits: n, bytes })
        }
        Val::Logical(l) => Value::Enumeration(
            match l {
                ifcforge_eval::Logical::True => "T",
                ifcforge_eval::Logical::False => "F",
                ifcforge_eval::Logical::Unknown => "U",
            }
            .into(),
        ),
        Val::Enum { item, .. } => Value::Enumeration(item.to_ascii_uppercase()),
        Val::Inst(i) | Val::Group(i, _) => match i {
            ifcforge_eval::Inst::File(id) => Value::Ref(*id),
            ifcforge_eval::Inst::Local(l) => {
                let parts: Vec<Value> = l
                    .partials
                    .borrow()
                    .iter()
                    .map(|(e, vals)| {
                        Value::Typed(
                            ir.entity(*e).name.to_ascii_uppercase(),
                            Box::new(Value::List(
                                vals.iter().map(|x| to_value(ir, x, depth + 1)).collect(),
                            )),
                        )
                    })
                    .collect();
                match <[Value; 1]>::try_from(parts) {
                    Ok([one]) => one,
                    Err(many) => Value::List(many),
                }
            }
        },
        Val::Agg(a) => Value::List(a.items.iter().map(|x| to_value(ir, x, depth + 1)).collect()),
        Val::Defined(_, inner) => to_value(ir, inner, depth + 1),
    }
}

impl Population for Model {
    fn len(&self) -> usize {
        self.base_len + self.added.len()
    }

    fn id(&self, position: usize) -> u64 {
        self.id_at(position)
    }

    fn position(&self, id: u64) -> Option<usize> {
        if let Some(e) = self.edits.get(&id) {
            return Some(e.pos);
        }
        let pos = self.base.as_ref()?.position(id)?;
        (!self.deleted.get(pos)).then_some(pos)
    }

    fn type_index(&self, position: usize) -> u32 {
        if self.deleted.get(position) {
            return DELETED;
        }
        match self.edit_at(position) {
            Some(e) => e.ty,
            None if position < self.base_len => self
                .base
                .as_ref()
                .map_or(DELETED, |b| b.type_index(position)),
            None => DELETED,
        }
    }

    fn type_names(&self) -> &[String] {
        &self.type_names
    }

    fn decode_at(&self, position: usize) -> Result<Instance, DecodeError> {
        if self.deleted.get(position) {
            return Err(DecodeError {
                offset: 0,
                message: "the instance was deleted".into(),
            });
        }
        match self.edit_at(position) {
            Some(e) => decode_instance(&self.statement(e), self.options.strict),
            None => match &self.base {
                Some(b) if position < self.base_len => b.decode_at(position),
                _ => Err(DecodeError {
                    offset: 0,
                    message: "no instance at this position".into(),
                }),
            },
        }
    }

    fn for_each_instance(
        &self,
        f: &mut dyn FnMut(usize, Result<Instance, DecodeError>) -> bool,
    ) -> io::Result<()> {
        let strict = self.options.strict;
        self.for_each_raw_instance(&mut |pos, bytes| f(pos, decode_instance(bytes, strict)))
    }

    fn for_each_raw_instance(&self, f: &mut dyn FnMut(usize, &[u8]) -> bool) -> io::Result<()> {
        let mut go_on = true;
        if let Some(base) = &self.base {
            base.for_each_raw(|pos, bytes| {
                if self.deleted.get(pos) {
                    return true;
                }
                go_on = match self.edit_at(pos) {
                    Some(e) => f(pos, &self.statement(e)),
                    None => f(pos, bytes),
                };
                go_on
            })?;
        }
        if !go_on {
            return Ok(());
        }
        for (k, &id) in self.added.iter().enumerate() {
            let pos = self.base_len + k;
            if self.deleted.get(pos) {
                continue;
            }
            if let Some(e) = self.edits.get(&id) {
                if !f(pos, &self.statement(e)) {
                    break;
                }
            }
        }
        Ok(())
    }

    fn span(&self, position: usize) -> (u64, u64) {
        if position < self.base_len && !self.edited.get(position) {
            self.base.as_ref().map_or((0, 0), |b| b.span(position))
        } else {
            (0, 0)
        }
    }

    fn options(&self) -> &ReadOptions {
        &self.options
    }

    fn spill_failed(&self) -> bool {
        self.log.failed() || self.base.as_ref().is_some_and(|b| b.spill_failed())
    }

    fn references(&self) -> &[ExternalReference] {
        &self.references
    }
}
