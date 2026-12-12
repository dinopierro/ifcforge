// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Migration of a model to another schema (another IFC version), with a
//! report of everything that changed and everything that was lost.
//!
//! The conversion is driven by the two schemas: each instance keeps its
//! id; its entity is the one of the same name in the target schema, or a
//! renamed one, or its nearest supertype that exists there; each attribute
//! is matched by name and its value converted to the target type (numbers,
//! enumeration items, typed values in SELECTs, references that must still
//! fit). What the schemas cannot tell comes from the migration tables of
//! [`table`] (renames, fallbacks, defaults) and the built-in conversions of
//! [`transforms`] (tessellated geometry, dates). Nothing is dropped in
//! silence: every change is counted in the [`MigrationReport`], with a few
//! instance ids as examples.
//!
//! Instances are converted one at a time while reading the source and
//! written as Part 21 to a store that spills beyond the memory budget; the
//! result is then opened as a [`Model`], so memory stays bounded whatever
//! the size of the model.

pub mod report;
pub mod table;
mod transforms;

use std::collections::HashMap;
use std::io::{self, Write};
use std::rc::Rc;

use ifcforge_schema::{Entity, EntityId, SchemaIr, TypeRef, Underlying};
use ifcforge_step::spill::{SpillFactory, SpillVec};
use ifcforge_step::{
    ByteSource, COMPLEX, DELETED, Header, InstanceBody, Population, Record, StepWriter, Value,
};

pub use report::{Change, ChangeKind, MigrationReport, MigrationStep, Verdict};
pub use table::{Generation, Table};

use crate::{Model, ModelError, OpenOptions};

/// Told how a migration advances: stage, done, total (0: unknown), detail.
pub type MigrateProgress = Rc<dyn Fn(&str, u64, u64, &str)>;

/// Gives the compiled schema of a registry id (`IFC4_ADD2_TC1`...).
pub type SchemaProvider<'a> = dyn FnMut(&str) -> Result<Rc<SchemaIr>, ModelError> + 'a;

/// How to migrate.
#[derive(Clone, Default)]
pub struct MigrateOptions {
    /// Memory budget and spill store of the intermediate and resulting
    /// models (and the progress of reading them).
    pub open: OpenOptions,
    /// Progress of the conversion itself.
    pub progress: Option<MigrateProgress>,
    /// Use the built-in tables between IFC generations (default true when
    /// built with [`MigrateOptions::new`]).
    pub tables: bool,
    /// Instance ids kept as examples of each change.
    pub examples: usize,
}

impl MigrateOptions {
    pub fn new() -> Self {
        MigrateOptions {
            tables: true,
            examples: 5,
            ..MigrateOptions::default()
        }
    }
}

impl std::fmt::Debug for MigrateOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MigrateOptions")
            .field("open", &self.open)
            .field("tables", &self.tables)
            .field("examples", &self.examples)
            .finish_non_exhaustive()
    }
}

/// The registry entry of a migration target: a registry id
/// (`IFC4X3_ADD2`), a `FILE_SCHEMA` name, or a generation (`IFC2X3`,
/// `IFC4`, `IFC4X3`: its current release).
pub fn target_entry(name: &str) -> Option<&'static ifcforge_schema::registry::SchemaEntry> {
    use ifcforge_schema::registry;
    let n = up(name);
    let short = match n.as_str() {
        "IFC2X2" => Some(Generation::Ifc2x2),
        "IFC2X3" => Some(Generation::Ifc2x3),
        "IFC4" => Some(Generation::Ifc4),
        "IFC4X3" => Some(Generation::Ifc4x3),
        "IFC4X4" => Some(Generation::Ifc4x4),
        _ => None,
    };
    if let Some(g) = short {
        return registry::by_id(g.canonical());
    }
    registry::by_id(&n).or_else(|| registry::resolve_file_schema(&n).map(|(e, _)| e))
}

/// The schemas a migration goes through: the target, preceded by the
/// canonical schema of each generation in between (IFC2X3 to IFC4X3 goes
/// through IFC4), with the table of each step.
pub fn route(source: &str, target_id: &str, tables: bool) -> Vec<(String, Option<Table>)> {
    let (Some(from), Some(to)) = (Generation::of(source), Generation::of(target_id)) else {
        return vec![(target_id.to_string(), None)];
    };
    // A version below the canonical schema of its generation (IFC2X below
    // IFC2X2) with a table of its own: reached through the canonical one.
    let below = table::BELOW.iter().find(|(g, ids, _)| {
        *g == to
            && ids.iter().any(|i| i.eq_ignore_ascii_case(target_id))
            && !ids.iter().any(|i| {
                i.eq_ignore_ascii_case(source)
                    || ifcforge_schema::registry::by_id(i)
                        .is_some_and(|e| e.express.eq_ignore_ascii_case(source))
            })
    });
    if let (true, Some((g, _, name))) = (tables, below) {
        let mut steps = if from == to {
            Vec::new()
        } else {
            route(source, g.canonical(), true)
        };
        steps.push((target_id.to_string(), table::builtin_named(name)));
        return steps;
    }
    if !tables || from == to {
        return vec![(target_id.to_string(), None)];
    }
    let all = Generation::ALL;
    let (a, b) = (
        all.iter().position(|g| *g == from).unwrap_or(0),
        all.iter().position(|g| *g == to).unwrap_or(0),
    );
    let path: Vec<Generation> = if a < b {
        all[a..=b].to_vec()
    } else {
        all[b..=a].iter().rev().copied().collect()
    };
    let mut steps = Vec::new();
    for (k, w) in path.windows(2).enumerate() {
        let last = k + 2 == path.len();
        let id = if last {
            target_id.to_string()
        } else {
            w[1].canonical().to_string()
        };
        steps.push((id, table::builtin(w[0], w[1])));
    }
    steps
}

/// Migrates `model` to the schema of registry id `target` (or the
/// target IR given by `provide`), through the generations in between.
/// Returns the migrated model and the report.
pub fn migrate(
    model: &Model,
    target: &str,
    provide: &mut SchemaProvider<'_>,
    options: &MigrateOptions,
) -> Result<(Model, MigrationReport), ModelError> {
    let source_name = model.schema().name.clone();
    let steps = route(&source_name, target, options.tables);
    let mut report = MigrationReport::new(&source_name);
    let mut current: Option<Model> = None;
    let count = steps.len();
    for (k, (id, table)) in steps.into_iter().enumerate() {
        let ir = provide(&id)?;
        let from = current.as_ref().unwrap_or(model);
        let detail = format!("{} to {}", from.schema().name, ir.name);
        let table = table.unwrap_or_default();
        let bytes = SpillBytes::new(
            options.open.memory_budget.map(|b| (b / 4).max(1 << 16)),
            options.open.spill.clone(),
        );
        let (bytes, step) = migrate_step(from, &ir, &table, bytes, options, k, &detail)?;
        report.add_step(step);
        if let Some(p) = &options.progress {
            p("opening the result", 0, 0, &detail);
        }
        let mut open = options.open.clone();
        open.read_only = false;
        let ir2 = Rc::clone(&ir);
        let mut resolve = move |_: Option<&str>| Ok(Rc::clone(&ir2));
        let next = Model::open_with(Box::new(bytes), open, &mut resolve)?;
        current = Some(next);
        if k + 1 == count {
            report.target_schema = ir.name.clone();
        }
    }
    let result = match current {
        Some(m) => m,
        None => return Err(ModelError::Schema("no target schema".into())),
    };
    report.finish();
    Ok((result, report))
}

/// One step: converts every instance of `model` to `target` with `table`,
/// writing Part 21 to `out`.
pub fn migrate_step<W: Write>(
    model: &Model,
    target: &SchemaIr,
    table: &Table,
    out: W,
    options: &MigrateOptions,
    step: usize,
    detail: &str,
) -> Result<(W, MigrationStep), ModelError> {
    let mut m = Migrator::new(model, target, table, options, step);
    m.find_orphans();
    m.find_dependents();
    let mut w = StepWriter::new(out);
    let io = |e: io::Error| ModelError::Io(format!("writing the migrated model: {e}"));
    w.header(&target_header(&model.header, &target.name))
        .map_err(io)?;
    w.begin_data(None, &[]).map_err(io)?;
    let total = model.len() as u64;
    let progress = options.progress.clone();
    if let Some(p) = &progress {
        p("converting instances", 0, total, detail);
    }
    let mut done = 0u64;
    let mut failure: Option<ModelError> = None;
    let mut text = String::new();
    let names: Vec<String> = Population::type_names(model).to_vec();
    let mut identity: Vec<Option<Option<Raw>>> = vec![None; names.len()];
    let mut line = Vec::new();
    let refs_kept = m.references_kept(&names);
    model
        .for_each_raw_instance(&mut |pos, bytes| {
            done += 1;
            if done & 0x3ff == 0 {
                if let Some(p) = &progress {
                    p("converting instances", done, total, detail);
                }
            }
            let r = (|| -> Result<(), ModelError> {
                // Instances that do not change are copied as they are.
                let t = Population::type_index(model, pos) as usize;
                if refs_kept && t < names.len() && !m.orphans.contains(&Population::id(model, pos))
                {
                    if identity[t].is_none() {
                        identity[t] = Some(m.identity(&names[t]));
                    }
                    if let Some(Some(raw)) = identity[t].as_ref().filter(|r| {
                        !matches!(r, Some(r) if r.uniques
                                || (r.empties && bytes.windows(2).any(|w| w == b"()")))
                    }) {
                        let close = bytes.iter().rposition(|&b| b == b')');
                        if let (0, _) | (_, Some(_)) = (raw.extra, close) {
                            m.read += 1;
                            m.written += 1;
                            m.current = Population::id(model, pos);
                            for (new, old) in &raw.renamed {
                                m.note(
                                    ChangeKind::AttributeRenamed,
                                    &raw.entity,
                                    Some(new),
                                    Some(old),
                                    Some(new),
                                );
                            }
                            for (k, a, from, to) in &raw.retyped {
                                if param_set(bytes, *k) {
                                    m.note(
                                        ChangeKind::TypeChanged,
                                        &raw.entity,
                                        Some(a),
                                        Some(from),
                                        Some(to),
                                    );
                                }
                            }
                            if raw.extra == 0 {
                                w.raw_instance(bytes).map_err(io)?;
                            } else if let Some(c) = close {
                                line.clear();
                                line.extend_from_slice(&bytes[..c]);
                                for _ in 0..raw.extra {
                                    line.extend_from_slice(b",$");
                                }
                                line.extend_from_slice(&bytes[c..]);
                                w.raw_instance(&line).map_err(io)?;
                            }
                            return Ok(());
                        }
                    }
                }
                let inst = ifcforge_step::decode_instance(bytes, false)
                    .map_err(|e| ModelError::Decode(e.message))?;
                m.read += 1;
                if m.orphans.contains(&inst.id) {
                    m.dropped += 1;
                    let name = m.display(inst.body.records()[0].name.as_str());
                    m.current = inst.id;
                    m.note(ChangeKind::EntityOrphaned, &name, None, None, None);
                    return m.drain(&mut w);
                }
                if let Some(body) = m.instance(inst.id, &inst.body) {
                    m.write(&mut w, &mut text, inst.id, &body)?;
                }
                m.drain(&mut w)
            })();
            match r {
                Ok(()) => true,
                Err(e) => {
                    failure = Some(e);
                    false
                }
            }
        })
        .map_err(io)?;
    if let Some(e) = failure {
        return Err(e);
    }
    if let Some(p) = &progress {
        p("converting instances", total, total, detail);
    }
    w.end_data().map_err(io)?;
    let out = w.finish().map_err(io)?;
    let step = m.into_step(&model.schema().name, &target.name, table);
    Ok((out, step))
}

fn target_header(h: &Header, schema: &str) -> Header {
    let mut h = h.clone();
    for r in &mut h.entities {
        if r.name.eq_ignore_ascii_case("FILE_SCHEMA") {
            r.params = vec![Value::List(vec![Value::String(schema.to_string())])];
        }
    }
    if !h
        .entities
        .iter()
        .any(|r| r.name.eq_ignore_ascii_case("FILE_SCHEMA"))
    {
        h.entities.push(Record {
            name: "FILE_SCHEMA".into(),
            params: vec![Value::List(vec![Value::String(schema.to_string())])],
        });
    }
    h
}

