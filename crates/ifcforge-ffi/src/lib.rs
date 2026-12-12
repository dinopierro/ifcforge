// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The C API of ifcforge (`include/ifcforge.h`), also built for
//! WebAssembly as the module of the JavaScript binding.
//!
//! This file holds the operations, in safe Rust; `ffi.rs` is the boundary:
//! the exported functions, the checks of every pointer they receive, and
//! the conversion of panics and errors into return codes. Values travel as
//! JSON ([`json`]); lists of ids travel in caller buffers.

pub mod json;

mod extra;
mod ffi;

pub use extra::{author_json, crs_json, mesh_boolean_json, product_mesh_json};

use std::fmt::Write as _;
use std::rc::Rc;

use ifcforge_check::{ProgressFn, Stage};
use ifcforge_model::xml::write_ifcxml;
use ifcforge_model::zipped::{Inner, write_ifczip};
use ifcforge_model::{AttributeKind, InstanceBody, Model, ModelError, OpenOptions, SchemaLibrary};
use serde_json::Value as Json;

use crate::json::{from_json, quote, to_json};

/// An error of the API: a code (`IFC_ERR_*` in the header) and a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: i32,
    pub message: String,
}

/// Codes beyond those of [`ModelError::code`].
pub const ERR_ARGUMENT: i32 = 8;
pub const ERR_PANIC: i32 = 9;

impl From<ModelError> for Error {
    fn from(e: ModelError) -> Self {
        Error {
            code: e.code(),
            message: e.to_string(),
        }
    }
}

pub(crate) fn argument(m: impl Into<String>) -> Error {
    Error {
        code: ERR_ARGUMENT,
        message: format!("argument: {}", m.into()),
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Schemas available to the models (`IfcSchemas`), and where the models
/// opened with them spill beyond their memory budget.
#[derive(Debug)]
pub struct Schemas {
    pub lib: SchemaLibrary,
    /// `None`: temporary files where there is a file system.
    pub spill: Option<ifcforge_step::spill::SpillFactory>,
}

/// A model (`IfcModel`).
#[derive(Debug)]
pub struct Handle {
    pub model: Model,
    /// What authoring keeps between calls (`GlobalId`s, relations).
    pub author: ifcforge_author::Author,
}

impl Handle {
    pub fn new(model: Model) -> Self {
        Handle {
            model,
            author: ifcforge_author::Author::default(),
        }
    }
}

/// Receives the stage name, work done, total (0 when unknown) and detail.
pub type Progress = Rc<dyn Fn(&str, u64, u64, &str)>;

fn progress_fn(p: Option<Progress>) -> Option<ProgressFn> {
    p.map(|p| -> ProgressFn {
        Rc::new(move |s: Stage, done, total, detail: &str| p(s.name(), done, total, detail))
    })
}

/// Output formats of [`write`].
pub const FORMAT_STEP: i32 = 0;
pub const FORMAT_IFCXML: i32 = 1;
pub const FORMAT_IFCZIP: i32 = 2;
pub const FORMAT_IFCZIP_XML: i32 = 3;
/// IFC5 (IFCX): the classes follow IFC4.3, so models of earlier versions
/// are best migrated to IFC4.3 first.
pub const FORMAT_IFCX: i32 = 4;

/// The registered schemas as JSON.
pub fn registry_json() -> String {
    let list: Vec<Json> = ifcforge_schema::registry::registry()
        .iter()
        .map(|e| {
            use ifcforge_model::migrate::Generation;
            // The generation, for the migration route: a migration goes
            // through the canonical schema of every generation in between.
            let g = Generation::of(e.id);
            serde_json::json!({
                "id": e.id,
                "file_schema": e.identifiers,
                "release": e.release,
                "status": e.status.as_str(),
                "file": e.file_name(),
                "url": e.url,
                "sha256": e.sha256,
                "generation": g.map(|g| g.label()),
                "generation_index": g.and_then(|g| Generation::ALL.iter().position(|x| *x == g)),
                "canonical": g.is_some_and(|g| g.canonical() == e.id),
            })
        })
        .collect();
    Json::Array(list).to_string()
}

/// The registry id of the schema a file declares (`IFC4_ADD2_TC1`...),
/// looking inside ifcZIP archives; for hosts that load schema texts
/// themselves.
pub fn detect_schema(source: &dyn ifcforge_step::ByteSource) -> Result<String> {
    if ifcx_source(source) {
        return Ok(ifcforge_ifcx::SCHEMA.to_string());
    }
    let id = ifcforge_check::identify(source)
        .map_err(|e| Error::from(ModelError::Read(format!("cannot read the file: {e}"))))?;
    let declared = id
        .schema
        .ok_or_else(|| Error::from(ModelError::Schema("the file declares no schema".into())))?;
    Ok(SchemaLibrary::entry_for(&declared)?.id.to_string())
}

pub fn open(
    schemas: &mut Schemas,
    source: ifcforge_model::Source,
    strict: bool,
    budget: u64,
    progress: Option<Progress>,
) -> Result<Handle> {
    let mut options = OpenOptions {
        strict,
        memory_budget: (budget > 0).then_some(budget as usize),
        progress: progress_fn(progress),
        ..OpenOptions::default()
    };
    if let Some(spill) = &schemas.spill {
        options.spill = Some(spill.clone());
    }
    if ifcx_source(source.as_ref()) {
        // IFC5 (IFCX): read into an IFC4.3 model.
        let ir = schemas.lib.by_id(ifcforge_ifcx::SCHEMA)?;
        let (model, _) = ifcforge_ifcx::read_ifcx(&[source.as_ref()], ir, options)
            .map_err(|e| Error::from(ModelError::Read(format!("IFCX: {e}"))))?;
        return Ok(Handle::new(model));
    }
    Ok(Handle::new(Model::open_source(
        source,
        &mut schemas.lib,
        options,
    )?))
}

/// IFC5 (IFCX) layers composed into one IFC4.3 model: the first the
/// weakest, a later one adding to and overriding the earlier ones.
pub fn open_layers(
    schemas: &mut Schemas,
    sources: Vec<ifcforge_model::Source>,
    strict: bool,
    budget: u64,
    progress: Option<Progress>,
) -> Result<Handle> {
    if sources.is_empty() {
        return Err(Error::from(ModelError::Value("no layer to open".into())));
    }
    for (k, s) in sources.iter().enumerate() {
        if !ifcx_source(s.as_ref()) {
            return Err(Error::from(ModelError::Read(format!(
                "layer {} is not IFCX: only IFC5 (IFCX) files are layers",
                k + 1
            ))));
        }
    }
    let mut options = OpenOptions {
        strict,
        memory_budget: (budget > 0).then_some(budget as usize),
        progress: progress_fn(progress),
        ..OpenOptions::default()
    };
    if let Some(spill) = &schemas.spill {
        options.spill = Some(spill.clone());
    }
    let ir = schemas.lib.by_id(ifcforge_ifcx::SCHEMA)?;
    let refs: Vec<&dyn ifcforge_step::ByteSource> = sources.iter().map(|s| s.as_ref()).collect();
    let (model, _) = ifcforge_ifcx::read_ifcx(&refs, ir, options)
        .map_err(|e| Error::from(ModelError::Read(format!("IFCX: {e}"))))?;
    Ok(Handle::new(model))
}

/// Whether a source holds IFCX (from its first bytes).
fn ifcx_source(source: &dyn ifcforge_step::ByteSource) -> bool {
    ifcforge_ifcx::is_ifcx_source(source)
}

pub fn new_model(schemas: &mut Schemas, schema: &str, budget: u64) -> Result<Handle> {
    let ir = match schemas.lib.by_id(schema) {
        Ok(ir) => ir,
        Err(_) => schemas.lib.for_file_schema(schema)?,
    };
    let mut options = OpenOptions {
        memory_budget: (budget > 0).then_some(budget as usize),
        ..OpenOptions::default()
    };
    if let Some(spill) = &schemas.spill {
        options.spill = Some(spill.clone());
    }
    Ok(Handle::new(Model::new_with(ir, options)))
}

/// A model migrated to another schema version, and the migration report
/// (JSON and HTML). `validate`: also validates the result (rules
/// included) and puts the outcome in the report.
pub fn migrate(
    h: &Handle,
    schemas: &mut Schemas,
    target: &str,
    tables: bool,
    budget: u64,
    validate: bool,
    progress: Option<Progress>,
) -> Result<(Handle, String, String)> {
    use ifcforge_model::migrate;
    let entry = migrate::target_entry(target).ok_or_else(|| {
        Error::from(ModelError::Schema(format!(
            "'{target}' is not a known IFC schema"
        )))
    })?;
    let mut options = migrate::MigrateOptions::new();
    options.tables = tables;
    options.open.memory_budget = (budget > 0).then_some(budget as usize);
    options.open.progress = progress_fn(progress.clone());
    if let Some(spill) = &schemas.spill {
        options.open.spill = Some(spill.clone());
    }
    options.progress = progress.clone();
    let lib = &mut schemas.lib;
    let mut provide = |id: &str| lib.by_id(id);
    let (model, mut report) = migrate::migrate(&h.model, entry.id, &mut provide, &options)?;
    if validate {
        let v = model.validate_with(true, progress_fn(progress))?;
        report.set_validation(&v, 100);
    }
    let (json, html) = (report.to_json(), report.to_html());
    Ok((Handle::new(model), json, html))
}

/// Models of one project federated into a new model (the first is the
/// base), and the report as JSON. `options` is JSON: `{"spatial":
/// "separate"|"globalid"|"name", "elements": "keep"|"globalid"|"position"|"shape",
/// "tolerance": metres, "names": [file names]}`, every member optional.
pub fn federate(
    models: &[&Handle],
    schemas: &mut Schemas,
    options: &str,
    budget: u64,
    progress: Option<Progress>,
) -> Result<(Handle, String)> {
    use ifcforge_model::federate::{self, ElementMerge, FederateOptions, SpatialMerge};
    let o: Json = if options.trim().is_empty() {
        Json::Object(Default::default())
    } else {
        serde_json::from_str(options).map_err(|e| argument(format!("options: {e}")))?
    };
    let mut fo = FederateOptions::default();
    if let Some(v) = o.get("spatial") {
        fo.spatial = v
            .as_str()
            .and_then(SpatialMerge::parse)
            .ok_or_else(|| argument("options.spatial: separate, globalid or name"))?;
    }
    if let Some(v) = o.get("elements") {
        fo.elements = v
            .as_str()
            .and_then(ElementMerge::parse)
            .ok_or_else(|| argument("options.elements: keep, globalid, position or shape"))?;
    }
    if let Some(v) = o.get("tolerance") {
        fo.tolerance = v
            .as_f64()
            .filter(|t| t.is_finite() && *t >= 0.0)
            .ok_or_else(|| argument("options.tolerance: a distance in metres"))?;
    }
    if let Some(v) = o.get("names").and_then(Json::as_array) {
        fo.names = v
            .iter()
            .map(|n| n.as_str().unwrap_or_default().to_string())
            .collect();
    }
    fo.open.memory_budget = (budget > 0).then_some(budget as usize);
    fo.open.progress = progress_fn(progress.clone());
    if let Some(spill) = &schemas.spill {
        fo.open.spill = Some(spill.clone());
    }
    fo.progress = progress;
    fo.shapes = Some(ifcforge_geometry::federation_shapes());
    let refs: Vec<&Model> = models.iter().map(|h| &h.model).collect();
    let lib = &mut schemas.lib;
    let mut provide = |id: &str| lib.by_id(id);
    let (model, report) = federate::federate(&refs, &mut provide, &fo)?;
    Ok((Handle::new(model), report.to_json()))
}

/// What migrating a model of schema `from` to `to` changes, from the two
/// schemas and the tables (no model): a JSON array of changes.
pub fn migration_preview_json(
    schemas: &mut Schemas,
    from: &str,
    to: &str,
    tables: bool,
) -> Result<String> {
    let lib = &mut schemas.lib;
    let mut provide = |id: &str| lib.by_id(id);
    let changes = ifcforge_model::migrate::preview(from, to, &mut provide, tables)?;
    serde_json::to_string(&changes).map_err(|e| argument(e.to_string()))
}

fn record_json(r: &ifcforge_model::Record) -> String {
    let params: Vec<Json> = r.params.iter().map(to_json).collect();
    format!(
        "{{\"name\":{},\"params\":{}}}",
        quote(&r.name),
        Json::Array(params)
    )
}

/// Schema, format, counts, header and sections.
pub fn info_json(h: &Handle) -> String {
    let m = &h.model;
    let header: Vec<String> = m.header.entities.iter().map(record_json).collect();
    let sections: Vec<Json> = m
        .sections()
        .iter()
        .map(|s| serde_json::json!({"name": s.name, "schemas": s.schemas}))
        .collect();
    let (reading, transcoding) = m.reading_diagnostics();
    format!(
        "{{\"schema\":{},\"format\":{},\"instances\":{},\"header\":[{}],\"sections\":{},\"reading_errors\":{},\"reading_warnings\":{},\"transcoding_errors\":{},\"read_only\":{},\"in_transaction\":{}}}",
        quote(&m.schema().name),
        quote(m.format()),
        m.len(),
        header.join(","),
        Json::Array(sections),
        reading.map_or(0, |d| d.errors),
        reading.map_or(0, |d| d.warnings),
        transcoding.map_or(0, |d| d.errors),
        m.is_read_only(),
        m.in_transaction(),
    )
}

/// Replaces the header with records given as in [`info_json`].
pub fn set_header_json(h: &mut Handle, json: &str) -> Result<()> {
    let j: Json = serde_json::from_str(json).map_err(|e| argument(format!("header JSON: {e}")))?;
    let list = j
        .as_array()
        .ok_or_else(|| argument("the header must be a list of records"))?;
    let ir = h.model.schema_rc();
    let mut entities = Vec::new();
    for r in list {
        let name = r
            .get("name")
            .and_then(Json::as_str)
            .ok_or_else(|| argument("a header record needs a \"name\""))?;
        let params = r
            .get("params")
            .and_then(Json::as_array)
            .ok_or_else(|| argument("a header record needs \"params\""))?;
        let params = params
            .iter()
            .map(|p| from_json(&ir, p, None, 0))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(argument)?;
        entities.push(ifcforge_model::Record {
            name: name.to_ascii_uppercase(),
            params,
        });
    }
    Ok(h.model.set_header(ifcforge_model::Header { entities })?)
}

/// Copies the first `out.len()` of `ids` into `out`; returns how many
/// there are.
pub fn fill(ids: impl Iterator<Item = u64>, out: &mut [u64]) -> u64 {
    let mut n = 0u64;
    for id in ids {
        if let Some(slot) = out.get_mut(n as usize) {
            *slot = id;
        }
        n += 1;
    }
    n
}

pub fn attributes_json(h: &Handle, entity: &str) -> Result<String> {
    let list: Vec<Json> = h
        .model
        .attributes(entity)?
        .iter()
        .map(attribute_json)
        .collect();
    Ok(Json::Array(list).to_string())
}

/// `{"id":..,"type":"IfcWall","attributes":{"GlobalId":..,...}}`, explicit
/// attributes in parameter order; a complex instance has `"records"`.
pub fn instance_json(h: &Handle, id: u64) -> Result<String> {
    let m = &h.model;
    let inst = m.instance(id)?;
    let ir = m.schema();
    let record = |r: &ifcforge_model::Record, own: bool| -> String {
        let mut s = String::from("{");
        let e = ir.entity_by_name(&r.name);
        let _ = write!(
            s,
            "\"type\":{},\"attributes\":{{",
            quote(e.map_or(r.name.as_str(), |e| e.name.as_str()))
        );
        let names: Vec<String> = match e {
            Some(e) if own => e
                .explicit
                .iter()
                .filter(|a| a.redeclares.is_none())
                .map(|a| a.name.clone())
                .collect(),
            Some(e) => e.layout.iter().map(|s| s.name.clone()).collect(),
            None => vec![],
        };
        for (k, v) in r.params.iter().enumerate() {
            if k > 0 {
                s.push(',');
            }
            let name = names.get(k).cloned().unwrap_or_else(|| format!("#{k}"));
            let _ = write!(s, "{}:{}", quote(&name), to_json(v));
        }
        s.push_str("}}");
        s
    };
    Ok(match &inst.body {
        InstanceBody::Simple(r) => {
            let body = record(r, false);
            format!("{{\"id\":{id},{}", &body[1..])
        }
        InstanceBody::Complex(rs) => {
            let parts: Vec<String> = rs.iter().map(|r| record(r, true)).collect();
            format!(
                "{{\"id\":{id},\"type\":{},\"records\":[{}]}}",
                quote(&m.entity_name(id)?),
                parts.join(",")
            )
        }
    })
}

pub fn get_json(h: &Handle, id: u64, attribute: &str) -> Result<String> {
    Ok(to_json(&h.model.get(id, attribute)?).to_string())
}

pub fn set_json(h: &mut Handle, id: u64, attribute: &str, json: &str) -> Result<()> {
    let j: Json = serde_json::from_str(json).map_err(|e| argument(format!("value JSON: {e}")))?;
    let ty = h.model.attribute_type(id, attribute)?;
    let v = from_json(h.model.schema(), &j, Some(&ty), 0)
        .map_err(|e| Error::from(ModelError::Value(format!("{attribute}: {e}"))))?;
    Ok(h.model.set(id, attribute, v)?)
}

/// Creates an instance from `{"Attribute": value, ...}`; returns its id.
pub fn create_json(h: &mut Handle, entity: &str, json: &str) -> Result<u64> {
    let j: Json = if json.trim().is_empty() {
        Json::Object(Default::default())
    } else {
        serde_json::from_str(json).map_err(|e| argument(format!("attributes JSON: {e}")))?
    };
    let map = j
        .as_object()
        .ok_or_else(|| argument("the attributes must be a JSON object"))?;
    let mut values = Vec::with_capacity(map.len());
    for (name, v) in map {
        let ty = h.model.entity_attribute_type(entity, name)?;
        let v = from_json(h.model.schema(), v, Some(&ty), 0)
            .map_err(|e| Error::from(ModelError::Value(format!("{name}: {e}"))))?;
        values.push((name.as_str(), v));
    }
    Ok(h.model.create(entity, &values)?)
}

pub fn used_in(h: &Handle, id: u64, role: &str) -> Result<Vec<u64>> {
    Ok(h.model.query().used_in(id, role)?)
}

/// The validation report as JSON (at most `max_items` diagnostics and
/// rule failures listed).
pub fn validate_json(
    h: &Handle,
    rules: bool,
    max_items: usize,
    progress: Option<Progress>,
) -> Result<String> {
    let v = h.model.validate_with(rules, progress_fn(progress))?;
    Ok(validation_json(&v, max_items))
}

/// Instance `#id` alone validated, as JSON ([`validate_json`]; UNIQUE and
/// global rules need the whole model).
pub fn validate_instance_json(h: &Handle, id: u64, max_items: usize) -> Result<String> {
    Ok(validation_json(&h.model.validate_instance(id)?, max_items))
}

fn validation_json(v: &ifcforge_model::ModelValidation, max_items: usize) -> String {
    let d = &v.instances.diagnostics;
    let diagnostics: Vec<Json> = d
        .list
        .iter()
        .take(max_items)
        .map(|x| {
            serde_json::json!({
                "severity": match x.severity {
                    ifcforge_step::Severity::Error => "error",
                    ifcforge_step::Severity::Warning => "warning",
                },
                "instance": x.instance,
                "message": x.message,
            })
        })
        .collect();
    let rules = v.rules.as_ref().map(|r| {
        let failures: Vec<Json> = r
            .failures
            .iter()
            .take(max_items)
            .map(|f| {
                serde_json::json!({
                    "kind": f.kind.name(),
                    "instance": f.id,
                    "declared_in": f.declared_in,
                    "rule": f.rule,
                    "attribute": f.attribute,
                    "outcome": match &f.outcome {
                        ifcforge_model::Outcome::Violated => "violated".to_string(),
                        ifcforge_model::Outcome::Error(e) => format!("error: {e}"),
                    },
                    "detail": f.detail,
                    "message": f.to_string(),
                })
            })
            .collect();
        serde_json::json!({
            "instances": r.instances,
            "evaluations": r.evaluations,
            "unknown": r.unknown,
            "violations": r.violations,
            "errors": r.errors,
            "failures": failures,
            "not_evaluated": r.not_evaluated,
        })
    });
    serde_json::json!({
        "valid": v.is_valid(),
        "instances": {
            "checked": v.instances.checked,
            "errors": d.errors,
            "warnings": d.warnings,
            "unknown_types": v.instances.unknown_types,
            "diagnostics": diagnostics,
        },
        "rules": rules,
    })
    .to_string()
}

fn element_value(
    h: &Handle,
    id: u64,
    attribute: &str,
    json: &str,
) -> Result<ifcforge_model::Value> {
    let j: Json = serde_json::from_str(json).map_err(|e| argument(format!("value JSON: {e}")))?;
    let ty = h.model.aggregate_element_type(id, attribute)?;
    from_json(h.model.schema(), &j, Some(&ty), 0)
        .map_err(|e| Error::from(ModelError::Value(format!("{attribute}: {e}"))))
}

pub fn aggregate_get_json(h: &Handle, id: u64, attribute: &str, index: usize) -> Result<String> {
    Ok(to_json(&h.model.aggregate_get(id, attribute, index)?).to_string())
}

/// Appends (`index` < 0), inserts (`replace` false) or replaces an element.
pub fn aggregate_put_json(
    h: &mut Handle,
    id: u64,
    attribute: &str,
    index: i64,
    replace: bool,
    json: &str,
) -> Result<()> {
    let v = element_value(h, id, attribute, json)?;
    let m = &mut h.model;
    match (index, replace) {
        (i, _) if i < 0 => Ok(m.aggregate_add(id, attribute, v)?),
        (i, false) => Ok(m.aggregate_insert(id, attribute, i as usize, v)?),
        (i, true) => Ok(m.aggregate_set(id, attribute, i as usize, v)?),
    }
}

fn attribute_json(a: &ifcforge_model::AttributeInfo) -> Json {
    let (kind, index) = match a.kind {
        AttributeKind::Explicit(i) => ("explicit", Some(i)),
        AttributeKind::Derived => ("derived", None),
        AttributeKind::Inverse => ("inverse", None),
    };
    serde_json::json!({
        "name": a.name,
        "entity": a.entity,
        "kind": kind,
        "index": index,
        "type": a.ty,
        "optional": a.optional,
    })
}

/// The schema's entities, types and global rules (names), as JSON.
pub fn schema_json(h: &Handle) -> String {
    let m = &h.model;
    let rules: Vec<Json> = m
        .global_rules()
        .into_iter()
        .map(|r| serde_json::json!({"name": r.name, "entities": r.entities, "where_rules": r.where_rules}))
        .collect();
    serde_json::json!({
        "name": m.schema().name,
        "entities": m.schema_entity_names(),
        "types": m.schema_type_names(),
        "global_rules": rules,
    })
    .to_string()
}

pub fn entity_info_json(h: &Handle, entity: &str) -> Result<String> {
    let e = h.model.entity_info(entity)?;
    let unique: Vec<Json> = e
        .unique_rules
        .iter()
        .map(|(l, a)| serde_json::json!({"label": l, "attributes": a}))
        .collect();
    Ok(serde_json::json!({
        "name": e.name,
        "abstract": e.is_abstract,
        "supertypes": e.supertypes,
        "subtypes": e.subtypes,
        "attributes": e.attributes.iter().map(attribute_json).collect::<Vec<_>>(),
        "where_rules": e.where_rules,
        "unique_rules": unique,
    })
    .to_string())
}

pub fn type_info_json(h: &Handle, name: &str) -> Result<String> {
    let t = h.model.type_info(name)?;
    let (kind, detail) = match t.kind {
        ifcforge_model::TypeKind::Defined(u) => ("defined", serde_json::json!({"underlying": u})),
        ifcforge_model::TypeKind::Enumeration(items) => {
            ("enumeration", serde_json::json!({"items": items}))
        }
        ifcforge_model::TypeKind::Select(items) => {
            ("select", serde_json::json!({"members": items}))
        }
    };
    let mut j = serde_json::json!({"name": t.name, "kind": kind, "where_rules": t.where_rules});
    if let (Some(o), Some(d)) = (j.as_object_mut(), detail.as_object()) {
        for (k, v) in d {
            o.insert(k.clone(), v.clone());
        }
    }
    Ok(j.to_string())
}

/// Runs `f` with the model telling `progress` how writing advances
/// (stage `writing`, instances).
pub fn with_write_progress<T>(h: &Handle, progress: Option<Progress>, f: impl FnOnce() -> T) -> T {
    if let Some(p) = progress {
        h.model.set_write_progress(Some(Rc::new(move |done, total| {
            p("writing", done, total, "")
        })));
    }
    let r = f();
    h.model.set_write_progress(None);
    r
}

/// Writes the model in `format` to `out`, streaming.
pub fn write_to<W: std::io::Write>(h: &Handle, format: i32, out: W) -> Result<()> {
    let m = &h.model;
    let io = |e: std::io::Error| Error::from(ModelError::Io(e.to_string()));
    match format {
        FORMAT_STEP => m.write_step(out).map(drop).map_err(io),
        FORMAT_IFCXML => write_ifcxml(m, out).map(drop).map_err(io),
        FORMAT_IFCZIP => write_ifczip(m, out, "model.ifc", Inner::Step)
            .map(drop)
            .map_err(io),
        FORMAT_IFCZIP_XML => write_ifczip(m, out, "model.ifcXML", Inner::Xml)
            .map(drop)
            .map_err(io),
        FORMAT_IFCX => write_ifcx(m, out).map(drop).map_err(io),
        f => Err(argument(format!("unknown format {f}"))),
    }
}

/// The model in `format`, in memory.
pub fn write(h: &Handle, format: i32) -> Result<Vec<u8>> {
    let m = &h.model;
    let io = |e: std::io::Error| Error::from(ModelError::Io(e.to_string()));
    match format {
        FORMAT_STEP => m.write_step(Vec::new()).map_err(io),
        FORMAT_IFCXML => write_ifcxml(m, Vec::new()).map_err(io),
        FORMAT_IFCZIP => write_ifczip(m, Vec::new(), "model.ifc", Inner::Step).map_err(io),
        FORMAT_IFCZIP_XML => write_ifczip(m, Vec::new(), "model.ifcXML", Inner::Xml).map_err(io),
        FORMAT_IFCX => write_ifcx(m, Vec::new()).map_err(io),
        f => Err(argument(format!("unknown format {f}"))),
    }
}

/// Saves the model to `path`, the extension giving the format (`.ifcx`:
/// IFCX, through a `.part` file renamed when complete).
pub fn save(h: &Handle, path: &str) -> Result<()> {
    if !path.to_ascii_lowercase().ends_with(".ifcx") {
        return Ok(h.model.save(path)?);
    }
    let io = |e: std::io::Error| Error::from(ModelError::Io(format!("{path}: {e}")));
    let part = format!("{path}.part");
    let written = (|| -> std::io::Result<()> {
        let file = std::fs::File::create(&part)?;
        let name = std::path::Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("model.ifcx")
            .to_string();
        let options = ifcforge_ifcx::WriteOptions {
            id: name,
            ..ifcforge_ifcx::WriteOptions::default()
        };
        let (out, _) = ifcforge_ifcx::write_ifcx(
            &h.model,
            std::io::BufWriter::with_capacity(1 << 16, file),
            &options,
            None,
        )?;
        out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&part, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    written.map_err(io)
}

/// IFCX with the default header (`model.ifcx`, now).
fn write_ifcx<W: std::io::Write>(m: &Model, out: W) -> std::io::Result<W> {
    let options = ifcforge_ifcx::WriteOptions {
        id: "model.ifcx".into(),
        ..ifcforge_ifcx::WriteOptions::default()
    };
    ifcforge_ifcx::write_ifcx(m, out, &options, None).map(|(w, _)| w)
}

// --- Geometry ----------------------------------------------------------

/// Geometry output formats of [`geometry_write`].
pub const GEOMETRY_GLB: i32 = 0;
pub const GEOMETRY_OBJ: i32 = 1;

/// Geometry options from JSON (`null` or absent fields: the defaults):
/// `{"coordinates": "map"|"project", "tolerance": metres, "angle": radians,
/// "openings": bool, "spaces": bool, "drawings": bool, "textureDir": path}`.
pub fn geometry_options(json: Option<&str>) -> Result<ifcforge_geometry::Options> {
    let mut o = ifcforge_geometry::Options::default();
    let Some(text) = json.filter(|t| !t.trim().is_empty()) else {
        return Ok(o);
    };
    let j: Json = serde_json::from_str(text).map_err(|e| argument(format!("options: {e}")))?;
    if j.is_null() {
        return Ok(o);
    }
    let Some(map) = j.as_object() else {
        return Err(argument("options must be a JSON object"));
    };
    for (k, v) in map {
        if v.is_null() {
            continue;
        }
        match k.as_str() {
            "coordinates" => {
                o.coordinates = match v.as_str() {
                    Some("map") => ifcforge_geometry::Coordinates::Map,
                    Some("project") => ifcforge_geometry::Coordinates::Project,
                    _ => return Err(argument("coordinates: \"map\" or \"project\"")),
                }
            }
            "tolerance" => {
                o.chord_tolerance = v
                    .as_f64()
                    .filter(|x| *x > 0.0 && x.is_finite())
                    .ok_or_else(|| argument("tolerance: a positive number of metres"))?
            }
            "angle" => {
                o.angle_tolerance = v
                    .as_f64()
                    .filter(|x| *x > 0.0 && x.is_finite())
                    .ok_or_else(|| argument("angle: a positive number of radians"))?
            }
            "openings" => {
                o.openings = v.as_bool().ok_or_else(|| argument("openings: a boolean"))?
            }
            "spaces" => o.spaces = v.as_bool().ok_or_else(|| argument("spaces: a boolean"))?,
            "drawings" => {
                o.drawings = v.as_bool().ok_or_else(|| argument("drawings: a boolean"))?
            }
            "textureDir" => {
                o.texture_dir = Some(
                    v.as_str()
                        .ok_or_else(|| argument("textureDir: a folder path"))?
                        .into(),
                )
            }
            other => return Err(argument(format!("options: unknown field '{other}'"))),
        }
    }
    Ok(o)
}

fn io_error(e: std::io::Error) -> Error {
    Error::from(ModelError::Io(e.to_string()))
}

/// Writes the geometry in `format` to `out` (GLB keeps its binary chunk
/// in memory until the end).
pub fn geometry_write_to<W: std::io::Write>(
    h: &Handle,
    format: i32,
    options: Option<&str>,
    out: W,
    progress: Option<Progress>,
) -> Result<()> {
    let engine = ifcforge_geometry::Engine::new(&h.model, geometry_options(options)?);
    let mut report = |done: usize, total: usize| {
        if let Some(p) = &progress {
            p("geometry", done as u64, total as u64, "");
        }
    };
    match format {
        GEOMETRY_GLB => engine
            .write_glb(out, std::io::Cursor::new(Vec::new()), Some(&mut report))
            .map(drop)
            .map_err(io_error),
        GEOMETRY_OBJ => engine
            .write_obj(out, None, Some(&mut report))
            .map(drop)
            .map_err(io_error),
        f => Err(argument(format!("unknown geometry format {f}"))),
    }
}

/// Streams every product's shape to `out` in the binary format of
/// `Engine::write_stream`.
pub fn geometry_stream_to<W: std::io::Write>(
    h: &Handle,
    options: Option<&str>,
    out: W,
    progress: Option<Progress>,
) -> Result<()> {
    let engine = ifcforge_geometry::Engine::new(&h.model, geometry_options(options)?);
    let mut report = |done: usize, total: usize| {
        if let Some(p) = &progress {
            p("geometry", done as u64, total as u64, "");
        }
    };
    engine
        .write_stream(out, Some(&mut report))
        .map(drop)
        .map_err(io_error)
}

/// The geometry in `format`, in memory.
pub fn geometry_write(
    h: &Handle,
    format: i32,
    options: Option<&str>,
    progress: Option<Progress>,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    geometry_write_to(h, format, options, &mut out, progress)?;
    Ok(out)
}

/// The shapes of products (all of them for an empty list) as JSON: the
/// placement (16 numbers, by column) and, per piece, the colour, the
/// positions (product coordinates, metres) and the triangles.
pub fn geometry_json(h: &Handle, ids: &[u64], options: Option<&str>) -> Result<String> {
    let engine = ifcforge_geometry::Engine::new(&h.model, geometry_options(options)?);
    let ids: Vec<u64> = if ids.is_empty() {
        engine.products()
    } else {
        ids.to_vec()
    };
    let num = |v: f64| {
        if v.is_finite() {
            format!("{v}")
        } else {
            "null".into()
        }
    };
    let mut s = String::from("[");
    for (k, id) in ids.iter().enumerate() {
        if k > 0 {
            s.push(',');
        }
        let shape = match engine.product_shape(*id) {
            Ok(Some(shape)) => shape,
            Ok(None) => {
                let _ = write!(
                    s,
                    "{{\"product\":{id},\"placement\":null,\"pieces\":[],\"lines\":[],\"texts\":[],\"lights\":[],\"errors\":[]}}"
                );
                continue;
            }
            Err(e) => {
                let _ = write!(
                    s,
                    "{{\"product\":{id},\"placement\":null,\"pieces\":[],\"lines\":[],\"texts\":[],\"lights\":[],\"errors\":[{{\"instance\":{},\"message\":{}}}]}}",
                    e.instance.map_or("null".into(), |i| i.to_string()),
                    quote(&e.message)
                );
                continue;
            }
        };
        let cols: Vec<String> = shape
            .placement
            .to_columns()
            .iter()
            .map(|v| num(*v))
            .collect();
        let _ = write!(
            s,
            "{{\"product\":{id},\"placement\":[{}],\"pieces\":[",
            cols.join(",")
        );
        for (j, p) in shape.pieces.iter().enumerate() {
            let mut mesh = p.mesh.clone();
            mesh.compact();
            if j > 0 {
                s.push(',');
            }
            let color = p.color.map_or("null".into(), |c| {
                format!("[{},{},{},{}]", c.r, c.g, c.b, c.a)
            });
            let textured = p.texture.is_some() && mesh.uv.len() == mesh.positions.len();
            let texture = p
                .texture
                .filter(|_| textured)
                .map_or("null".into(), |t| t.to_string());
            let _ = write!(
                s,
                "{{\"item\":{},\"color\":{color},\"texture\":{texture},\"positions\":[",
                p.item
            );
            for (i, v) in mesh.positions.iter().enumerate() {
                let _ = write!(
                    s,
                    "{}{},{},{}",
                    if i > 0 { "," } else { "" },
                    num(v.x),
                    num(v.y),
                    num(v.z)
                );
            }
            if textured {
                s.push_str("],\"uv\":[");
                for (i, q) in mesh.uv.iter().enumerate() {
                    let _ = write!(
                        s,
                        "{}{},{}",
                        if i > 0 { "," } else { "" },
                        num(q.x),
                        num(q.y)
                    );
                }
            }
            s.push_str("],\"indices\":[");
            for (i, t) in mesh.triangles.iter().enumerate() {
                let _ = write!(
                    s,
                    "{}{},{},{}",
                    if i > 0 { "," } else { "" },
                    t[0],
                    t[1],
                    t[2]
                );
            }
            s.push_str("]}");
        }
        s.push_str("],");
        drawing_json(&mut s, &shape);
        s.push_str(",\"errors\":[");
        for (j, e) in shape.errors.iter().enumerate() {
            let _ = write!(
                s,
                "{}{{\"instance\":{},\"message\":{}}}",
                if j > 0 { "," } else { "" },
                e.instance.map_or("null".into(), |i| i.to_string()),
                quote(&e.message)
            );
        }
        s.push_str("]}");
    }
    s.push(']');
    Ok(s)
}

/// `"lines":[...],"texts":[...],"lights":[...]` of a shape.
fn drawing_json(s: &mut String, shape: &ifcforge_geometry::Shape) {
    let num = |v: f64| {
        if v.is_finite() {
            format!("{v}")
        } else {
            "null".into()
        }
    };
    let opt = |v: Option<f64>| v.map_or("null".into(), num);
    let color = |c: Option<ifcforge_geometry::Color>| {
        c.map_or("null".into(), |c| {
            format!("[{},{},{},{}]", c.r, c.g, c.b, c.a)
        })
    };
    let vec3 = |v: ifcforge_geometry::Vec3| format!("[{},{},{}]", num(v.x), num(v.y), num(v.z));
    let ostr = |v: &Option<String>| v.as_deref().map_or("null".into(), quote);
    s.push_str("\"lines\":[");
    for (i, l) in shape.lines.iter().enumerate() {
        let pts: Vec<String> = l
            .points
            .iter()
            .map(|p| format!("{},{},{}", num(p.x), num(p.y), num(p.z)))
            .collect();
        let _ = write!(
            s,
            "{}{{\"item\":{},\"color\":{},\"points\":[{}]}}",
            if i > 0 { "," } else { "" },
            l.item,
            color(l.color),
            pts.join(",")
        );
    }
    s.push_str("],\"texts\":[");
    for (i, t) in shape.texts.iter().enumerate() {
        let cols: Vec<String> = t.placement.to_columns().iter().map(|v| num(*v)).collect();
        let _ = write!(
            s,
            "{}{{\"item\":{},\"color\":{},\"text\":{},\"placement\":[{}],\"path\":\"{}\",\"extent\":{},\"alignment\":{},\"font\":{},\"size\":{}}}",
            if i > 0 { "," } else { "" },
            t.item,
            color(t.color),
            quote(&t.literal),
            cols.join(","),
            t.path.name(),
            t.extent
                .map_or("null".into(), |[w, h]| format!("[{},{}]", num(w), num(h))),
            ostr(&t.alignment),
            ostr(&t.font),
            opt(t.size)
        );
    }
    s.push_str("],\"lights\":[");
    for (i, l) in shape.lights.iter().enumerate() {
        let c = l.color;
        let _ = write!(
            s,
            "{}{{\"item\":{},\"kind\":\"{}\",\"name\":{},\"color\":[{},{},{}],\"intensity\":{},\"ambientIntensity\":{},\"position\":{},\"direction\":{},\"radius\":{},\"attenuation\":[{},{},{}],\"spreadAngle\":{},\"beamWidthAngle\":{},\"concentrationExponent\":{},\"luminousFlux\":{},\"colourTemperature\":{}}}",
            if i > 0 { "," } else { "" },
            l.item,
            l.kind.name(),
            quote(&l.name),
            c.r,
            c.g,
            c.b,
            opt(l.intensity),
            opt(l.ambient_intensity),
            vec3(l.position),
            vec3(l.direction),
            opt(l.radius),
            num(l.attenuation[0]),
            num(l.attenuation[1]),
            num(l.attenuation[2]),
            opt(l.spread_angle),
            opt(l.beam_width_angle),
            opt(l.concentration),
            opt(l.luminous_flux),
            opt(l.colour_temperature)
        );
    }
    s.push(']');
}

/// The image of a texture (`IfcSurfaceTexture`): PNG or JPEG bytes.
pub fn texture_image(h: &Handle, texture: u64, options: Option<&str>) -> Result<Vec<u8>> {
    let engine = ifcforge_geometry::Engine::new(&h.model, geometry_options(options)?);
    engine.texture(texture).map(|t| t.data).ok_or_else(|| {
        Error::from(ModelError::NotFound(format!(
            "#{texture}: no texture image can be read"
        )))
    })
}

/// Units, georeferencing, site and the frame of the results as JSON.
pub fn location_json(h: &Handle, options: Option<&str>) -> Result<String> {
    let engine = ifcforge_geometry::Engine::new(&h.model, geometry_options(options)?);
    let num = |v: f64| {
        if v.is_finite() {
            Json::from(v)
        } else {
            Json::Null
        }
    };
    let opt = |v: Option<f64>| v.map_or(Json::Null, num);
    let cols = |t: ifcforge_geometry::Transform| {
        Json::Array(t.to_columns().iter().map(|v| num(*v)).collect())
    };
    let loc = &engine.location;
    let georef = loc.georeference.as_ref().map_or(Json::Null, |g| {
        serde_json::json!({
            "method": format!("{:?}", g.method),
            "source": g.source,
            "crs": g.crs.as_ref().map(|c| serde_json::json!({
                "name": c.name,
                "description": c.description,
                "geodeticDatum": c.geodetic_datum,
                "verticalDatum": c.vertical_datum,
                "mapProjection": c.map_projection,
                "mapZone": c.map_zone,
                "mapUnit": c.map_unit,
                "mapUnitMetres": num(c.map_unit_metres),
                "wkt": c.wkt,
                "entity": c.entity,
            })),
            "eastings": num(g.eastings),
            "northings": num(g.northings),
            "orthogonalHeight": num(g.orthogonal_height),
            "rotation": num(g.rotation),
            "scale": num(g.scale),
            "factors": [num(g.factors.x), num(g.factors.y), num(g.factors.z)],
            "toMap": g.to_map.map_or(Json::Null, cols),
            "notes": g.notes,
        })
    });
    let j = serde_json::json!({
        "units": {
            "length": num(engine.units.length),
            "lengthName": engine.units.length_name,
            "angle": num(engine.units.angle),
            "angleName": engine.units.angle_name,
        },
        "coordinates": if engine.in_map_coordinates() { "map" } else { "project" },
        "frame": cols(engine.frame()),
        "world": cols(loc.world),
        "georeference": georef,
        "site": loc.site.as_ref().map(|s| serde_json::json!({
            "site": s.site,
            "latitude": opt(s.latitude),
            "longitude": opt(s.longitude),
            "elevation": opt(s.elevation),
        })),
        "trueNorth": loc.true_north.map(|n| vec![num(n.x), num(n.y)]),
    });
    Ok(j.to_string())
}