/// Bytes kept within a budget, spilled beyond it: written as Part 21, read
/// back as the source of the migrated model.
#[derive(Debug)]
pub struct SpillBytes(SpillVec<u8>);

impl SpillBytes {
    pub fn new(budget: Option<usize>, factory: Option<SpillFactory>) -> Self {
        SpillBytes(SpillVec::new(budget, factory))
    }
}

impl Write for SpillBytes {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl ByteSource for SpillBytes {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let len = self.0.len() as u64;
        if offset >= len {
            return Ok(0);
        }
        let n = buf.len().min((len - offset) as usize);
        self.0.read_range(offset as usize, &mut buf[..n])?;
        Ok(n)
    }
}

// ---------------------------------------------------------------------------
// Types of the two schemas
// ---------------------------------------------------------------------------

/// `ty` with plain defined types (aliases) followed to the type below.
pub(crate) fn ultimate<'a>(ir: &'a SchemaIr, ty: &'a TypeRef) -> &'a TypeRef {
    let mut t = ty;
    for _ in 0..64 {
        match t {
            TypeRef::Defined { id, .. } => {
                match ir.types.get(*id as usize).map(|d| &d.underlying) {
                    Some(Underlying::Alias { ultimate, .. }) => t = ultimate,
                    _ => return t,
                }
            }
            _ => return t,
        }
    }
    t
}

/// The EXPRESS spelling of a type.
pub(crate) fn label(ty: &TypeRef) -> String {
    match ty {
        TypeRef::Binary { .. } => "BINARY".into(),
        TypeRef::Boolean => "BOOLEAN".into(),
        TypeRef::Integer => "INTEGER".into(),
        TypeRef::Logical => "LOGICAL".into(),
        TypeRef::Number => "NUMBER".into(),
        TypeRef::Real { .. } => "REAL".into(),
        TypeRef::String { .. } => "STRING".into(),
        TypeRef::Defined { name, .. } | TypeRef::Entity { name, .. } => name.clone(),
        TypeRef::Aggregation(a) => {
            let bound = |b: &ifcforge_schema::Bound| match b {
                ifcforge_schema::Bound::Fixed(n) => n.to_string(),
                ifcforge_schema::Bound::Unbounded => "?".into(),
                ifcforge_schema::Bound::Expr(_) => "expr".into(),
            };
            format!(
                "{} [{}:{}] OF {}",
                format!("{:?}", a.aggregation).to_ascii_uppercase(),
                bound(&a.lower),
                bound(&a.upper),
                label(&a.element)
            )
        }
        TypeRef::Generic { .. } => "GENERIC".into(),
        TypeRef::GenericEntity { .. } => "GENERIC_ENTITY".into(),
        TypeRef::Aggregate { of, .. } => format!("AGGREGATE OF {}", label(of)),
    }
}

/// Whether a type is an enumeration with the item NOTDEFINED.
fn has_notdefined(ir: &SchemaIr, ty: &TypeRef) -> bool {
    matches!(ultimate(ir, ty), TypeRef::Defined { id, .. }
        if matches!(&ir.defined_type(*id).underlying, Underlying::Enumeration { all_items, .. }
            if all_items.iter().any(|x| x.eq_ignore_ascii_case("NOTDEFINED"))))
}

/// What migrating a model of schema `source` (a registry id) to `target`
/// changes, by entity and attribute, through the generations in between
/// (as [`migrate`] does), without a model: [`compare`] for each step.
pub fn preview(
    source: &str,
    target: &str,
    provide: &mut SchemaProvider<'_>,
    tables: bool,
) -> Result<Vec<Change>, ModelError> {
    let unknown = |n: &str| ModelError::Schema(format!("'{n}' is not a known IFC schema"));
    let from = target_entry(source).ok_or_else(|| unknown(source))?;
    let to = target_entry(target).ok_or_else(|| unknown(target))?;
    let mut prev = provide(from.id)?;
    let mut out = Vec::new();
    for (k, (id, table)) in route(&prev.name, to.id, tables).into_iter().enumerate() {
        let next = provide(&id)?;
        let table = table.unwrap_or_default();
        for mut c in compare(&prev, &next, &table) {
            c.step = k;
            out.push(c);
        }
        prev = next;
    }
    Ok(out)
}

/// The references of a value (a reference or a list of them).
fn list_refs(v: Value) -> Vec<u64> {
    match v {
        Value::Ref(x) => vec![x],
        Value::List(items) => items
            .into_iter()
            .filter_map(|i| if let Value::Ref(x) = i { Some(x) } else { None })
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether a value changes type: other names, except a simple type and a
/// defined type that only names it (BOOLEAN and IfcBoolean).
fn type_changes(s: &SchemaIr, st: &TypeRef, d: &SchemaIr, dt: &TypeRef) -> bool {
    let (a, b) = (label(st), label(dt));
    if a.eq_ignore_ascii_case(&b) {
        return false;
    }
    // Aggregates: what matters is the elements (LIST or SET is written
    // the same way).
    if let (TypeRef::Aggregation(x), TypeRef::Aggregation(y)) = (ultimate(s, st), ultimate(d, dt)) {
        return type_changes(s, &x.element, d, &y.element);
    }
    // References: each one is checked against the target type.
    let refs = |ir: &SchemaIr, t: &TypeRef| match ultimate(ir, t) {
        TypeRef::Entity { .. } => true,
        TypeRef::Defined { id, .. } => {
            matches!(ir.defined_type(*id).underlying, Underlying::Select { .. })
        }
        _ => false,
    };
    if refs(s, st) && refs(d, dt) {
        return false;
    }
    let simple = |t: &TypeRef| {
        matches!(
            t,
            TypeRef::Boolean
                | TypeRef::Logical
                | TypeRef::Integer
                | TypeRef::Real { .. }
                | TypeRef::Number
                | TypeRef::String { .. }
                | TypeRef::Binary { .. }
        )
    };
    let (ua, ub) = (ultimate(s, st), ultimate(d, dt));
    let same_simple = label(ua).eq_ignore_ascii_case(&label(ub));
    !((simple(st) || simple(dt)) && same_simple)
}

/// Whether an instance of `ent` may be the value of `ty`.
pub(crate) fn fits(ir: &SchemaIr, ent: EntityId, ty: &TypeRef) -> bool {
    match ultimate(ir, ty) {
        TypeRef::Entity { id, .. } => ir.is_subtype_of(ent, *id),
        TypeRef::Defined { id, .. } => {
            match &ir.defined_type(*id).underlying {
                Underlying::Select {
                    generic_entity,
                    leaves,
                    ..
                } => *generic_entity
                    || leaves.iter().any(
                        |l| matches!(l, TypeRef::Entity { id: e, .. } if ir.is_subtype_of(ent, *e)),
                    ),
                _ => false,
            }
        }
        TypeRef::GenericEntity { .. } | TypeRef::Generic { .. } => true,
        _ => false,
    }
}

/// Whether a value of defined type `tid` may be given (typed) to `ty`.
pub(crate) fn select_allows(ir: &SchemaIr, ty: &TypeRef, tid: u32) -> bool {
    match ultimate(ir, ty) {
        TypeRef::Defined { id, .. } => match &ir.defined_type(*id).underlying {
            Underlying::Select { leaves, .. } => leaves
                .iter()
                .any(|l| matches!(l, TypeRef::Defined { id, .. } if *id == tid)),
            _ => false,
        },
        _ => false,
    }
}

fn is_select(ir: &SchemaIr, ty: &TypeRef) -> bool {
    matches!(ultimate(ir, ty), TypeRef::Defined { id, .. }
        if matches!(ir.defined_type(*id).underlying, Underlying::Select { .. }))
}

/// The element type of an aggregate type.
fn element<'a>(ir: &'a SchemaIr, ty: &'a TypeRef) -> Option<&'a TypeRef> {
    match ultimate(ir, ty) {
        TypeRef::Aggregation(a) => Some(&a.element),
        _ => None,
    }
}

/// Whether entity `e` (in `ir`) is entity `ancestor` or below it, by name.
fn below(ir: &SchemaIr, e: EntityId, ancestor: &str) -> bool {
    ir.entity_by_name(ancestor)
        .is_some_and(|a| ir.is_subtype_of(e, a.id))
}

/// The supertypes of `e`, nearest first (breadth-first).
fn ancestors(ir: &SchemaIr, e: EntityId) -> Vec<EntityId> {
    let mut out = Vec::new();
    let mut queue = std::collections::VecDeque::from([e]);
    while let Some(x) = queue.pop_front() {
        for s in &ir.entity(x).supertypes {
            if !out.contains(&s.id) {
                out.push(s.id);
                queue.push_back(s.id);
            }
        }
    }
    out
}

fn up(s: &str) -> String {
    s.to_ascii_uppercase()
}

// ---------------------------------------------------------------------------
// The plan of each entity
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum How {
    Same,
    Renamed,
    /// Became its supertype (named).
    Generalized(String),
    /// Became the fallback entity of an ancestor (named).
    Fallback(String),
    Dropped,
    /// References to it are replaced by the elements of an attribute.
    Inline(String),
    /// A built-in conversion.
    Transform(String),
    /// Removed: its data goes into the values that referenced it.
    Absorbed,
    /// Became the subtype its type object names (a table `specialize`).
    Specialized,
}

#[derive(Debug, Clone)]
enum From {
    /// The source parameter at this position.
    Src(usize),
    /// The value of a derived attribute of the source, evaluated.
    Derived(String),
    Default(table::Default),
    /// `*`: derived in the target.
    Star,
    Unset,
}

#[derive(Debug)]
struct Plan {
    /// The source entity, if the source schema knows it.
    src: Option<EntityId>,
    how: How,
    target: Option<EntityId>,
    /// One per parameter of the target entity.
    slots: Vec<From>,
    /// Source parameters with no place in the target.
    unused: Vec<usize>,
    /// Source parameter renamed: (target slot, source name).
    renamed: Vec<(usize, String)>,
    /// Where the original entity name goes, and the PredefinedType slot.
    name_slot: Option<usize>,
    predefined: Option<usize>,
    /// (slot, old, new) string replacements.
    strings: Vec<(usize, String, String)>,
    /// (slot, source slot) of deprecated attributes left unset.
    unsets: Vec<(usize, usize)>,
    /// (slot, wrapper entity, wrapper slot).
    wraps: Vec<(usize, EntityId, usize)>,
    /// Defaults of mandatory slots whose value may convert to nothing.
    backup: Vec<(usize, table::Default)>,
    /// Whether the entity is a relationship (dropped when a mandatory
    /// aggregate ends up with too few elements).
    relationship: bool,
}

/// How instances of an entity are copied without decoding them.
#[derive(Debug, Clone)]
struct Raw {
    /// Optional attributes the target adds at the end.
    extra: usize,
    entity: String,
    /// (new, old) attribute names, for the report.
    renamed: Vec<(String, String)>,
    /// Attributes whose type changes (values written the same way):
    /// (position, name, from, to), for the report.
    retyped: Vec<(usize, String, String, String)>,
    /// Whether an optional aggregate that cannot be empty may be written
    /// `()` (then decoded, to be written `$`).
    empties: bool,
    /// Whether a LIST OF UNIQUE references may repeat one (decoded, to be
    /// written without the repetition).
    uniques: bool,
}

/// Whether top-level parameter `k` of a Part 21 instance statement has a
/// value (is not `$`), scanning the text without decoding it.
fn param_set(statement: &[u8], k: usize) -> bool {
    let Some(open) = statement.iter().position(|&b| b == b'(') else {
        return false;
    };
    let (mut depth, mut index, mut quoted) = (0usize, 0usize, false);
    let mut start = open + 1;
    let mut i = open + 1;
    while i < statement.len() {
        let b = statement[i];
        if quoted {
            if b == b'\'' {
                if statement.get(i + 1) == Some(&b'\'') {
                    i += 1;
                } else {
                    quoted = false;
                }
            }
        } else {
            match b {
                b'\'' => quoted = true,
                b'(' => depth += 1,
                b')' | b',' if depth == 0 => {
                    if index == k {
                        let p = statement[start..i].trim_ascii();
                        return p != b"$";
                    }
                    if b == b')' {
                        return false;
                    }
                    index += 1;
                    start = i + 1;
                }
                b')' => depth -= 1,
                _ => {}
            }
        }
        i += 1;
    }
    false
}

/// Where a value is, for the report.
#[derive(Debug, Clone)]
struct Site {
    entity: String,
    attribute: String,
    wrap: Option<(EntityId, usize)>,
}

pub(crate) struct Migrator<'a> {
    pub(crate) src: &'a Model,
    s: &'a SchemaIr,
    pub(crate) d: &'a SchemaIr,
    table: &'a Table,
    plans: HashMap<String, Rc<Plan>>,
    firsts: HashMap<String, Option<u64>>,
    /// Placements and shapes of removed products, removed with them.
    orphans: std::collections::HashSet<u64>,
    /// Objects typed by a type object that names a more specific entity
    /// of the target (table `specialize`): object → that entity. Built on
    /// first use.
    typed: Option<HashMap<u64, EntityId>>,
    /// Property sets renamed so that no object has two of one name (table
    /// correction `unique-names`), computed on first use.
    pub(crate) pset_renames: Option<HashMap<u64, String>>,
    /// Properties to add to a property set when it is written (table
    /// `attribute-into`): from the attributes of the instance it belongs to.
    pub(crate) pending_props: HashMap<u64, Vec<(String, Value)>>,
    /// Objects decomposed by several relationships of one entity: the
    /// relationships, by id (table correction `single-decomposition`).
    pub(crate) decompositions: Option<HashMap<u64, Vec<u64>>>,
    /// Standard properties renamed or whose value type changed (tables
    /// `property-name`, `property-type`): property → (new name, (old
    /// type, new type)), computed on first use.
    pub(crate) standard: Option<HashMap<u64, transforms::StandardChange>>,
    /// While an aggregate is converted: its elements a wrapper takes.
    wrapped: Option<Vec<Value>>,
    /// The table corrections of each target entity: its own and those of
    /// its supertypes, without those the file does not need.
    adjusts: HashMap<EntityId, Rc<[String]>>,
    /// Local placements several products use → the first product (table
    /// correction `own-placement`), computed on first use.
    shared: Option<Rc<HashMap<u64, u64>>>,
    /// Items of CSG representations to wrap in IfcCsgSolid (table
    /// correction `csg-solids`), computed on first use, and the wrappers
    /// made so far.
    csg: Option<Rc<std::collections::HashSet<u64>>>,
    csg_wrappers: HashMap<u64, u64>,
    /// The target schema's rules evaluated on values (made on first use).
    type_check: Option<ifcforge_eval::Model<'a, Model>>,
    /// Instances created while converting the current one, as Part 21
    /// lines (spilled beyond the budget: a large mesh makes many).
    pending: SpillBytes,
    pending_len: u64,
    budget: Option<usize>,
    spill: Option<SpillFactory>,
    next_id: u64,
    changes: report::Collector,
    current: u64,
    read: u64,
    written: u64,
    created: u64,
    dropped: u64,
}

impl<'a> Migrator<'a> {
    /// The table corrections (`adjust`) of target entity `te`: those
    /// written for it and for its supertypes, in that order.
    fn adjusts_of(&mut self, te: EntityId) -> Rc<[String]> {
        if let Some(a) = self.adjusts.get(&te) {
            return a.clone();
        }
        let d = self.d;
        let mut all: Vec<String> = Vec::new();
        let mut chain = vec![te];
        chain.extend(ancestors(d, te));
        for e in chain {
            if let Some(rules) = self.table.adjust.get(&up(&d.entity(e).name)) {
                for r in rules {
                    // A correction this file does not need keeps the
                    // instances on the fast path.
                    if r == "own-placement" && self.shared_placements().is_empty() {
                        continue;
                    }
                    if r == "csg-solids" && self.csg_items().is_empty() {
                        continue;
                    }
                    if !all.contains(r) {
                        all.push(r.clone());
                    }
                }
            }
        }
        let all: Rc<[String]> = all.into();
        self.adjusts.insert(te, all.clone());
        all
    }

    /// Local placements several products use → the first of them.
    pub(crate) fn shared_placements(&mut self) -> Rc<HashMap<u64, u64>> {
        if self.shared.is_none() {
            self.shared = Some(Rc::new(transforms::shared_placements(self)));
        }
        self.shared.clone().unwrap_or_default()
    }

    /// Items of CSG representations the target wraps in IfcCsgSolid.
    pub(crate) fn csg_items(&mut self) -> Rc<std::collections::HashSet<u64>> {
        if self.csg.is_none() {
            self.csg = Some(Rc::new(transforms::csg_items(self)));
        }
        self.csg.clone().unwrap_or_default()
    }

    /// The IfcCsgSolid wrapping item `#item` (made on first use).
    pub(crate) fn csg_wrapper(&mut self, item: u64) -> Option<u64> {
        if let Some(w) = self.csg_wrappers.get(&item) {
            return Some(*w);
        }
        let w = self.make("IfcCsgSolid", &[("TreeRootExpression", Value::Ref(item))])?;
        self.csg_wrappers.insert(item, w);
        Some(w)
    }

    /// Whether `value` meets the WHERE rules of defined type `t` of the
    /// target schema.
    pub(crate) fn meets_type_rules(&mut self, t: u32, value: &ifcforge_eval::Val) -> bool {
        let (src, d) = (self.src, self.d);
        let check = self
            .type_check
            .get_or_insert_with(|| ifcforge_eval::Model::new(src, d));
        ifcforge_eval::meets_type_rules(check, t, value)
    }

    fn new(
        src: &'a Model,
        d: &'a SchemaIr,
        table: &'a Table,
        options: &MigrateOptions,
        step: usize,
    ) -> Self {
        let next_id = src.ids().max().unwrap_or(0) + 1;
        Migrator {
            src,
            s: src.schema(),
            d,
            table,
            plans: HashMap::new(),
            firsts: HashMap::new(),
            orphans: Default::default(),
            typed: None,
            pset_renames: None,
            pending_props: HashMap::new(),
            decompositions: None,
            standard: None,
            wrapped: None,
            adjusts: HashMap::new(),
            shared: None,
            csg: None,
            csg_wrappers: HashMap::new(),
            type_check: None,
            pending: SpillBytes::new(None, None),
            pending_len: 0,
            budget: options.open.memory_budget.map(|b| (b / 8).max(1 << 16)),
            spill: options.open.spill.clone(),
            next_id,
            changes: report::Collector::new(options.examples, step),
            current: 0,
            read: 0,
            written: 0,
            created: 0,
            dropped: 0,
        }
    }

    fn into_step(self, from: &str, to: &str, table: &Table) -> MigrationStep {
        MigrationStep {
            from: from.to_string(),
            to: to.to_string(),
            table: (!table.name.is_empty()).then(|| table.name.clone()),
            instances_read: self.read,
            instances_written: self.written,
            instances_created: self.created,
            instances_dropped: self.dropped,
            changes: self.changes.into_changes(),
        }
    }

    fn write<W: Write>(
        &mut self,
        w: &mut StepWriter<W>,
        text: &mut String,
        id: u64,
        body: &InstanceBody,
    ) -> Result<(), ModelError> {
        text.clear();
        ifcforge_step::encode_instance(id, body, text)
            .map_err(|e| ModelError::Value(format!("#{id}: {}", e.0)))?;
        w.raw_instance(text.as_bytes())
            .map_err(|e| ModelError::Io(format!("writing the migrated model: {e}")))?;
        self.written += 1;
        Ok(())
    }

    /// Records a change at the current instance.
    pub(crate) fn note(
        &mut self,
        kind: ChangeKind,
        entity: &str,
        attribute: Option<&str>,
        from: Option<&str>,
        to: Option<&str>,
    ) {
        let id = self.current;
        self.changes.add(kind, entity, attribute, from, to, id);
    }

    /// A new instance of target entity `entity` with the attributes given
    /// by name (the others `$`); returns its id.
    /// A new instance converted from source instance `#id` as `#id`
    /// itself is (a copy for another user of it).
    pub(crate) fn copy_converted(&mut self, id: u64) -> Option<u64> {
        let inst = self.src.instance(id).ok()?;
        let current = self.current;
        let body = self.instance(id, &inst.body);
        self.current = current;
        let body = body?;
        let new = self.next_id;
        self.next_id += 1;
        let mut text = String::new();
        ifcforge_step::encode_instance(new, &body, &mut text).ok()?;
        text.push('\n');
        if self.pending_len == 0 {
            self.pending = SpillBytes::new(self.budget, self.spill.clone());
        }
        self.pending.write_all(text.as_bytes()).ok()?;
        self.pending_len += 1;
        Some(new)
    }

    pub(crate) fn make(&mut self, entity: &str, values: &[(&str, Value)]) -> Option<u64> {
        let e = self.d.entity_by_name(entity)?;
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
            if let Some(i) = e
                .layout
                .iter()
                .position(|s| s.name.eq_ignore_ascii_case(name))
            {
                params[i] = v.clone();
            }
        }
        let id = self.next_id;
        self.next_id += 1;
        let mut text = String::new();
        let body = InstanceBody::Simple(Record {
            name: up(&e.name),
            params,
        });
        ifcforge_step::encode_instance(id, &body, &mut text).ok()?;
        text.push('\n');
        if self.pending_len == 0 {
            self.pending = SpillBytes::new(self.budget, self.spill.clone());
        }
        self.pending.write_all(text.as_bytes()).ok()?;
        self.pending_len += 1;
        self.note(ChangeKind::InstanceCreated, &e.name, None, None, None);
        Some(id)
    }

    /// Writes the instances created so far.
    fn drain<W: Write>(&mut self, w: &mut StepWriter<W>) -> Result<(), ModelError> {
        if self.pending_len == 0 {
            return Ok(());
        }
        let io = |e: io::Error| ModelError::Io(format!("writing the migrated model: {e}"));
        let total = ByteSource::len(&self.pending);
        let mut at = 0u64;
        let mut buf = vec![0u8; 1 << 16];
        let mut carry: Vec<u8> = Vec::new();
        while at < total {
            let n = self.pending.read_at(at, &mut buf).map_err(io)?;
            if n == 0 {
                break;
            }
            at += n as u64;
            carry.extend_from_slice(&buf[..n]);
            if let Some(last) = carry.iter().rposition(|&b| b == b'\n') {
                w.raw_instance(&carry[..last]).map_err(io)?;
                carry.drain(..=last);
            }
        }
        self.written += self.pending_len;
        self.created += self.pending_len;
        self.pending_len = 0;
        self.pending = SpillBytes::new(None, None);
        Ok(())
    }

    fn plan(&mut self, name: &str) -> Rc<Plan> {
        let key = up(name);
        if let Some(p) = self.plans.get(&key) {
            return Rc::clone(p);
        }
        let p = Rc::new(self.make_plan(&key));
        self.plans.insert(key, Rc::clone(&p));
        p
    }

    fn instantiable(&self, name: &str) -> Option<&'a Entity> {
        let d = self.d;
        d.entity_by_name(name)
            .filter(|e| !e.is_abstract && !e.referenced_only)
    }

    fn resolve(&self, key: &str, src: Option<EntityId>) -> (How, Option<EntityId>) {
        let t = self.table;
        if let Some(n) = t.entities.get(key) {
            if let Some(e) = self.instantiable(n) {
                let how = if e.name.eq_ignore_ascii_case(key) {
                    How::Same
                } else {
                    How::Renamed
                };
                return (how, Some(e.id));
            }
        }
        // Inlined even when the target still has it (deprecated there).
        if let Some(a) = t.inline.get(key) {
            return (How::Inline(a.clone()), None);
        }
        // Converted even when the target has an entity of that name (whose
        // attributes mean something else there).
        if let Some(what) = t.transforms.get(key) {
            let out = transforms::output(what);
            return (
                How::Transform(what.clone()),
                out.and_then(|o| self.d.entity_by_name(o)).map(|e| e.id),
            );
        }
        if let Some(e) = self.instantiable(key) {
            return (How::Same, Some(e.id));
        }
        if let Some(a) = t.inline.get(key) {
            return (How::Inline(a.clone()), None);
        }
        if t.absorbed.iter().any(|x| x == key) {
            return (How::Absorbed, None);
        }
        let Some(src) = src else {
            return (How::Dropped, None);
        };
        let s = self.s;
        let mut chain = vec![src];
        chain.extend(ancestors(s, src));
        for (k, &a) in chain.iter().enumerate() {
            let an = up(&s.entity(a).name);
            if let Some((_, fb)) = t.fallbacks.iter().find(|(x, _)| *x == an) {
                if let Some(e) = self.instantiable(fb) {
                    return (How::Fallback(s.entity(a).name.clone()), Some(e.id));
                }
            }
            if k == 0 {
                continue;
            }
            let renamed = t.entities.get(&an).cloned().unwrap_or(an);
            if let Some(e) = self.instantiable(&renamed) {
                return (How::Generalized(s.entity(a).name.clone()), Some(e.id));
            }
        }
        (How::Dropped, None)
    }

    /// Whether instances of source entity `e` may be specialized by their
    /// type object.
    fn specializable(&self, e: EntityId) -> bool {
        self.table.specialize.iter().any(|a| below(self.s, e, a))
    }

    /// The objects typed by a type object whose entity, without its `Type`
    /// suffix, is an entity of the target.
    fn typed_objects(&mut self) -> HashMap<u64, EntityId> {
        let mut out = HashMap::new();
        let rels = self
            .src
            .instances_of("IfcRelDefinesByType", true)
            .unwrap_or_default();
        for rel in rels {
            let Ok(Value::Ref(ty)) = self.src.get(rel, "RelatingType") else {
                continue;
            };
            let Some(name) = self.entity_name_of(ty) else {
                continue;
            };
            let name = self.table.entities.get(&name).cloned().unwrap_or(name);
            let Some(base) = name.strip_suffix("TYPE") else {
                continue;
            };
            let Some(e) = self.instantiable(base) else {
                continue;
            };
            if let Ok(Value::List(objects)) = self.src.get(rel, "RelatedObjects") {
                for o in objects {
                    let Value::Ref(o) = o else { continue };
                    let kind = self
                        .entity_name_of(o)
                        .and_then(|n| self.s.entity_by_name(&n).map(|x| x.id));
                    if kind.is_some_and(|k| self.specializable(k)) {
                        out.insert(o, e.id);
                    }
                }
            }
        }
        out
    }

    /// The plan of `#id` of source entity `name`: the one of its entity,
    /// or a more specific one its type object names.
    fn plan_of(&mut self, id: u64, name: &str) -> Rc<Plan> {
        let p = self.plan(name);
        if self.table.specialize.is_empty() {
            return p;
        }
        let (Some(se), Some(te)) = (p.src, p.target) else {
            return p;
        };
        if !matches!(
            p.how,
            How::Same | How::Renamed | How::Generalized(_) | How::Fallback(_)
        ) || !self.specializable(se)
        {
            return p;
        }
        if self.typed.is_none() {
            self.typed = Some(self.typed_objects());
        }
        let Some(&c) = self.typed.as_ref().and_then(|t| t.get(&id)) else {
            return p;
        };
        if c == te || !self.d.is_subtype_of(c, te) {
            return p;
        }
        let key = format!("{}>{}", up(name), up(&self.d.entity(c).name));
        if let Some(q) = self.plans.get(&key) {
            return Rc::clone(q);
        }
        let q = Rc::new(self.make_plan_to(&up(name), Some(c)));
        self.plans.insert(key, Rc::clone(&q));
        q
    }

    fn make_plan(&self, key: &str) -> Plan {
        self.make_plan_to(key, None)
    }

    /// The plan of source entity `key`, to `forced` when given (a
    /// specialization).
    fn make_plan_to(&self, key: &str, forced: Option<EntityId>) -> Plan {
        let s = self.s;
        let d = self.d;
        let t = self.table;
        let src = s.entity_by_name(key).map(|e| e.id);
        let (how, target) = match forced {
            Some(f) => (How::Specialized, Some(f)),
            None => self.resolve(key, src),
        };
        let mut plan = Plan {
            src,
            how,
            target,
            slots: Vec::new(),
            unused: Vec::new(),
            renamed: Vec::new(),
            name_slot: None,
            predefined: None,
            strings: Vec::new(),
            unsets: Vec::new(),
            wraps: Vec::new(),
            backup: Vec::new(),
            relationship: target.is_some_and(|x| {
                d.entity_by_name("IfcRelationship")
                    .is_some_and(|r| d.is_subtype_of(x, r.id))
            }),
        };
        let (Some(target), true) = (
            target,
            !matches!(plan.how, How::Transform(_) | How::Inline(_)),
        ) else {
            return plan;
        };
        let de = d.entity(target);
        let se = src.map(|i| s.entity(i));
        let src_layout = se.map(|e| e.layout.as_slice()).unwrap_or(&[]);
        let mut used = vec![false; src_layout.len()];
        for (i, slot) in de.layout.iter().enumerate() {
            if slot.derived {
                plan.slots.push(From::Star);
                continue;
            }
            let name = up(&slot.name);
            // The source attribute that becomes this one.
            let renamed_from = src.and_then(|sid| {
                t.attributes.iter().find_map(|(e, old, new)| {
                    (*new == name && below(s, sid, e)).then(|| old.clone())
                })
            });
            let wanted = renamed_from.clone().unwrap_or_else(|| name.clone());
            let found = src_layout
                .iter()
                .position(|x| x.name.eq_ignore_ascii_case(&wanted));
            let from = match found {
                Some(j) if !used[j] => {
                    used[j] = true;
                    if renamed_from.is_some() {
                        plan.renamed.push((i, src_layout[j].name.clone()));
                    }
                    if src_layout[j].derived {
                        From::Derived(src_layout[j].name.clone())
                    } else {
                        From::Src(j)
                    }
                }
                _ => {
                    let derived = se.and_then(|_| {
                        let sid = src?;
                        let mut chain = vec![sid];
                        chain.extend(ancestors(s, sid));
                        chain.iter().find_map(|&x| {
                            s.entity(x)
                                .derived
                                .iter()
                                .find(|da| da.name.eq_ignore_ascii_case(&wanted))
                                .map(|da| da.name.clone())
                        })
                    });
                    match derived {
                        Some(n) => From::Derived(n),
                        None => match t
                            .defaults
                            .iter()
                            .find(|(e, a, _)| *a == name && below(d, target, e))
                        {
                            Some((_, _, v)) => From::Default(v.clone()),
                            None => From::Unset,
                        },
                    }
                }
            };
            let from = match from {
                From::Src(j)
                    if t.unsets.iter().any(|(e, a)| {
                        a.eq_ignore_ascii_case(&slot.name) && below(d, target, e)
                    }) =>
                {
                    plan.unsets.push((i, j));
                    From::Unset
                }
                f => f,
            };
            if !slot.optional && matches!(from, From::Src(_) | From::Derived(_)) {
                if let Some((_, _, v)) = t
                    .defaults
                    .iter()
                    .find(|(e, a, _)| *a == name && below(d, target, e))
                {
                    plan.backup.push((i, v.clone()));
                }
            }
            plan.slots.push(from);
            for (e, a, old, new) in &t.strings {
                if *a == name && below(d, target, e) {
                    plan.strings.push((i, old.clone(), new.clone()));
                }
            }
            for (e, a, wrapper, inner) in &t.wraps {
                if *a == name && below(d, target, e) {
                    if let Some(w) = d.entity_by_name(wrapper) {
                        if let Some(k) = w
                            .layout
                            .iter()
                            .position(|x| x.name.eq_ignore_ascii_case(inner))
                        {
                            plan.wraps.push((i, w.id, k));
                        }
                    }
                }
            }
        }
        plan.unused = used
            .iter()
            .enumerate()
            .filter(|(j, u)| !**u && !src_layout[*j].derived)
            .map(|(j, _)| j)
            .collect();
        if matches!(plan.how, How::Generalized(_) | How::Fallback(_)) {
            plan.name_slot = t.name_into.iter().find_map(|(e, a)| {
                if !below(d, target, e) {
                    return None;
                }
                de.layout
                    .iter()
                    .position(|x| x.name.eq_ignore_ascii_case(a))
            });
            plan.predefined = de.layout.iter().position(|x| {
                x.name.eq_ignore_ascii_case("PredefinedType")
                    && matches!(ultimate(d, &x.ty), TypeRef::Defined { id, .. }
                        if matches!(&d.defined_type(*id).underlying,
                            Underlying::Enumeration { all_items, .. }
                                if all_items.iter().any(|i| i.eq_ignore_ascii_case("USERDEFINED"))))
            });
        }
        plan
    }

    /// The target entities instance `#id` becomes (several for a complex
    /// instance), or the name of its entity when it is dropped.
    pub(crate) fn targets_of(&mut self, id: u64) -> Result<Vec<EntityId>, String> {
        let src = self.src;
        if self.orphans.contains(&id) {
            return Err("an instance removed with the product it belonged to".into());
        }
        let Some(pos) = Population::position(src, id) else {
            return Err("a missing instance".into());
        };
        let t = Population::type_index(src, pos);
        if t == DELETED {
            return Err("a deleted instance".into());
        }
        if t == COMPLEX {
            let inst = src
                .decode_at(pos)
                .map_err(|_| "an instance that cannot be decoded".to_string())?;
            let mut out = Vec::new();
            for r in inst.body.records() {
                if let Some(e) = self.plan(&r.name).target {
                    out.push(e);
                }
            }
            return if out.is_empty() {
                Err("a complex instance with no part in the target".into())
            } else {
                Ok(out)
            };
        }
        let name = Population::type_names(src)[t as usize].clone();
        let p = self.plan(&name);
        match p.target {
            Some(e) => Ok(vec![e]),
            None => Err(self
                .s
                .entity_by_name(&name)
                .map_or(name, |e| e.name.clone())),
        }
    }

    /// Whether every entity of the source population is kept with its
    /// name or renamed (so that a reference stays a reference to the same
    /// kind of instance).
    fn references_kept(&mut self, names: &[String]) -> bool {
        names
            .iter()
            .all(|n| n.is_empty() || matches!(self.plan(n).how, How::Same | How::Renamed))
            && self.orphans.is_empty()
    }

    /// Whether the instances of an entity are written unchanged: same
    /// entity, same attributes of the same types, nothing from the table.
    fn identity(&mut self, name: &str) -> Option<Raw> {
        let s = self.s;
        let d = self.d;
        let p = self.plan(name);
        let (Some(se), Some(te), How::Same) = (p.src, p.target, &p.how) else {
            return None;
        };
        if self.specializable(se) || !self.adjusts_of(te).is_empty() {
            return None;
        }
        let (sl, dl) = (&s.entity(se).layout, &d.entity(te).layout);
        if !s.entity(se).name.eq_ignore_ascii_case(&d.entity(te).name)
            || sl.is_empty()
            || sl.len() > dl.len()
            || !p.strings.is_empty()
            || !p.unsets.is_empty()
            || !p.wraps.is_empty()
            || p.name_slot.is_some()
        {
            return None;
        }
        // New attributes at the end: optional ones, written as `$`.
        if !dl[sl.len()..].iter().all(|b| b.optional && !b.derived) {
            return None;
        }
        let kept =
            sl.iter()
                .zip(dl)
                .zip(&p.slots)
                .enumerate()
                .all(|(i, ((a, b), from))| match from {
                    From::Star => a.derived && b.derived,
                    From::Src(j) => {
                        *j == i
                            && !a.derived
                            && (b.optional || !a.optional)
                            && self.keeps(&a.ty, &b.ty, 0)
                    }
                    _ => false,
                });
        let entity = d.entity(te).name.clone();
        let renamed = p
            .renamed
            .iter()
            .map(|(i, old)| (dl[*i].name.clone(), old.clone()))
            .collect();
        let retyped = sl
            .iter()
            .zip(dl)
            .enumerate()
            .filter(|(_, (a, b))| !a.derived && type_changes(s, &a.ty, d, &b.ty))
            .map(|(i, (a, b))| (i, b.name.clone(), label(&a.ty), label(&b.ty)))
            .collect();
        let empties = dl.iter().any(|b| {
            b.optional
                && matches!(ultimate(d, &b.ty), TypeRef::Aggregation(a)
                    if matches!(a.lower, ifcforge_schema::ir::Bound::Fixed(n) if n >= 1))
        });
        let uniques = dl
            .iter()
            .any(|b| matches!(ultimate(d, &b.ty), TypeRef::Aggregation(a) if a.unique));
        kept.then_some(Raw {
            extra: dl.len() - sl.len(),
            entity,
            renamed,
            retyped,
            empties,
            uniques,
        })
    }

    /// Whether every value of `st` (source) is written the same way as a
    /// valid value of `dt` (target): same simple types, enumeration items
    /// that the target has and the table does not map, select leaves that
    /// the target accepts, entities the target type accepts.
    fn keeps(&self, st: &TypeRef, dt: &TypeRef, depth: u32) -> bool {
        let (s, d) = (self.s, self.d);
        if depth > 16 {
            return false;
        }
        let t = self.table;
        match (ultimate(s, st), ultimate(d, dt)) {
            (TypeRef::Aggregation(a), TypeRef::Aggregation(b)) => {
                self.keeps(&a.element, &b.element, depth + 1)
            }
            (TypeRef::Entity { name, .. }, target) => {
                let target = target.clone();
                d.entity_by_name(name)
                    .is_some_and(|e| fits(d, e.id, &target))
            }
            (TypeRef::Defined { id: a, name: x }, TypeRef::Defined { id: b, name: y }) => {
                if !x.eq_ignore_ascii_case(y) || t.types.contains_key(&up(x)) {
                    // A select of the source may still be kept by a
                    // target select with other leaves.
                    return match (
                        &s.defined_type(*a).underlying,
                        &d.defined_type(*b).underlying,
                    ) {
                        (Underlying::Select { leaves, .. }, Underlying::Select { .. }) => {
                            !t.types.contains_key(&up(x)) && self.leaves_kept(leaves, dt, depth)
                        }
                        _ => false,
                    };
                }
                match (
                    &s.defined_type(*a).underlying,
                    &d.defined_type(*b).underlying,
                ) {
                    (
                        Underlying::Enumeration { all_items: p, .. },
                        Underlying::Enumeration { all_items: q, .. },
                    ) => {
                        let ux = up(x);
                        !t.items.keys().any(|(k, _)| *k == ux || k == "*")
                            && p.iter()
                                .all(|u| q.iter().any(|v| u.eq_ignore_ascii_case(v)))
                    }
                    (Underlying::Select { leaves, .. }, Underlying::Select { .. }) => {
                        self.leaves_kept(leaves, dt, depth)
                    }
                    _ => false,
                }
            }
            // A string may not fit a narrower one (IfcLabel became
            // STRING(255) in IFC4): converted one at a time.
            (TypeRef::String { width: a }, TypeRef::String { width: b }) => {
                let w = |x: &Option<ifcforge_schema::ir::Width>| match x {
                    None => i64::MAX,
                    Some(w) => match w.width {
                        ifcforge_schema::ir::Bound::Fixed(k) => k,
                        _ => i64::MAX,
                    },
                };
                w(a) <= w(b)
            }
            (a, b) => {
                !matches!(a, TypeRef::Defined { .. })
                    && !matches!(b, TypeRef::Defined { .. } | TypeRef::Entity { .. })
                    && label(a).eq_ignore_ascii_case(&label(b))
            }
        }
    }

    /// Whether every leaf of a source select is accepted, as written, by
    /// the target type `dt`.
    fn leaves_kept(&self, leaves: &[TypeRef], dt: &TypeRef, depth: u32) -> bool {
        let (s, d) = (self.s, self.d);
        leaves.iter().all(|l| match l {
            TypeRef::Entity { name, .. } => {
                d.entity_by_name(name).is_some_and(|e| fits(d, e.id, dt))
            }
            TypeRef::Defined { name, .. } => {
                !self.table.types.contains_key(&up(name))
                    && d.type_by_name(name).is_some_and(|tt| {
                        select_allows(d, dt, tt.id)
                            && self.keeps(
                                l,
                                &TypeRef::Defined {
                                    id: tt.id,
                                    name: tt.name.clone(),
                                },
                                depth + 1,
                            )
                    })
            }
            _ => false,
        }) && !s.types.is_empty()
    }

    /// The placements and product shapes of the products the target
    /// cannot hold, when nothing else uses them: removed too, since the
    /// target requires each to belong to a product.
    fn find_orphans(&mut self) {
        transforms::find_empty(self);
        let s = self.s;
        let Some(product) = s.entity_by_name("IfcProduct").map(|e| e.id) else {
            return;
        };
        let names: Vec<String> = s
            .entities
            .iter()
            .filter(|e| e.id == product || s.is_subtype_of(e.id, product))
            .map(|e| e.name.clone())
            .collect();
        let mut candidates = Vec::new();
        for n in names {
            if self.plan(&n).target.is_some() {
                continue;
            }
            for id in self.src.instances_of(&n, false).unwrap_or_default() {
                for a in ["ObjectPlacement", "Representation"] {
                    if let Ok(Value::Ref(x)) = self.src.get(id, a) {
                        candidates.push(x);
                    }
                }
            }
        }
        if candidates.is_empty() {
            return;
        }
        let q = self.src.query();
        for x in candidates {
            // Only when the removed product is the one user.
            let users = q.used_in(x, "").map_or(2, |v| v.len());
            if users <= 1 {
                self.orphans.insert(x);
                // The representations of a product shape, which the target
                // requires to belong to one.
                for r in self
                    .src
                    .get(x, "Representations")
                    .map(list_refs)
                    .unwrap_or_default()
                {
                    if q.used_in(r, "").map_or(2, |v| v.len()) <= 1 {
                        self.orphans.insert(r);
                    }
                }
            }
        }
    }

    /// Whether instance `#id` is not written: its entity is dropped, or it
    /// was removed with what it depended on.
    fn removed(&mut self, id: u64) -> bool {
        if self.orphans.contains(&id) {
            return true;
        }
        match self.entity_name_of(id) {
            Some(n) => matches!(self.plan(&n).how, How::Dropped),
            None => false,
        }
    }

    /// Whether `#id` would lose a mandatory value: a reference to a removed
    /// instance or to one the target type refuses, or an aggregate of
    /// references that would all go. Entities with a conversion or a
    /// correction of the table are left to it.
    fn loses_mandatory(&mut self, id: u64) -> bool {
        let Some(name) = self.entity_name_of(id) else {
            return false;
        };
        let p = self.plan(&name);
        let (Some(target), Some(_)) = (p.target, p.src) else {
            return false;
        };
        if !matches!(
            p.how,
            How::Same | How::Renamed | How::Generalized(_) | How::Fallback(_) | How::Specialized
        ) {
            return false;
        }
        let d = self.d;
        let de = d.entity(target);
        // Corrections that may give a mandatory value (the others only
        // change or remove values).
        const FILLING: &[&str] = &[
            "virtual-element",
            "boundaries-2d-composite",
            "true-north-2d",
            "compound-angles",
        ];
        if self
            .adjusts_of(de.id)
            .iter()
            .any(|w| FILLING.contains(&w.as_str()))
        {
            return false;
        }
        let Ok(inst) = self.src.instance(id) else {
            return false;
        };
        let ifcforge_step::InstanceBody::Simple(r) = &inst.body else {
            return false;
        };
        for (i, (slot, from)) in de.layout.iter().zip(&p.slots).enumerate() {
            if slot.optional
                || slot.derived
                || p.backup.iter().any(|(k, _)| *k == i)
                || p.wraps.iter().any(|(k, _, _)| *k == i)
            {
                continue;
            }
            let From::Src(j) = from else { continue };
            match r.params.get(*j) {
                Some(Value::Ref(x)) => {
                    if self.refused(*x, &slot.ty) {
                        return true;
                    }
                }
                Some(Value::List(items)) if !items.is_empty() => {
                    let lower = match ultimate(d, &slot.ty) {
                        TypeRef::Aggregation(a) => match a.lower {
                            ifcforge_schema::ir::Bound::Fixed(n) => n.max(0) as usize,
                            _ => 0,
                        },
                        _ => 0,
                    };
                    let Some(et) = element(d, &slot.ty) else {
                        continue;
                    };
                    if lower == 0 || items.iter().any(|v| !matches!(v, Value::Ref(_))) {
                        continue;
                    }
                    let kept = items
                        .iter()
                        .filter(|v| matches!(v, Value::Ref(x) if !self.refused(*x, et)))
                        .count();
                    if kept < lower {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// Whether a reference to `#x` where the target expects `ty` goes: `#x`
    /// is removed, or becomes nothing `ty` accepts (an inlined or converted
    /// instance is taken as accepted).
    fn refused(&mut self, x: u64, ty: &TypeRef) -> bool {
        if self.removed(x) {
            return true;
        }
        if let Some(n) = self.entity_name_of(x) {
            if !matches!(
                self.plan(&n).how,
                How::Same
                    | How::Renamed
                    | How::Generalized(_)
                    | How::Fallback(_)
                    | How::Specialized
            ) {
                return false;
            }
        }
        let d = self.d;
        match self.targets_of(x) {
            Ok(ts) => !ts.iter().any(|&t| fits(d, t, ty)),
            Err(_) => true,
        }
    }

    /// Instances removed because they depend on removed ones, in turn: a
    /// representation whose items are all dropped, a relationship whose
    /// related object is removed or refused (a void of a furnishing
    /// element in IFC2X), an opening whose only void goes.
    fn find_dependents(&mut self) {
        let src = self.src;
        let names: Vec<String> = Population::type_names(src).to_vec();
        let dropped: Vec<bool> = names
            .iter()
            .map(|n| matches!(self.plan(n).how, How::Dropped))
            .collect();
        // Entities with a mandatory reference that the target may refuse.
        let narrowing: Vec<bool> = names
            .iter()
            .map(|n| {
                let p = self.plan(n);
                let (Some(t), Some(se)) = (p.target, p.src) else {
                    return false;
                };
                let (s, d) = (self.s, self.d);
                let sl = &s.entity(se).layout;
                // A reference (or aggregate of references) whose type is
                // another one in the target.
                let refs = |ir: &SchemaIr, t: &TypeRef| {
                    let t = match ultimate(ir, t) {
                        TypeRef::Aggregation(a) => ultimate(ir, &a.element),
                        t => t,
                    };
                    match t {
                        TypeRef::Entity { .. } => true,
                        TypeRef::Defined { id, .. } => {
                            matches!(ir.defined_type(*id).underlying, Underlying::Select { .. })
                        }
                        _ => false,
                    }
                };
                d.entity(t).layout.iter().zip(&p.slots).any(|(slot, f)| {
                    !slot.optional
                        && !slot.derived
                        && matches!(f, From::Src(j)
                            if refs(d, &slot.ty)
                                && !label(&sl[*j].ty).eq_ignore_ascii_case(&label(&slot.ty)))
                })
            })
            .collect();
        if !dropped.iter().any(|x| *x) && self.orphans.is_empty() && !narrowing.iter().any(|x| *x) {
            return;
        }
        let mut work: Vec<u64> = self.orphans.iter().copied().collect();
        for pos in 0..Population::len(src) {
            let t = Population::type_index(src, pos);
            if t == DELETED || t == COMPLEX {
                continue;
            }
            let id = Population::id(src, pos);
            if dropped[t as usize] {
                work.push(id);
            } else if narrowing[t as usize] && self.loses_mandatory(id) {
                self.orphans.insert(id);
                work.push(id);
            }
        }
        if work.is_empty() {
            return;
        }
        let q = src.query();
        let mut seen = std::collections::HashSet::new();
        while let Some(x) = work.pop() {
            if !seen.insert(x) {
                continue;
            }
            for u in q.used_in(x, "").unwrap_or_default() {
                if !self.removed(u) && self.loses_mandatory(u) {
                    self.orphans.insert(u);
                    work.push(u);
                }
            }
            // What `#x` referenced and needs it (a mandatory inverse).
            let Ok(inst) = src.instance(x) else { continue };
            let ifcforge_step::InstanceBody::Simple(r) = &inst.body else {
                continue;
            };
            let Some(xe) = self.s.entity_by_name(&r.name).map(|e| e.id) else {
                continue;
            };
            let layout = &self.s.entity(xe).layout;
            for (slot, v) in layout.iter().zip(&r.params) {
                let Value::Ref(y) = v else { continue };
                if self.removed(*y) || !self.needs(*y, xe, &slot.name, &q) {
                    continue;
                }
                self.orphans.insert(*y);
                work.push(*y);
            }
        }
    }

    /// Whether `#y` has, in the target, a mandatory inverse attribute
    /// through `attr` of `holder` (an entity of the source) that no other
    /// kept instance satisfies.
    fn needs(&mut self, y: u64, holder: EntityId, attr: &str, q: &crate::model::Query<'_>) -> bool {
        let Some(n) = self.entity_name_of(y) else {
            return false;
        };
        let Some(target) = self.plan(&n).target else {
            return false;
        };
        let (s, d) = (self.s, self.d);
        let holder_name = &s.entity(holder).name;
        let mut chain = vec![target];
        chain.extend(ancestors(d, target));
        let mandatory = chain.iter().any(|&e| {
            d.entity(e).inverse.iter().any(|inv| {
                inv.for_attribute.eq_ignore_ascii_case(attr)
                    && s.entity_by_name(&inv.entity.name)
                        .is_some_and(|ie| ie.id == holder || s.is_subtype_of(holder, ie.id))
                    && match &inv.aggregate {
                        None => true,
                        Some(a) => {
                            matches!(a.lower, ifcforge_schema::ir::Bound::Fixed(k) if k >= 1)
                        }
                    }
            })
        });
        if !mandatory {
            return false;
        }
        let others = q
            .used_in(y, &format!("{holder_name}.{attr}"))
            .unwrap_or_default();
        !others.iter().any(|&o| !self.removed(o))
    }

    fn entity_name_of(&self, id: u64) -> Option<String> {
        let src = self.src;
        let pos = Population::position(src, id)?;
        let t = Population::type_index(src, pos);
        if t == DELETED || t == COMPLEX {
            return None;
        }
        Some(up(&Population::type_names(src)[t as usize]))
    }

    fn first_of(&mut self, entity: &str) -> Option<u64> {
        if let Some(f) = self.firsts.get(entity) {
            return *f;
        }
        let mut f = self
            .src
            .instances_of(entity, true)
            .ok()
            .and_then(|v| v.first().copied());
        if f.is_none() && entity.eq_ignore_ascii_case("IfcOwnerHistory") {
            f = self.owner_history();
        }
        self.firsts.insert(entity.to_string(), f);
        f
    }

    /// A minimal owner history, for schemas where it is mandatory and the
    /// source has none: the application is ifcforge, the person and the
    /// organization are unknown.
    fn owner_history(&mut self) -> Option<u64> {
        let person = self.make(
            "IfcPerson",
            &[("FamilyName", Value::String("unknown".into()))],
        )?;
        let org = self.make(
            "IfcOrganization",
            &[("Name", Value::String("unknown".into()))],
        )?;
        let po = self.make(
            "IfcPersonAndOrganization",
            &[
                ("ThePerson", Value::Ref(person)),
                ("TheOrganization", Value::Ref(org)),
            ],
        )?;
        let dev = self.make(
            "IfcOrganization",
            &[("Name", Value::String("ifcforge".into()))],
        )?;
        let app = self.make(
            "IfcApplication",
            &[
                ("ApplicationDeveloper", Value::Ref(dev)),
                ("Version", Value::String(env!("CARGO_PKG_VERSION").into())),
                ("ApplicationFullName", Value::String("ifcforge".into())),
                ("ApplicationIdentifier", Value::String("ifcforge".into())),
            ],
        )?;
        self.make(
            "IfcOwnerHistory",
            &[
                ("OwningUser", Value::Ref(po)),
                ("OwningApplication", Value::Ref(app)),
                ("ChangeAction", Value::Enumeration("NOCHANGE".into())),
                ("CreationDate", Value::Integer(0)),
            ],
        )
    }

    /// The value of a table default for an attribute of `#id`.
    fn default_value(&mut self, dv: &table::Default, _id: u64) -> Value {
        match dv {
            table::Default::Value(v) => v.clone(),
            table::Default::First(e) => self.first_of(e).map_or(Value::Null, Value::Ref),
        }
    }

    /// A new instance of `entity` made for `#id`: a GlobalId made from the
    /// one of `#id` and `salt` (the same at every run) and the owner
    /// history, when the entity has them, with `values`.
    pub(crate) fn new_instance(
        &mut self,
        entity: &str,
        id: u64,
        salt: u128,
        values: &[(&str, Value)],
    ) -> Option<u64> {
        let e = self.d.entity_by_name(entity)?;
        let has = |n: &str| e.layout.iter().any(|s| s.name.eq_ignore_ascii_case(n));
        let mut all: Vec<(&str, Value)> = Vec::new();
        if has("GlobalId") {
            let seed = match self.src.get(id, "GlobalId") {
                Ok(Value::String(g)) => crate::federate::guid_value(&g),
                _ => id as u128,
            };
            let g = crate::federate::new_guid(seed ^ salt);
            all.push(("GlobalId", Value::String(crate::federate::compress_guid(g))));
        }
        if has("OwnerHistory") {
            if let Some(h) = self.first_of("IFCOWNERHISTORY") {
                all.push(("OwnerHistory", Value::Ref(h)));
            }
        }
        all.extend(values.iter().cloned());
        self.make(entity, &all)
    }

    // -----------------------------------------------------------------------
    // Instances
    // -----------------------------------------------------------------------

    fn instance(&mut self, id: u64, body: &InstanceBody) -> Option<InstanceBody> {
        self.current = id;
        match body {
            InstanceBody::Simple(r) => {
                let p = self.plan_of(id, &r.name);
                let name = self.display(&r.name);
                match &p.how {
                    How::Dropped => {
                        self.dropped += 1;
                        self.note(ChangeKind::EntityDropped, &name, None, None, None);
                        None
                    }
                    How::Inline(a) => {
                        self.dropped += 1;
                        let a = a.clone();
                        self.note(ChangeKind::EntityInlined, &name, Some(&a), None, None);
                        None
                    }
                    How::Absorbed => {
                        self.dropped += 1;
                        self.note(ChangeKind::EntityAbsorbed, &name, None, None, None);
                        None
                    }
                    How::Transform(what) => {
                        let what = what.clone();
                        let rec = transforms::apply(self, id, r, &what);
                        if rec.is_none() {
                            self.dropped += 1;
                        }
                        rec.map(InstanceBody::Simple)
                    }
                    _ => self.record(id, r, &p, &name).map(InstanceBody::Simple),
                }
            }
            InstanceBody::Complex(records) => {
                let mut parts = Vec::new();
                for r in records {
                    let name = self.display(&r.name);
                    let p = self.plan(&r.name);
                    match (p.target, &p.how) {
                        (Some(t), How::Same | How::Renamed) => {
                            parts.push(self.partial(r, p.src, t, &name));
                        }
                        _ => self.note(ChangeKind::ComplexPartDropped, &name, None, None, None),
                    }
                }
                parts.sort_by(|a, b| a.name.cmp(&b.name));
                match parts.len() {
                    0 => {
                        self.dropped += 1;
                        None
                    }
                    1 => parts.pop().map(InstanceBody::Simple),
                    _ => Some(InstanceBody::Complex(parts)),
                }
            }
        }
    }

    /// The spelling of a source entity name in the source schema.
    fn display(&self, name: &str) -> String {
        self.s
            .entity_by_name(name)
            .map_or_else(|| name.to_string(), |e| e.name.clone())
    }

    /// A partial record of a complex instance: the attributes declared by
    /// the entity itself.
    fn partial(
        &mut self,
        r: &Record,
        src: Option<EntityId>,
        target: EntityId,
        name: &str,
    ) -> Record {
        let d = self.d;
        let s = self.s;
        let de = d.entity(target);
        let own = |e: &'a Entity| {
            e.explicit
                .iter()
                .filter(|a| a.redeclares.is_none())
                .collect::<Vec<_>>()
        };
        let dst = own(de);
        let srcs = src.map(|i| own(s.entity(i))).unwrap_or_default();
        let mut params = Vec::with_capacity(dst.len());
        for a in &dst {
            let j = srcs
                .iter()
                .position(|x| x.name.eq_ignore_ascii_case(&a.name));
            let site = Site {
                entity: de.name.clone(),
                attribute: a.name.clone(),
                wrap: None,
            };
            let v = match j {
                Some(j) => {
                    let v = r.params.get(j).cloned().unwrap_or(Value::Null);
                    self.conv(&v, Some(&srcs[j].ty), &a.ty, &site)
                        .unwrap_or(Value::Null)
                }
                None => Value::Null,
            };
            params.push(v);
        }
        if !de.name.eq_ignore_ascii_case(name) {
            self.note(
                ChangeKind::EntityRenamed,
                name,
                None,
                Some(name),
                Some(&de.name),
            );
        }
        Record {
            name: up(&de.name),
            params,
        }
    }

    fn record(&mut self, id: u64, r: &Record, p: &Plan, name: &str) -> Option<Record> {
        let d = self.d;
        let s = self.s;
        let target = p.target.expect("a planned target");
        let de = d.entity(target);
        match &p.how {
            How::Renamed => self.note(
                ChangeKind::EntityRenamed,
                name,
                None,
                Some(name),
                Some(&de.name),
            ),
            How::Specialized => self.note(
                ChangeKind::EntitySpecialized,
                name,
                None,
                Some(name),
                Some(&de.name),
            ),
            How::Generalized(_) => self.note(
                ChangeKind::EntityGeneralized,
                name,
                None,
                Some(name),
                Some(&de.name),
            ),
            How::Fallback(a) => {
                let a = a.clone();
                self.note(
                    ChangeKind::EntityFallback,
                    name,
                    Some(&a),
                    Some(name),
                    Some(&de.name),
                )
            }
            _ => {}
        }
        for (i, old) in &p.renamed {
            self.note(
                ChangeKind::AttributeRenamed,
                &de.name,
                Some(&de.layout[*i].name),
                Some(old),
                Some(&de.layout[*i].name),
            );
        }
        let src_layout = p.src.map(|e| s.entity(e).layout.as_slice()).unwrap_or(&[]);
        let mut params = Vec::with_capacity(de.layout.len());
        for (i, (slot, from)) in de.layout.iter().zip(&p.slots).enumerate() {
            let site = Site {
                entity: de.name.clone(),
                attribute: slot.name.clone(),
                wrap: p
                    .wraps
                    .iter()
                    .find(|(k, _, _)| *k == i)
                    .map(|(_, w, k)| (*w, *k)),
            };
            let v = match from {
                From::Star => Value::Derived,
                From::Unset => Value::Null,
                From::Default(dv) => {
                    let v = self.default_value(dv, id);
                    if !matches!(v, Value::Null) {
                        self.note(
                            ChangeKind::DefaultApplied,
                            &de.name,
                            Some(&slot.name),
                            None,
                            None,
                        );
                    }
                    v
                }
                From::Derived(n) => {
                    let v = self.src.get(id, n).unwrap_or(Value::Null);
                    let v = match v {
                        Value::Null | Value::Derived => Value::Null,
                        v => {
                            self.note(
                                ChangeKind::DerivedEvaluated,
                                &de.name,
                                Some(&slot.name),
                                None,
                                None,
                            );
                            v
                        }
                    };
                    // The type of the derived attribute in the source.
                    let st = p.src.and_then(|e| {
                        let mut chain = vec![e];
                        chain.extend(ancestors(s, e));
                        chain.iter().find_map(|&x| {
                            s.entity(x)
                                .derived
                                .iter()
                                .find(|a| a.name.eq_ignore_ascii_case(n))
                                .map(|a| &a.ty)
                        })
                    });
                    self.conv(&v, st, &slot.ty, &site).unwrap_or(Value::Null)
                }
                From::Src(j) => {
                    let v = r.params.get(*j).cloned().unwrap_or(Value::Null);
                    let st = &src_layout[*j].ty;
                    let v = if matches!(v, Value::Derived) {
                        self.src
                            .get(id, &src_layout[*j].name)
                            .unwrap_or(Value::Null)
                    } else {
                        v
                    };
                    if !matches!(v, Value::Null) && type_changes(s, st, d, &slot.ty) {
                        self.note(
                            ChangeKind::TypeChanged,
                            &de.name,
                            Some(&slot.name),
                            Some(&label(st)),
                            Some(&label(&slot.ty)),
                        );
                    }
                    self.conv(&v, Some(st), &slot.ty, &site)
                        .unwrap_or(Value::Null)
                }
            };
            params.push(v);
        }
        // String replacements.
        for (i, old, new) in &p.strings {
            if let Some(Value::String(v)) = params.get(*i) {
                if v == old {
                    // Tessellated bodies become faceted breps when closed,
                    // surface models otherwise.
                    let new = if de.name.eq_ignore_ascii_case("IfcShapeRepresentation")
                        && new == "Brep"
                    {
                        transforms::tessellation_type(self, id).to_string()
                    } else {
                        new.clone()
                    };
                    let new = &new;
                    params[*i] = Value::String(new.clone());
                    self.note(
                        ChangeKind::ValueMapped,
                        &de.name,
                        Some(&de.layout[*i].name),
                        Some(old),
                        Some(new),
                    );
                }
            }
        }
        // The source attributes with no place.
        for &j in &p.unused {
            if !matches!(
                r.params.get(j),
                None | Some(Value::Null) | Some(Value::Derived)
            ) {
                self.note(
                    ChangeKind::AttributeDropped,
                    name,
                    Some(&src_layout[j].name),
                    None,
                    None,
                );
            }
        }
        // The original name of a generalized entity.
        if let Some(k) = p.name_slot {
            if matches!(params[k], Value::Null) {
                params[k] = Value::String(name.to_string());
                self.note(
                    ChangeKind::NameRecorded,
                    &de.name,
                    Some(&de.layout[k].name),
                    Some(name),
                    None,
                );
                if let Some(pd) = p.predefined {
                    params[pd] = Value::Enumeration("USERDEFINED".into());
                }
            }
        }
        // A predefined type the target does not have became USERDEFINED,
        // which needs ObjectType (or ElementType): the original item goes
        // there when it is unset.
        if let Some(k) = de
            .layout
            .iter()
            .position(|x| x.name.eq_ignore_ascii_case("PredefinedType"))
        {
            let replaced = match (&params[k], p.slots.get(k)) {
                (Value::Enumeration(now), Some(From::Src(j)))
                    if now.eq_ignore_ascii_case("USERDEFINED") =>
                {
                    match r.params.get(*j) {
                        Some(Value::Enumeration(old))
                            if !old.eq_ignore_ascii_case("USERDEFINED") =>
                        {
                            Some(old.clone())
                        }
                        _ => None,
                    }
                }
                _ => None,
            };
            let slot = de.layout.iter().position(|x| {
                x.name.eq_ignore_ascii_case("ObjectType")
                    || x.name.eq_ignore_ascii_case("ElementType")
            });
            if let (Some(old), Some(o)) = (replaced, slot) {
                if matches!(params[o], Value::Null) {
                    params[o] = Value::String(old.clone());
                    self.note(
                        ChangeKind::NameRecorded,
                        &de.name,
                        Some(&de.layout[o].name),
                        Some(&old),
                        None,
                    );
                }
            }
        }
        for &(i, j) in &p.unsets {
            if !matches!(r.params.get(j), None | Some(Value::Null)) {
                self.note(
                    ChangeKind::ValueDropped,
                    &de.name,
                    Some(&de.layout[i].name),
                    Some("a deprecated attribute"),
                    None,
                );
            }
        }
        for what in self.adjusts_of(target).iter() {
            transforms::adjust(self, id, what, &de.name, &de.layout, &mut params);
        }
        // Mandatory attributes whose value converted to nothing: the
        // table default.
        for (i, dv) in &p.backup {
            if matches!(params[*i], Value::Null) {
                let v = self.default_value(dv, id);
                if !matches!(v, Value::Null) {
                    self.note(
                        ChangeKind::DefaultApplied,
                        &de.name,
                        Some(&de.layout[*i].name),
                        None,
                        None,
                    );
                    params[*i] = v;
                }
            }
        }
        // Mandatory enumerations left without a value: NOTDEFINED when the
        // enumeration has it.
        for (slot, v) in de.layout.iter().zip(params.iter_mut()) {
            if slot.optional || slot.derived || !matches!(v, Value::Null) {
                continue;
            }
            if has_notdefined(d, &slot.ty) {
                *v = Value::Enumeration("NOTDEFINED".into());
                self.note(
                    ChangeKind::DefaultApplied,
                    &de.name,
                    Some(&slot.name),
                    None,
                    Some(".NOTDEFINED."),
                );
            }
        }
        // A LIST OF UNIQUE references that repeats one (a polyloop through
        // the same point twice): the repetitions go, when enough remain.
        for (slot, v) in de.layout.iter().zip(params.iter_mut()) {
            let (Value::List(items), TypeRef::Aggregation(a)) = (&*v, ultimate(d, &slot.ty)) else {
                continue;
            };
            if !a.unique || !items.iter().all(|x| matches!(x, Value::Ref(_))) {
                continue;
            }
            let mut seen = std::collections::HashSet::new();
            let kept: Vec<Value> = items
                .iter()
                .filter(|x| matches!(x, Value::Ref(r) if seen.insert(*r)))
                .cloned()
                .collect();
            let lower = match a.lower {
                ifcforge_schema::ir::Bound::Fixed(n) => n.max(0) as usize,
                _ => 0,
            };
            if kept.len() < items.len() && kept.len() >= lower {
                let n = items.len() - kept.len();
                *v = Value::List(kept);
                self.note(
                    ChangeKind::ValueConverted,
                    &de.name,
                    Some(&slot.name),
                    Some(&format!("{n} repeated element(s)")),
                    Some("removed (the list is UNIQUE)"),
                );
            }
        }
        // An optional aggregate left with fewer elements than it may hold
        // (or empty in the source): unset.
        for (slot, v) in de.layout.iter().zip(params.iter_mut()) {
            if !slot.optional {
                continue;
            }
            if let (Value::List(items), TypeRef::Aggregation(a)) = (&*v, ultimate(d, &slot.ty)) {
                if items.is_empty()
                    && matches!(a.lower, ifcforge_schema::ir::Bound::Fixed(n) if n >= 1)
                {
                    *v = Value::Null;
                    self.note(
                        ChangeKind::ValueConverted,
                        &de.name,
                        Some(&slot.name),
                        Some("an empty list"),
                        Some("unset"),
                    );
                }
            }
        }
        // Mandatory attributes left without a value, and relationships
        // left without the elements they relate.
        for (slot, v) in de.layout.iter().zip(&params) {
            if slot.optional || slot.derived {
                continue;
            }
            if matches!(v, Value::Null) {
                self.note(
                    ChangeKind::MandatoryUnset,
                    &de.name,
                    Some(&slot.name),
                    None,
                    None,
                );
            }
            if let (Value::List(items), TypeRef::Aggregation(a)) = (v, ultimate(d, &slot.ty)) {
                let lower = match a.lower {
                    ifcforge_schema::ir::Bound::Fixed(n) => n.max(0) as usize,
                    _ => 0,
                };
                if items.len() < lower && p.relationship {
                    self.dropped += 1;
                    self.note(
                        ChangeKind::RelationshipEmptied,
                        &de.name,
                        Some(&slot.name),
                        None,
                        None,
                    );
                    return None;
                }
            }
        }
        Some(Record {
            name: up(&de.name),
            params,
        })
    }

    // -----------------------------------------------------------------------
    // Values
    // -----------------------------------------------------------------------

    fn lost(&mut self, kind: ChangeKind, site: &Site, from: &str, to: &str) -> Option<Value> {
        self.note(
            kind,
            &site.entity,
            Some(&site.attribute),
            Some(from),
            Some(to),
        );
        None
    }

    /// `v` (of source type `st`) as a value of target type `dt`; `None`
    /// when it cannot be kept (recorded).
    fn conv(
        &mut self,
        v: &Value,
        st: Option<&TypeRef>,
        dt: &TypeRef,
        site: &Site,
    ) -> Option<Value> {
        let d = self.d;
        let du = ultimate(d, dt);
        match v {
            Value::Null | Value::Derived => Some(Value::Null),
            Value::Ref(id) => {
                let mut many = self.conv_ref(*id, dt, site);
                match many.len() {
                    0 => None,
                    1 => many.pop(),
                    n => {
                        self.lost(
                            ChangeKind::ValueDropped,
                            site,
                            &format!("{n} values"),
                            "one value",
                        );
                        many.into_iter().next()
                    }
                }
            }
            Value::Typed(name, inner) => self.conv_typed(name, inner, dt, site),
            Value::Enumeration(item) => self.conv_enum(item, st, dt, site),
            Value::List(items) => match du {
                TypeRef::Aggregation(a) => {
                    let se = st.and_then(|t| element(self.s, t));
                    let mut out = Vec::with_capacity(items.len());
                    // The elements a wrapper takes go into one wrapper (one
                    // style assignment for the styles of an item).
                    let outer = self.wrapped.replace(Vec::new());
                    for it in items {
                        out.extend(self.conv_many(it, se, &a.element, site));
                    }
                    let wrapped = std::mem::replace(&mut self.wrapped, outer).unwrap_or_default();
                    if let (Some((w, k)), false) = (site.wrap, wrapped.is_empty()) {
                        let we = self.d.entity(w);
                        let (name, inner) = (we.name.clone(), we.layout[k].name.clone());
                        if let Some(new) = self.make(&name, &[(&inner, Value::List(wrapped))]) {
                            self.note(
                                ChangeKind::Wrapped,
                                &site.entity,
                                Some(&site.attribute),
                                None,
                                Some(&name),
                            );
                            out.push(Value::Ref(new));
                        }
                    }
                    Some(Value::List(out))
                }
                _ => self.lost(ChangeKind::ValueDropped, site, "a list", &label(dt)),
            },
            Value::Integer(i) => match du {
                TypeRef::Integer | TypeRef::Number => Some(v.clone()),
                TypeRef::Real { .. } => Some(Value::Real(*i as f64)),
                _ => self.lost(ChangeKind::ValueDropped, site, "an integer", &label(dt)),
            },
            Value::Real(x) => match du {
                TypeRef::Real { .. } | TypeRef::Number => Some(v.clone()),
                TypeRef::Integer if x.fract() == 0.0 && x.abs() < 9.0e15 => {
                    Some(Value::Integer(*x as i64))
                }
                TypeRef::Integer => {
                    self.note(
                        ChangeKind::ValueRounded,
                        &site.entity,
                        Some(&site.attribute),
                        Some(&x.to_string()),
                        Some(&x.round().to_string()),
                    );
                    Some(Value::Integer(x.round() as i64))
                }
                _ => self.lost(ChangeKind::ValueDropped, site, "a real", &label(dt)),
            },
            Value::String(text) => match du {
                TypeRef::String { .. } => Some(v.clone()),
                // A label that was an enumeration (the currency of a
                // monetary unit, IFC2x3 `.EUR.`, IFC4 'EUR') becomes the
                // item it names.
                TypeRef::Defined { id, .. }
                    if matches!(
                        &self.d.defined_type(*id).underlying,
                        Underlying::Enumeration { all_items, .. }
                            if all_items.iter().any(|i| i.eq_ignore_ascii_case(text.trim()))
                    ) =>
                {
                    self.note(
                        ChangeKind::ValueConverted,
                        &site.entity,
                        Some(&site.attribute),
                        Some(&st.map_or("STRING".into(), label)),
                        Some(&label(dt)),
                    );
                    Some(Value::Enumeration(text.trim().to_ascii_uppercase()))
                }
                _ => match transforms::date_entity(self, text, st, dt) {
                    Some(id) => {
                        self.note(
                            ChangeKind::ValueConverted,
                            &site.entity,
                            Some(&site.attribute),
                            Some(&st.map_or("STRING".into(), label)),
                            Some(&label(dt)),
                        );
                        Some(Value::Ref(id))
                    }
                    None => self.lost(ChangeKind::ValueDropped, site, "a string", &label(dt)),
                },
            },
            Value::Binary(_) => match du {
                TypeRef::Binary { .. } => Some(v.clone()),
                _ => self.lost(ChangeKind::ValueDropped, site, "a binary", &label(dt)),
            },
            _ => Some(v.clone()),
        }
    }

    /// An aggregate element: a reference to an inlined entity becomes the
    /// elements of its attribute.
    fn conv_many(
        &mut self,
        v: &Value,
        st: Option<&TypeRef>,
        dt: &TypeRef,
        site: &Site,
    ) -> Vec<Value> {
        match v {
            Value::Ref(id) => self.conv_ref(*id, dt, site),
            _ => self.conv(v, st, dt, site).into_iter().collect(),
        }
    }

    fn conv_ref(&mut self, id: u64, dt: &TypeRef, site: &Site) -> Vec<Value> {
        let d = self.d;
        // A date of IFC2x3 where a string is expected.
        if let Some(name) = self.entity_name_of(id) {
            if matches!(ultimate(d, dt), TypeRef::String { .. }) {
                if let Some(text) = transforms::date_string(self, id, &name, dt) {
                    self.note(
                        ChangeKind::ValueConverted,
                        &site.entity,
                        Some(&site.attribute),
                        Some(&self.display(&name)),
                        Some(&label(dt)),
                    );
                    return vec![Value::String(text)];
                }
            }
            let p = self.plan(&name);
            if let How::Inline(attr) = &p.how {
                let attr = attr.clone();
                let inner = self.src.get(id, &attr).unwrap_or(Value::Null);
                let items = match inner {
                    Value::List(items) => items,
                    Value::Null => Vec::new(),
                    other => vec![other],
                };
                let mut out = Vec::new();
                for it in items {
                    if let Value::Ref(r) = it {
                        out.extend(self.conv_ref(r, dt, site));
                    }
                }
                return out;
            }
        }
        match self.targets_of(id) {
            Err(what) => {
                self.lost(ChangeKind::ReferenceRemoved, site, &what, &label(dt));
                Vec::new()
            }
            Ok(targets) => {
                if targets.iter().any(|&t| fits(d, t, dt)) {
                    return vec![Value::Ref(id)];
                }
                if let Some((w, k)) = site.wrap {
                    let we = d.entity(w);
                    if fits(d, w, dt)
                        && element(d, &we.layout[k].ty)
                            .is_some_and(|et| targets.iter().any(|&t| fits(d, t, et)))
                    {
                        // Within an aggregate: wrapped with the others.
                        if let Some(w) = self.wrapped.as_mut() {
                            w.push(Value::Ref(id));
                            return Vec::new();
                        }
                        let name = we.name.clone();
                        let inner = we.layout[k].name.clone();
                        if let Some(new) =
                            self.make(&name, &[(&inner, Value::List(vec![Value::Ref(id)]))])
                        {
                            self.note(
                                ChangeKind::Wrapped,
                                &site.entity,
                                Some(&site.attribute),
                                None,
                                Some(&name),
                            );
                            return vec![Value::Ref(new)];
                        }
                    }
                }
                let what = d.entity(targets[0]).name.clone();
                self.lost(ChangeKind::ReferenceNotAllowed, site, &what, &label(dt));
                Vec::new()
            }
        }
    }

    fn conv_typed(
        &mut self,
        name: &str,
        inner: &Value,
        dt: &TypeRef,
        site: &Site,
    ) -> Option<Value> {
        let s = self.s;
        let d = self.d;
        let key = up(name);
        let renamed = self.table.types.get(&key).cloned().unwrap_or(key.clone());
        let st = s.type_by_name(name).map(|t| TypeRef::Defined {
            id: t.id,
            name: t.name.clone(),
        });
        let src_name = st.as_ref().map_or(name.to_string(), label);
        // A string longer than the width of its type in the target (an
        // IfcLabel of IFC2x3 over 255 characters) takes the wider type of
        // the table (IfcText) when the SELECT allows it.
        let renamed = match (inner, d.type_by_name(&renamed)) {
            (Value::String(text), Some(t)) if select_allows(d, dt, t.id) => {
                let n = text.chars().count() as i64;
                let fits = |tid: u32| match ultimate(
                    d,
                    &TypeRef::Defined {
                        id: tid,
                        name: String::new(),
                    },
                ) {
                    TypeRef::String { width: None } => Some(i64::MAX),
                    TypeRef::String { width: Some(w) } => match w.width {
                        ifcforge_schema::ir::Bound::Fixed(k) => Some(k),
                        _ => Some(i64::MAX),
                    },
                    _ => None,
                };
                if fits(t.id).is_some_and(|w| w < n) {
                    let wider = self.table.wider.get(&up(&t.name)).and_then(|w| {
                        let wt = d.type_by_name(w)?;
                        (select_allows(d, dt, wt.id) && fits(wt.id).is_some_and(|x| x >= n))
                            .then(|| up(&wt.name))
                    });
                    wider.unwrap_or(renamed)
                } else {
                    renamed
                }
            }
            _ => renamed,
        };
        match d.type_by_name(&renamed) {
            Some(t) if select_allows(d, dt, t.id) => {
                let target = TypeRef::Defined {
                    id: t.id,
                    name: t.name.clone(),
                };
                let v = self.conv(inner, st.as_ref(), &target, site)?;
                if renamed != key {
                    self.note(
                        ChangeKind::TypeRenamed,
                        &site.entity,
                        Some(&site.attribute),
                        Some(&src_name),
                        Some(&t.name),
                    );
                }
                Some(Value::Typed(up(&t.name), Box::new(v)))
            }
            _ if !is_select(d, dt) => {
                // The attribute is no longer a SELECT: the plain value.
                let v = self.conv(inner, st.as_ref(), dt, site)?;
                self.note(
                    ChangeKind::TypeChanged,
                    &site.entity,
                    Some(&site.attribute),
                    Some(&src_name),
                    Some(&label(dt)),
                );
                Some(v)
            }
            _ => self.lost(ChangeKind::ValueDropped, site, &src_name, &label(dt)),
        }
    }

    fn conv_enum(
        &mut self,
        item: &str,
        st: Option<&TypeRef>,
        dt: &TypeRef,
        site: &Site,
    ) -> Option<Value> {
        let d = self.d;
        let s = self.s;
        let du = ultimate(d, dt);
        let item = up(item);
        match du {
            TypeRef::Boolean if item == "T" || item == "F" => Some(Value::Enumeration(item)),
            TypeRef::Logical if item == "T" || item == "F" || item == "U" => {
                Some(Value::Enumeration(item))
            }
            // An enumeration became a string (IfcCurrencyEnum → IfcLabel):
            // the item as text.
            TypeRef::String { .. } => {
                self.note(
                    ChangeKind::ValueConverted,
                    &site.entity,
                    Some(&site.attribute),
                    Some(&st.map_or("an enumeration".into(), label)),
                    Some(&label(dt)),
                );
                Some(Value::String(item))
            }
            TypeRef::Defined { id, name } => {
                let Underlying::Enumeration { all_items, .. } = &d.defined_type(*id).underlying
                else {
                    return self.lost(ChangeKind::ValueDropped, site, &format!(".{item}."), name);
                };
                let src_type = st
                    .map(|t| ultimate(s, t))
                    .and_then(|t| match t {
                        TypeRef::Defined { name, .. } => Some(up(name)),
                        _ => None,
                    })
                    .unwrap_or_default();
                let mapped = self
                    .table
                    .items
                    .get(&(src_type.clone(), item.clone()))
                    .or_else(|| self.table.items.get(&("*".to_string(), item.clone())))
                    .cloned()
                    .unwrap_or_else(|| item.clone());
                let has = |x: &str| all_items.iter().any(|i| i.eq_ignore_ascii_case(x));
                if has(&mapped) {
                    if mapped != item {
                        self.note(
                            ChangeKind::EnumMapped,
                            &site.entity,
                            Some(&site.attribute),
                            Some(&item),
                            Some(&mapped),
                        );
                    }
                    return Some(Value::Enumeration(mapped));
                }
                for repl in ["USERDEFINED", "NOTDEFINED"] {
                    if has(repl) {
                        self.note(
                            ChangeKind::EnumReplaced,
                            &site.entity,
                            Some(&site.attribute),
                            Some(&item),
                            Some(repl),
                        );
                        return Some(Value::Enumeration(repl.into()));
                    }
                }
                self.lost(ChangeKind::ValueDropped, site, &format!(".{item}."), name)
            }
            _ => self.lost(
                ChangeKind::ValueDropped,
                site,
                &format!(".{item}."),
                &label(dt),
            ),
        }
    }
}

/// The changes a migration from `source` to `target` makes to the
/// schema, without a model: for each entity of the source, what it
/// becomes and which attributes are renamed, dropped or added.
pub fn compare(source: &SchemaIr, target: &SchemaIr, table: &Table) -> Vec<Change> {
    let model = Model::new(Rc::new(source.clone()));
    let options = MigrateOptions::new();
    let mut m = Migrator::new(&model, target, table, &options, 0);
    for e in &source.entities {
        if e.is_abstract || e.referenced_only {
            continue;
        }
        let p = m.plan(&e.name);
        let name = e.name.clone();
        match (&p.how, p.target) {
            (How::Dropped, _) => m.note(ChangeKind::EntityDropped, &name, None, None, None),
            (How::Inline(a), _) => {
                let a = a.clone();
                m.note(ChangeKind::EntityInlined, &name, Some(&a), None, None)
            }
            (How::Absorbed, _) => m.note(ChangeKind::EntityAbsorbed, &name, None, None, None),
            (How::Transform(t), _) => {
                let t = t.clone();
                m.note(ChangeKind::Transformed, &name, None, None, Some(&t))
            }
            (how, Some(t)) => {
                let de = target.entity(t);
                let tn = de.name.clone();
                match how {
                    How::Renamed => m.note(
                        ChangeKind::EntityRenamed,
                        &name,
                        None,
                        Some(&name),
                        Some(&tn),
                    ),
                    How::Generalized(_) => m.note(
                        ChangeKind::EntityGeneralized,
                        &name,
                        None,
                        Some(&name),
                        Some(&tn),
                    ),
                    How::Fallback(a) => {
                        let a = a.clone();
                        m.note(
                            ChangeKind::EntityFallback,
                            &name,
                            Some(&a),
                            Some(&name),
                            Some(&tn),
                        )
                    }
                    _ => {}
                }
                for &j in &p.unused {
                    let a = e.layout[j].name.clone();
                    m.note(ChangeKind::AttributeDropped, &name, Some(&a), None, None);
                }
                for (i, old) in &p.renamed {
                    let a = de.layout[*i].name.clone();
                    m.note(
                        ChangeKind::AttributeRenamed,
                        &tn,
                        Some(&a),
                        Some(old),
                        Some(&a),
                    );
                }
                for (slot, from) in de.layout.iter().zip(&p.slots) {
                    match from {
                        From::Unset if !slot.optional => {
                            if has_notdefined(target, &slot.ty) {
                                m.note(
                                    ChangeKind::DefaultApplied,
                                    &tn,
                                    Some(&slot.name),
                                    None,
                                    Some(".NOTDEFINED."),
                                )
                            } else {
                                m.note(
                                    ChangeKind::MandatoryUnset,
                                    &tn,
                                    Some(&slot.name),
                                    None,
                                    None,
                                )
                            }
                        }
                        From::Default(_) => m.note(
                            ChangeKind::DefaultApplied,
                            &tn,
                            Some(&slot.name),
                            None,
                            None,
                        ),
                        From::Src(j) => {
                            let (a, b) = (label(&e.layout[*j].ty), label(&slot.ty));
                            if type_changes(source, &e.layout[*j].ty, target, &slot.ty) {
                                m.note(
                                    ChangeKind::TypeChanged,
                                    &tn,
                                    Some(&slot.name),
                                    Some(&a),
                                    Some(&b),
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    let mut changes = m.changes.into_changes();
    for c in &mut changes {
        c.count = 0;
        c.examples.clear();
    }
    changes
}
