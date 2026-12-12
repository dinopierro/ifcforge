// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Federation: several models of one project (architecture, structure,
//! building services...) merged into one model.
//!
//! The first model is the base: its project, units, representation contexts
//! and header are those of the result. Every other model is migrated to the
//! base schema when it has another one, and its lengths, areas and volumes
//! are converted to the base units. Then each of its instances is written
//! after the base's with new ids, except what is the same as something
//! already written:
//!
//! - its project is the base project; its representation contexts are the
//!   base's of the same type (sub-contexts: same identifier and view), and
//!   any other one is added to the base project;
//! - spatial elements (sites, buildings, storeys, spaces...) are kept apart
//!   ([`SpatialMerge::Separate`]), or are the same when they have the same
//!   `GlobalId` ([`SpatialMerge::GlobalId`]), or also when they have the
//!   same class and name under the same parent, storeys at the same
//!   elevation too ([`SpatialMerge::Name`]);
//! - elements are all kept ([`ElementMerge::Keep`]), or are the same when
//!   they have the same `GlobalId` ([`ElementMerge::GlobalId`]), or also
//!   when they have the same class and name at the same place
//!   ([`ElementMerge::Position`]), or also when they have the same class
//!   and the same geometry: bounds and volume ([`ElementMerge::Shape`]);
//!   types follow the elements.
//!
//! An instance that is the same as one already written is left out and
//! every reference to it goes to that one, which so receives its data:
//! property sets and quantities it lacks, properties missing from a set of
//! the same name (added to that set when only this instance uses it),
//! classifications, documents and any other relationship. A relationship
//! an object can have once (its storey, its type, its material, its parent)
//! is kept from the first model. A `GlobalId` written twice otherwise gets
//! a new value. Everything done is counted in the [`FederationReport`].
//!
//! Instances are read one at a time and written as Part 21 to a store that
//! spills beyond the memory budget; the indexes kept are proportional to
//! the objects with a `GlobalId` (16 bytes and an id each, plus a position
//! for [`ElementMerge::Position`]).

use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::rc::Rc;

use ifcforge_schema::{Bound, SchemaIr, TypeRef, Underlying};
use ifcforge_step::{InstanceBody, Population, StepWriter, Value};

use crate::migrate::{self, MigrateOptions, MigrateProgress, SchemaProvider, SpillBytes};
use crate::{Model, ModelError, OpenOptions};

/// How spatial elements of different models are matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpatialMerge {
    /// Each model keeps its own sites, buildings and storeys under the one
    /// project.
    Separate,
    /// The same `GlobalId` is the same spatial element.
    #[default]
    GlobalId,
    /// The same `GlobalId`, or the same class and name under the same
    /// parent (storeys also at the same elevation).
    Name,
}

/// How elements of different models are matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ElementMerge {
    /// Every element is kept.
    Keep,
    /// The same `GlobalId` is the same element.
    #[default]
    GlobalId,
    /// The same `GlobalId`, or the same class and name at the same place
    /// (the origin of its placement, within the tolerance).
    Position,
    /// As [`ElementMerge::Position`], or also the same class with the same
    /// geometry: the same bounds in project coordinates (each face within
    /// the tolerance) and the same volume (within 2 %), whatever its name
    /// and `GlobalId`. Needs [`FederateOptions::shapes`].
    Shape,
}

/// What the geometry of an element is like, in metres in project
/// coordinates: its bounds and the volume of its closed meshes (0 when it
/// has none).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShapeSize {
    pub lo: [f64; 3],
    pub hi: [f64; 3],
    pub volume: f64,
}

/// Gives, for a model, a function telling the [`ShapeSize`] of its
/// products (`None`: no geometry). Called once per model; the function it
/// gives may keep caches.
pub type Shapes = Rc<dyn for<'m> Fn(&'m Model) -> Box<dyn FnMut(u64) -> Option<ShapeSize> + 'm>>;

impl SpatialMerge {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "separate" | "keep" => Some(SpatialMerge::Separate),
            "globalid" | "guid" => Some(SpatialMerge::GlobalId),
            "name" => Some(SpatialMerge::Name),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SpatialMerge::Separate => "separate",
            SpatialMerge::GlobalId => "globalid",
            SpatialMerge::Name => "name",
        }
    }
}

impl ElementMerge {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "keep" | "separate" => Some(ElementMerge::Keep),
            "globalid" | "guid" => Some(ElementMerge::GlobalId),
            "position" => Some(ElementMerge::Position),
            "shape" | "geometry" => Some(ElementMerge::Shape),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ElementMerge::Keep => "keep",
            ElementMerge::GlobalId => "globalid",
            ElementMerge::Position => "position",
            ElementMerge::Shape => "shape",
        }
    }
}

/// How to federate.
#[derive(Clone)]
pub struct FederateOptions {
    /// Memory budget and spill store of the migrated models and of the
    /// result.
    pub open: OpenOptions,
    pub spatial: SpatialMerge,
    pub elements: ElementMerge,
    /// Distance in metres within which two placements are the same place
    /// ([`ElementMerge::Position`]) and two storeys at the same elevation.
    pub tolerance: f64,
    /// A name for each model in the report (its file name); `model N` when
    /// missing.
    pub names: Vec<String>,
    /// Told of each stage: stage, done, total (0: unknown), detail.
    pub progress: Option<MigrateProgress>,
    /// Merged pairs kept as examples in the report.
    pub examples: usize,
    /// The geometry of elements, for [`ElementMerge::Shape`] (given by the
    /// geometry engine, which this crate does not depend on).
    pub shapes: Option<Shapes>,
}

impl Default for FederateOptions {
    fn default() -> Self {
        FederateOptions {
            open: OpenOptions::default(),
            spatial: SpatialMerge::default(),
            elements: ElementMerge::default(),
            tolerance: 0.01,
            names: Vec::new(),
            progress: None,
            examples: 20,
            shapes: None,
        }
    }
}

impl std::fmt::Debug for FederateOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FederateOptions")
            .field("open", &self.open)
            .field("spatial", &self.spatial)
            .field("elements", &self.elements)
            .field("tolerance", &self.tolerance)
            .field("names", &self.names)
            .finish_non_exhaustive()
    }
}

/// What federating did with one model.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FederatedFile {
    pub name: String,
    pub schema: String,
    /// The schema it had, when it was migrated to the base schema.
    pub migrated_from: Option<String>,
    pub instances: u64,
    /// Metres per unit of length.
    pub length_unit: f64,
    /// Lengths, areas and volumes were converted to the base units.
    pub converted: bool,
    /// Placed in the base's coordinates through its map conversion and
    /// the base's (the two models are georeferenced differently).
    pub georeferenced: bool,
    /// Ids in the result are the model's plus this.
    pub id_offset: u64,
    pub spatial_merged: u64,
    pub elements_merged: u64,
    pub types_merged: u64,
    pub contexts_merged: u64,
    pub contexts_added: u64,
    /// Properties and quantities added to a set of the same name.
    pub properties_added: u64,
    /// Property sets and quantity sets an element received.
    pub sets_added: u64,
    /// Memberships of relationships left out (already in the result).
    pub relations_trimmed: u64,
    pub relations_dropped: u64,
    pub instances_dropped: u64,
    pub global_ids_renewed: u64,
}

/// Two objects found to be the same.
#[derive(Debug, Clone, PartialEq)]
pub struct MergedPair {
    pub kind: &'static str,
    pub entity: String,
    pub name: String,
    /// Id in the result of the object kept.
    pub kept: u64,
    /// Model and id of the object left out.
    pub file: usize,
    pub id: u64,
    pub by: &'static str,
}

/// What federating did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FederationReport {
    pub schema: String,
    pub spatial: &'static str,
    pub elements: &'static str,
    pub tolerance: f64,
    pub files: Vec<FederatedFile>,
    pub examples: Vec<MergedPair>,
    pub warnings: Vec<String>,
    pub instances: u64,
}

impl FederationReport {
    pub fn to_json(&self) -> String {
        use serde_json::json;
        let files: Vec<_> = self
            .files
            .iter()
            .map(|f| {
                json!({
                    "name": f.name,
                    "schema": f.schema,
                    "migratedFrom": f.migrated_from,
                    "instances": f.instances,
                    "lengthUnit": f.length_unit,
                    "converted": f.converted,
                    "georeferenced": f.georeferenced,
                    "idOffset": f.id_offset,
                    "spatialMerged": f.spatial_merged,
                    "elementsMerged": f.elements_merged,
                    "typesMerged": f.types_merged,
                    "contextsMerged": f.contexts_merged,
                    "contextsAdded": f.contexts_added,
                    "propertiesAdded": f.properties_added,
                    "setsAdded": f.sets_added,
                    "relationsTrimmed": f.relations_trimmed,
                    "relationsDropped": f.relations_dropped,
                    "instancesDropped": f.instances_dropped,
                    "globalIdsRenewed": f.global_ids_renewed,
                })
            })
            .collect();
        let examples: Vec<_> = self
            .examples
            .iter()
            .map(|p| {
                json!({
                    "kind": p.kind,
                    "entity": p.entity,
                    "name": p.name,
                    "kept": p.kept,
                    "file": p.file,
                    "id": p.id,
                    "by": p.by,
                })
            })
            .collect();
        json!({
            "schema": self.schema,
            "spatial": self.spatial,
            "elements": self.elements,
            "tolerance": self.tolerance,
            "instances": self.instances,
            "files": files,
            "examples": examples,
            "warnings": self.warnings,
        })
        .to_string()
    }
}

/// Federates `models` (the first is the base) into a new model.
pub fn federate(
    models: &[&Model],
    provide: &mut SchemaProvider<'_>,
    options: &FederateOptions,
) -> Result<(Model, FederationReport), ModelError> {
    let bytes = SpillBytes::new(
        options.open.memory_budget.map(|b| (b / 4).max(1 << 16)),
        options.open.spill.clone(),
    );
    let (bytes, report, ir) = federate_step(models, provide, options, bytes)?;
    if let Some(p) = &options.progress {
        p("opening the result", 0, 0, "");
    }
    let mut open = options.open.clone();
    open.read_only = false;
    let mut resolve = move |_: Option<&str>| Ok(Rc::clone(&ir));
    let model = Model::open_with(Box::new(bytes), open, &mut resolve)?;
    Ok((model, report))
}

/// Federates `models` into Part 21 written to `out`; also gives the
/// schema of the result.
pub fn federate_step<W: Write>(
    models: &[&Model],
    provide: &mut SchemaProvider<'_>,
    options: &FederateOptions,
    out: W,
) -> Result<(W, FederationReport, Rc<SchemaIr>), ModelError> {
    let Some(base) = models.first() else {
        return Err(ModelError::Value("no model to federate".into()));
    };
    let base_schema = base.schema().name.clone();
    // Models of another schema are migrated to the base schema.
    let mut migrated: Vec<Option<Model>> = Vec::with_capacity(models.len());
    for (k, m) in models.iter().enumerate() {
        if k > 0 && !m.schema().name.eq_ignore_ascii_case(&base_schema) {
            let entry = migrate::target_entry(&base_schema).ok_or_else(|| {
                ModelError::Schema(format!("'{base_schema}' is not a known IFC schema"))
            })?;
            if let Some(p) = &options.progress {
                p(
                    "migrating",
                    k as u64,
                    models.len() as u64,
                    &name_of(options, k),
                );
            }
            let mut mo = MigrateOptions::new();
            mo.open = options.open.clone();
            let (mm, _) = migrate::migrate(m, entry.id, provide, &mo)?;
            migrated.push(Some(mm));
        } else {
            migrated.push(None);
        }
    }
    let all: Vec<&Model> = models
        .iter()
        .zip(&migrated)
        .map(|(m, mm)| mm.as_ref().unwrap_or(m))
        .collect();
    let ir = base.schema_rc();
    let (out, report) = {
        let mut f = Federation::new(&all, &ir, options);
        for (k, m) in models.iter().enumerate() {
            f.report.files[k].migrated_from = migrated[k].as_ref().map(|_| m.schema().name.clone());
        }
        f.analyse()?;
        for k in f.placed_elsewhere.clone() {
            f.warn(format!(
                "{}: objects merged with objects of an earlier model at another place: what they place keeps its place",
                name_of(options, k)
            ));
        }
        let out = f.write(out)?;
        let mut report = f.report;
        report.instances = f.written;
        (out, report)
    };
    Ok((out, report, ir))
}

fn name_of(options: &FederateOptions, k: usize) -> String {
    options
        .names
        .get(k)
        .cloned()
        .unwrap_or_else(|| format!("model {}", k + 1))
}

// ---------------------------------------------------------------------------
// The plan of each model
// ---------------------------------------------------------------------------

/// What to do with the instances of one model when writing it.
#[derive(Default)]
struct Plan {
    offset: u64,
    /// Instances left out, their references going to this id instead.
    redirect: HashMap<u64, u64>,
    /// Instances left out.
    drop: HashSet<u64>,
    /// References removed from an aggregate attribute: instance → (slot,
    /// referenced id in this model).
    remove: HashMap<u64, Vec<(String, u64)>>,
    /// References added to an aggregate attribute: instance → (slot, id in
    /// the result).
    add: HashMap<u64, Vec<(String, u64)>>,
    /// New `GlobalId`s.
    guid: HashMap<u64, String>,
    /// Attributes given another value (of the result).
    set: HashMap<u64, Vec<(String, Value)>>,
    /// Factor of lengths to the base units.
    scale: f64,
    /// From the project coordinates of the model to the base's, in
    /// metres, when the two are georeferenced differently.
    geo: Option<[f64; 12]>,
    /// References left in a list attribute of a relationship.
    left: HashMap<u64, usize>,
}

impl Plan {
    fn global(&self, id: u64) -> u64 {
        self.redirect.get(&id).copied().unwrap_or(self.offset + id)
    }

    fn touched(&self, id: u64) -> bool {
        self.remove.contains_key(&id)
            || self.add.contains_key(&id)
            || self.guid.contains_key(&id)
            || self.set.contains_key(&id)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    Project,
    Spatial,
    Element,
    Type,
    Other,
}

/// A property or quantity set an object has, by name.
#[derive(Clone)]
struct SetState {
    file: usize,
    id: u64,
    /// The object is the only one using it: properties may be added.
    exclusive: bool,
    /// `HasProperties` or `Quantities`.
    slot: &'static str,
    names: HashSet<String>,
    /// The relationship giving it (model, id) and the object there.
    rel: Option<(usize, u64, u64)>,
    /// Made here: its index in the instances made.
    new: Option<usize>,
}

/// A relationship of an object: class, role, the related ids in the
/// result on the other side, and the relationship (model, id).
type Relation = (String, String, Vec<u64>, (usize, u64));
/// Spatial elements by (class, name, parent in the result): id and
/// elevation.
type SpatialIndex = HashMap<(String, String, u64), Vec<(u64, Option<f64>)>>;
/// Elements by (class, name): id and place in metres.
type PlaceIndex = HashMap<(String, String), Vec<(u64, [f64; 3])>>;

/// The [`ShapeSize`] of the products of one model.
type Shaper<'m> = Box<dyn FnMut(u64) -> Option<ShapeSize> + 'm>;
/// Elements by (class, cell of the centre of their bounds): id and size.
type SizeIndex = HashMap<(String, [i64; 3]), Vec<(u64, ShapeSize)>>;

/// What an object kept in the result already has.
#[derive(Default)]
struct ObjectState {
    relations: Vec<Relation>,
    sets: HashMap<String, SetState>,
}

/// An instance decoded with its attribute names.
struct Obj {
    entity: String,
    names: Rc<Vec<String>>,
    params: Vec<Value>,
}

impl Obj {
    fn get(&self, name: &str) -> &Value {
        self.names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(name))
            .and_then(|i| self.params.get(i))
            .unwrap_or(&Value::Null)
    }

    fn text(&self, name: &str) -> Option<String> {
        text(self.get(name))
    }

    fn reference(&self, name: &str) -> Option<u64> {
        reference(self.get(name))
    }
}

fn plain(v: &Value) -> &Value {
    match v {
        Value::Typed(_, inner) => plain(inner),
        v => v,
    }
}

fn text(v: &Value) -> Option<String> {
    match plain(v) {
        Value::String(s) => Some(s.clone()),
        Value::Enumeration(s) => Some(s.clone()),
        _ => None,
    }
}

fn number(v: &Value) -> Option<f64> {
    match plain(v) {
        Value::Real(x) => Some(*x),
        Value::Integer(i) => Some(*i as f64),
        _ => None,
    }
}

fn reference(v: &Value) -> Option<u64> {
    match v {
        Value::Ref(r) => Some(*r),
        _ => None,
    }
}

fn refs(v: &Value, out: &mut Vec<u64>, depth: u32) {
    if depth > 16 {
        return;
    }
    match v {
        Value::Ref(r) => out.push(*r),
        Value::List(items) => {
            for i in items {
                refs(i, out, depth + 1);
            }
        }
        Value::Typed(_, inner) => refs(inner, out, depth + 1),
        _ => {}
    }
}

fn all_refs(v: &Value) -> Vec<u64> {
    let mut out = Vec::new();
    refs(v, &mut out, 0);
    out
}

struct Federation<'a> {
    models: &'a [&'a Model],
    ir: &'a SchemaIr,
    options: &'a FederateOptions,
    plans: Vec<Plan>,
    report: FederationReport,
    layouts: HashMap<String, Rc<Vec<String>>>,
    /// One query per model, made when first needed: making one sets up
    /// the evaluator, too costly for each lookup.
    queries: Vec<std::cell::OnceCell<crate::model::Query<'a>>>,
    /// Models with objects merged into one at another place.
    placed_elsewhere: Vec<usize>,
    /// One geometry function per model, made when first needed.
    shapers: Vec<Option<Shaper<'a>>>,
    /// Elements by class and cell of the centre of their bounds.
    sizes: SizeIndex,
    /// `GlobalId`s written: value → (id in the result, category).
    guids: HashMap<u128, (u64, Category)>,
    /// Spatial elements by (class, name, parent in the result).
    spatial: SpatialIndex,
    /// Elements by class and name, with their place in metres.
    places: PlaceIndex,
    /// Objects receiving data from others, by id in the result.
    objects: HashMap<u64, ObjectState>,
    /// The base project and its contexts (type → id) and sub-contexts
    /// ((parent, identifier, view) → id), as ids of the result.
    project: Option<u64>,
    contexts: HashMap<String, u64>,
    subcontexts: HashMap<(u64, String, String), u64>,
    /// World coordinate system and precision of the base contexts.
    base_wcs: Option<(Value, Value)>,
    base_angle: f64,
    /// Metres per length unit of the base model.
    base_length: f64,
    /// The georeferencing of the base model (map conversion), if any.
    base_map: Option<[f64; 12]>,
    /// Applications written: identifier, (full name, version), id.
    applications: Vec<(String, (String, String), u64)>,
    /// Types whose own property sets were read.
    typed: HashSet<u64>,
    /// Instances made here (a property set of its own for an object that
    /// shared one), written after the models.
    news: Vec<(u64, String, Vec<Value>)>,
    next_new: u64,
    /// Spatial elements of the result by class and parent.
    spatial_children: HashMap<(String, u64), Vec<u64>>,
    written: u64,
}

const SINGLE: &[(&str, &str)] = &[
    ("IFCRELCONTAINEDINSPATIALSTRUCTURE", "RELATEDELEMENTS"),
    ("IFCRELAGGREGATES", "RELATEDOBJECTS"),
    ("IFCRELNESTS", "RELATEDOBJECTS"),
    ("IFCRELDEFINESBYTYPE", "RELATEDOBJECTS"),
    ("IFCRELASSOCIATESMATERIAL", "RELATEDOBJECTS"),
    ("IFCRELFILLSELEMENT", "RELATEDBUILDINGELEMENT"),
    ("IFCRELVOIDSELEMENT", "RELATEDOPENINGELEMENT"),
    ("IFCRELPROJECTSELEMENT", "RELATEDFEATUREELEMENT"),
    ("IFCRELCOVERSSPACES", "RELATEDCOVERINGS"),
    ("IFCRELCOVERSBLDGELEMENTS", "RELATEDCOVERINGS"),
];

impl<'a> Federation<'a> {
    fn new(models: &'a [&'a Model], ir: &'a SchemaIr, options: &'a FederateOptions) -> Self {
        let report = FederationReport {
            schema: ir.name.clone(),
            spatial: options.spatial.as_str(),
            elements: options.elements.as_str(),
            tolerance: options.tolerance,
            files: (0..models.len())
                .map(|k| FederatedFile {
                    name: name_of(options, k),
                    schema: models[k].schema().name.clone(),
                    instances: models[k].len() as u64,
                    ..FederatedFile::default()
                })
                .collect(),
            ..FederationReport::default()
        };
        Federation {
            models,
            ir,
            options,
            plans: Vec::new(),
            report,
            layouts: HashMap::new(),
            queries: models.iter().map(|_| std::cell::OnceCell::new()).collect(),
            shapers: models.iter().map(|_| None).collect(),
            placed_elsewhere: Vec::new(),
            sizes: HashMap::new(),
            guids: HashMap::new(),
            spatial: HashMap::new(),
            places: HashMap::new(),
            objects: HashMap::new(),
            project: None,
            contexts: HashMap::new(),
            subcontexts: HashMap::new(),
            base_wcs: None,
            base_angle: 1.0,
            base_length: 1.0,
            base_map: None,
            applications: Vec::new(),
            typed: HashSet::new(),
            news: Vec::new(),
            next_new: 0,
            spatial_children: HashMap::new(),
            written: 0,
        }
    }

    fn progress(&self, stage: &str, done: u64, total: u64, k: usize) {
        if let Some(p) = &self.options.progress {
            p(stage, done, total, &name_of(self.options, k));
        }
    }

    fn names(&mut self, entity: &str) -> Rc<Vec<String>> {
        if let Some(n) = self.layouts.get(entity) {
            return Rc::clone(n);
        }
        let names: Vec<String> = self
            .ir
            .entity_by_name(entity)
            .map(|e| e.layout.iter().map(|s| s.name.clone()).collect())
            .unwrap_or_default();
        let names = Rc::new(names);
        self.layouts
            .insert(entity.to_ascii_uppercase(), Rc::clone(&names));
        names
    }

    fn obj(&mut self, k: usize, id: u64) -> Option<Obj> {
        let inst = self.models[k].instance(id).ok()?;
        let InstanceBody::Simple(r) = inst.body else {
            return None;
        };
        let entity = r.name.to_ascii_uppercase();
        let names = self.names(&entity);
        Some(Obj {
            entity,
            names,
            params: r.params,
        })
    }

    fn kind(&self, k: usize, id: u64, entity: &str) -> bool {
        self.models[k].is_kind_of(id, entity).unwrap_or(false)
    }

    fn instances_of(&self, k: usize, entity: &str) -> Vec<u64> {
        self.models[k]
            .instances_of(entity, true)
            .unwrap_or_default()
    }

    fn used_in(&self, k: usize, id: u64) -> Vec<u64> {
        self.queries[k]
            .get_or_init(|| self.models[k].query())
            .used_in(id, "")
            .unwrap_or_default()
    }

    /// The size of product `id` of model `k`, from the geometry function.
    fn size(&mut self, k: usize, id: u64) -> Option<ShapeSize> {
        if self.shapers[k].is_none() {
            let make = self.options.shapes.as_ref()?;
            self.shapers[k] = Some(make(self.models[k]));
        }
        let mut z = (self.shapers[k].as_mut()?)(id)?;
        if let Some(g) = self.plans[k].geo {
            // The bounds of the corners in the base's coordinates.
            let mut lo = [f64::INFINITY; 3];
            let mut hi = [f64::NEG_INFINITY; 3];
            for c in 0..8 {
                let p = [
                    if c & 1 == 0 { z.lo[0] } else { z.hi[0] },
                    if c & 2 == 0 { z.lo[1] } else { z.hi[1] },
                    if c & 4 == 0 { z.lo[2] } else { z.hi[2] },
                ];
                let q = apply(&g, &p);
                for i in 0..3 {
                    lo[i] = lo[i].min(q[i]);
                    hi[i] = hi[i].max(q[i]);
                }
            }
            z.lo = lo;
            z.hi = hi;
        }
        let ok =
            z.lo.iter().chain(&z.hi).all(|v| v.is_finite()) && (0..3).all(|i| z.lo[i] <= z.hi[i]);
        ok.then_some(z)
    }

    /// The cell of the centre of a size: cells as large as the tolerance,
    /// so that two centres within it are in neighbouring cells.
    fn cell(&self, z: &ShapeSize) -> [i64; 3] {
        let c = self.options.tolerance.max(1e-3);
        [0, 1, 2].map(|i| ((z.lo[i] + z.hi[i]) / 2.0 / c).floor() as i64)
    }

    /// An element of an earlier model of class `entity` with the same
    /// bounds (each face within the tolerance) and volume (within 2 %).
    fn same_size(&self, k: usize, entity: &str, z: &ShapeSize) -> Option<u64> {
        let tol = self.options.tolerance;
        let offset = self.plans[k].offset;
        let cell = self.cell(z);
        let key = |d: [i64; 3]| {
            (
                entity.to_string(),
                [cell[0] + d[0], cell[1] + d[1], cell[2] + d[2]],
            )
        };
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let Some(list) = self.sizes.get(&key([dx, dy, dz])) else {
                        continue;
                    };
                    for (gid, q) in list {
                        if *gid >= offset {
                            continue;
                        }
                        let bounds = (0..3).all(|i| {
                            (z.lo[i] - q.lo[i]).abs() <= tol && (z.hi[i] - q.hi[i]).abs() <= tol
                        });
                        let volume = (z.volume - q.volume).abs()
                            <= 0.02 * z.volume.abs().max(q.volume.abs()) + 1e-9;
                        if bounds && volume {
                            return Some(*gid);
                        }
                    }
                }
            }
        }
        None
    }

    fn example(&mut self, pair: MergedPair) {
        if self.report.examples.len() < self.options.examples {
            self.report.examples.push(pair);
        }
    }

    fn warn(&mut self, w: String) {
        if self.report.warnings.len() < 100 && !self.report.warnings.contains(&w) {
            self.report.warnings.push(w);
        }
    }

    /// A point of model `k` in metres, in the base's coordinates.
    fn to_base(&self, p: [f64; 3], k: usize) -> [f64; 3] {
        match &self.plans[k].geo {
            Some(g) => apply(g, &p),
            None => p,
        }
    }

    // --- Units -------------------------------------------------------------

    /// Metres per length unit and radians per plane angle unit of model `k`.
    fn units(&mut self, k: usize) -> (f64, f64) {
        let mut length = 1.0;
        let mut angle = 1.0;
        let Some(project) = self.instances_of(k, "IfcProject").first().copied() else {
            return (length, angle);
        };
        let Some(p) = self.obj(k, project) else {
            return (length, angle);
        };
        let Some(ua) = p.reference("UnitsInContext").and_then(|u| self.obj(k, u)) else {
            return (length, angle);
        };
        for u in all_refs(ua.get("Units")) {
            let Some(o) = self.obj(k, u) else { continue };
            match o.text("UnitType").as_deref() {
                Some("LENGTHUNIT") => length = self.unit_factor(k, u, 0),
                Some("PLANEANGLEUNIT") => angle = self.unit_factor(k, u, 0),
                _ => {}
            }
        }
        (length, angle)
    }

    /// The SI value of one unit `u` (a named unit).
    fn unit_factor(&mut self, k: usize, u: u64, depth: u32) -> f64 {
        if depth > 4 {
            return 1.0;
        }
        let Some(o) = self.obj(k, u) else { return 1.0 };
        if o.entity == "IFCSIUNIT" {
            return match o.text("Prefix").as_deref() {
                Some("EXA") => 1e18,
                Some("PETA") => 1e15,
                Some("TERA") => 1e12,
                Some("GIGA") => 1e9,
                Some("MEGA") => 1e6,
                Some("KILO") => 1e3,
                Some("HECTO") => 1e2,
                Some("DECA") => 1e1,
                Some("DECI") => 1e-1,
                Some("CENTI") => 1e-2,
                Some("MILLI") => 1e-3,
                Some("MICRO") => 1e-6,
                Some("NANO") => 1e-9,
                Some("PICO") => 1e-12,
                _ => 1.0,
            };
        }
        if let Some(m) = o.reference("ConversionFactor").and_then(|c| self.obj(k, c)) {
            let value = number(m.get("ValueComponent")).unwrap_or(1.0);
            let inner = m
                .reference("UnitComponent")
                .map_or(1.0, |c| self.unit_factor(k, c, depth + 1));
            return value * inner;
        }
        1.0
    }

    // --- Analysis ------------------------------------------------------------

    fn analyse(&mut self) -> Result<(), ModelError> {
        if self.options.elements == ElementMerge::Shape && self.options.shapes.is_none() {
            self.warn(
                "elements by shape need the geometry engine, which was not given: matched by name and place only"
                    .into(),
            );
        }
        // Ids of each model in the result, then of the instances made here.
        let mut offset = 0u64;
        for k in 0..self.models.len() {
            let max = self.models[k].ids().max().unwrap_or(0);
            self.plans.push(Plan {
                offset,
                ..Plan::default()
            });
            self.report.files[k].id_offset = offset;
            offset = offset.checked_add(max).ok_or_else(|| {
                ModelError::Value("the federated model has too many instances".into())
            })?;
        }
        self.next_new = offset + 1;
        let mut base_length = 1.0;
        for k in 0..self.models.len() {
            self.progress("matching", k as u64, self.models.len() as u64, k);
            let (length, angle) = self.units(k);
            if k == 0 {
                base_length = length;
                self.base_length = length;
                self.base_angle = angle;
            } else if (angle - self.base_angle).abs() > 1e-9 * self.base_angle.abs().max(1.0) {
                self.warn(format!(
                    "{} measures plane angles in another unit than the base model: its angles are kept as they are",
                    name_of(self.options, k)
                ));
            }
            let scale = if base_length > 0.0 {
                length / base_length
            } else {
                1.0
            };
            let scale = if (scale - 1.0).abs() < 1e-12 {
                1.0
            } else {
                scale
            };
            self.plans[k].scale = scale;
            {
                let f = &mut self.report.files[k];
                f.length_unit = length;
                f.converted = scale != 1.0;
            }
            if k == 0 {
                self.base(k);
            } else {
                self.project_and_contexts(k);
            }
            let pairs = self.roots(k, length);
            self.progress("merging data", k as u64, self.models.len() as u64, k);
            for (d, e, cat) in pairs {
                self.merge_relations(k, d, e, cat);
            }
            self.applications(k);
            if k > 0 {
                self.sweep(k);
            }
            self.other_roots(k);
            if k > 0 {
                self.georeference(k);
            }
        }
        Ok(())
    }

    /// The project and contexts of the base model.
    fn base(&mut self, k: usize) {
        let Some(project) = self.instances_of(k, "IfcProject").first().copied() else {
            return;
        };
        self.project = Some(project);
        let Some(p) = self.obj(k, project) else {
            return;
        };
        for c in all_refs(p.get("RepresentationContexts")) {
            let Some(o) = self.obj(k, c) else { continue };
            let t = o
                .text("ContextType")
                .unwrap_or_default()
                .to_ascii_uppercase();
            if self.base_map.is_none() {
                self.base_map = self.map_conversion(k, c);
            }
            self.contexts.entry(t).or_insert(c);
            if self.base_wcs.is_none() && o.entity == "IFCGEOMETRICREPRESENTATIONCONTEXT" {
                self.base_wcs = Some((
                    o.get("WorldCoordinateSystem").clone(),
                    o.get("Precision").clone(),
                ));
            }
        }
        for s in self.instances_of(k, "IfcGeometricRepresentationSubContext") {
            let Some(o) = self.obj(k, s) else { continue };
            let Some(parent) = o.reference("ParentContext") else {
                continue;
            };
            let key = (
                parent,
                o.text("ContextIdentifier")
                    .unwrap_or_default()
                    .to_ascii_uppercase(),
                o.text("TargetView").unwrap_or_default(),
            );
            self.subcontexts.entry(key).or_insert(s);
        }
    }

    /// The project of model `k` is the base project; its contexts are the
    /// base's of the same type, or are added to the base project.
    fn project_and_contexts(&mut self, k: usize) {
        let Some(project) = self.instances_of(k, "IfcProject").first().copied() else {
            return;
        };
        let Some(base) = self.project else { return };
        for other in self.instances_of(k, "IfcProject") {
            self.plans[k].redirect.insert(other, base);
            self.plans[k].drop.insert(other);
        }
        let Some(p) = self.obj(k, project) else {
            return;
        };
        let mut matched: HashMap<u64, u64> = HashMap::new();
        for c in all_refs(p.get("RepresentationContexts")) {
            let Some(o) = self.obj(k, c) else { continue };
            if o.entity == "IFCGEOMETRICREPRESENTATIONSUBCONTEXT" {
                continue;
            }
            let t = o
                .text("ContextType")
                .unwrap_or_default()
                .to_ascii_uppercase();
            if let Some(&b) = self.contexts.get(&t) {
                matched.insert(c, b);
                self.plans[k].redirect.insert(c, b);
                self.plans[k].drop.insert(c);
                self.report.files[k].contexts_merged += 1;
                // Its map conversion: the base context has its own. A
                // model georeferenced otherwise is brought into the base's
                // coordinates through the two conversions.
                let own = self.map_conversion(k, c);
                for r in self.used_in(k, c) {
                    if self.kind(k, r, "IfcCoordinateOperation") {
                        self.plans[k].drop.insert(r);
                    }
                }
                if self.plans[k].geo.is_none() {
                    match (self.base_map, own) {
                        (Some(b), Some(m)) => {
                            let t = compose(&invert_similar(&b), &m);
                            if !same_place(&t, &IDENTITY) {
                                let s = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt();
                                if (s - 1.0).abs() > 1e-6 {
                                    self.warn(format!(
                                        "{}: its map conversion scales its coordinates by {s} relative to the base's: they are placed by the conversions, not scaled",
                                        name_of(self.options, k)
                                    ));
                                }
                                self.plans[k].geo = Some(orthonormal(&t));
                                self.report.files[k].georeferenced = true;
                                self.warn(format!(
                                    "{}: georeferenced otherwise than the base model: brought into the base's coordinates through the two map conversions",
                                    name_of(self.options, k)
                                ));
                            }
                        }
                        (None, Some(_)) | (Some(_), None) => self.warn(format!(
                            "{}: georeferenced and the base model not, or the other way round: its coordinates are taken as the base's",
                            name_of(self.options, k)
                        )),
                        (None, None) => {}
                    }
                }
            } else {
                // Its coordinate system and precision are the base's: the
                // contexts of a project share them.
                if let Some((wcs, precision)) = self.base_wcs.clone() {
                    let set = self.plans[k].set.entry(c).or_default();
                    set.push(("WorldCoordinateSystem".into(), wcs));
                    set.push(("Precision".into(), precision));
                }
                let gid = self.plans[k].global(c);
                self.plans[0]
                    .add
                    .entry(base)
                    .or_default()
                    .push(("RepresentationContexts".into(), gid));
                self.report.files[k].contexts_added += 1;
            }
        }
        for s in self.instances_of(k, "IfcGeometricRepresentationSubContext") {
            let Some(o) = self.obj(k, s) else { continue };
            let Some(parent) = o.reference("ParentContext") else {
                continue;
            };
            let Some(&bp) = matched.get(&parent) else {
                continue;
            };
            let key = (
                bp,
                o.text("ContextIdentifier")
                    .unwrap_or_default()
                    .to_ascii_uppercase(),
                o.text("TargetView").unwrap_or_default(),
            );
            if let Some(&b) = self.subcontexts.get(&key) {
                self.plans[k].redirect.insert(s, b);
                self.plans[k].drop.insert(s);
                self.report.files[k].contexts_merged += 1;
            }
        }
    }

    /// The map conversion of context `c` of model `k`: from project
    /// coordinates to map coordinates, both in metres (the map unit is the
    /// CRS's, else the project's length unit).
    fn map_conversion(&mut self, k: usize, c: u64) -> Option<[f64; 12]> {
        let (length, _) = self.units(k);
        let op = self
            .used_in(k, c)
            .into_iter()
            .find(|&r| self.kind(k, r, "IfcMapConversion"))?;
        let o = self.obj(k, op)?;
        let n = |name: &str| number(o.get(name));
        let map = o
            .reference("TargetCRS")
            .and_then(|crs| self.obj(k, crs))
            .and_then(|crs| crs.reference("MapUnit"))
            .map_or(length, |u| self.unit_factor(k, u, 0));
        let scale = n("Scale").filter(|s| *s > 0.0).unwrap_or(1.0);
        let (a, b) = (
            n("XAxisAbscissa").unwrap_or(1.0),
            n("XAxisOrdinate").unwrap_or(0.0),
        );
        let r = (a * a + b * b).sqrt();
        let (a, b) = if r > 0.0 && r.is_finite() {
            (a / r, b / r)
        } else {
            (1.0, 0.0)
        };
        let f = map * scale / length;
        let m = [
            f * a,
            f * b,
            0.0,
            -f * b,
            f * a,
            0.0,
            0.0,
            0.0,
            f,
            n("Eastings").unwrap_or(0.0) * map,
            n("Northings").unwrap_or(0.0) * map,
            n("OrthogonalHeight").unwrap_or(0.0) * map,
        ];
        m.iter().all(|v| v.is_finite()).then_some(m)
    }

    /// Gives the absolute placements of model `k` its georeferencing
    /// transformation (to the base's coordinates), each in a new placement.
    fn georeference(&mut self, k: usize) {
        let Some(geo) = self.plans[k].geo else { return };
        let mut g = geo;
        for v in &mut g[9..] {
            *v /= self.base_length;
        }
        let scale = self.plans[k].scale;
        for p in self.instances_of(k, "IfcLocalPlacement") {
            if self.plans[k].drop.contains(&p) || self.plans[k].set.contains_key(&p) {
                continue;
            }
            let Some(o) = self.obj(k, p) else { continue };
            if o.reference("PlacementRelTo").is_some() {
                continue;
            }
            let mut local = o
                .reference("RelativePlacement")
                .and_then(|a| self.axis(k, a))
                .unwrap_or(IDENTITY);
            for v in &mut local[9..] {
                *v *= scale;
            }
            let m = compose(&g, &local);
            let placement = self.new_axis(&m);
            self.plans[k]
                .set
                .entry(p)
                .or_default()
                .push(("RelativePlacement".into(), Value::Ref(placement)));
            self.release(k, p, o.reference("RelativePlacement"));
        }
        if !self.instances_of(k, "IfcLinearPlacement").is_empty() {
            self.warn(format!(
                "{}: its linear placements follow their alignment curves, which are not moved to the base's coordinates",
                name_of(self.options, k)
            ));
        }
    }

    /// The axis placement `a` that placement `p` of model `k` no longer
    /// uses (it was given a new one), with its point and directions, left
    /// out when nothing else uses them: a resource nothing roots breaks
    /// buildingSMART rule IFC106.
    fn release(&mut self, k: usize, p: u64, a: Option<u64>) {
        let mut todo: Vec<(u64, u64)> = a.into_iter().map(|a| (a, p)).collect();
        while let Some((x, user)) = todo.pop() {
            if self.plans[k].drop.contains(&x) || self.plans[k].set.contains_key(&x) {
                continue;
            }
            let users = self.used_in(k, x);
            // Users given a new placement in its place let it go too.
            let gone = |f: &Self, u: &u64| {
                *u == user
                    || f.plans[k].drop.contains(u)
                    || f.plans[k]
                        .set
                        .get(u)
                        .is_some_and(|v| v.iter().any(|(n, _)| n == "RelativePlacement"))
            };
            if !users.iter().all(|u| gone(self, u)) {
                continue;
            }
            self.plans[k].drop.insert(x);
            if let Some(o) = self.obj(k, x) {
                for name in ["Location", "Axis", "RefDirection"] {
                    if let Some(c) = o.reference(name) {
                        todo.push((c, x));
                    }
                }
            }
        }
    }

    /// A new `IfcAxis2Placement3D` for transformation `m`.
    fn new_axis(&mut self, m: &[f64; 12]) -> u64 {
        let reals = |v: &[f64]| Value::List(v.iter().map(|x| Value::Real(*x)).collect());
        let point = self.next_new;
        let axis = point + 1;
        let x = point + 2;
        let placement = point + 3;
        self.next_new += 4;
        self.news
            .push((point, "IFCCARTESIANPOINT".into(), vec![reals(&m[9..12])]));
        self.news
            .push((axis, "IFCDIRECTION".into(), vec![reals(&m[6..9])]));
        self.news
            .push((x, "IFCDIRECTION".into(), vec![reals(&m[0..3])]));
        self.news.push((
            placement,
            "IFCAXIS2PLACEMENT3D".into(),
            vec![Value::Ref(point), Value::Ref(axis), Value::Ref(x)],
        ));
        placement
    }

    /// Matches the objects of model `k` with those already written: the
    /// pairs (left out, kept in the result, category).
    fn roots(&mut self, k: usize, length: f64) -> Vec<(u64, u64, Category)> {
        let mut pairs = Vec::new();
        // Spatial elements, parents first.
        let mut parent: HashMap<u64, u64> = HashMap::new();
        for r in self.instances_of(k, "IfcRelAggregates") {
            let Some(o) = self.obj(k, r) else { continue };
            let Some(p) = o.reference("RelatingObject") else {
                continue;
            };
            for c in all_refs(o.get("RelatedObjects")) {
                parent.entry(c).or_insert(p);
            }
        }
        let mut spatial: Vec<u64> = self.instances_of(k, "IfcSpatialStructureElement");
        for e in self.instances_of(k, "IfcSpatialElement") {
            if !spatial.contains(&e) {
                spatial.push(e);
            }
        }
        let depth = |id: u64| {
            let mut d = 0;
            let mut x = id;
            while let Some(&p) = parent.get(&x) {
                d += 1;
                x = p;
                if d > 64 {
                    break;
                }
            }
            d
        };
        spatial.sort_by_key(|&s| (depth(s), s));
        let spatial_set: HashSet<u64> = spatial.iter().copied().collect();
        let mut siblings: HashMap<(String, u64), usize> = HashMap::new();
        for &s in &spatial {
            if let Ok(e) = self.models[k].entity_name(s) {
                *siblings
                    .entry((e.to_ascii_uppercase(), parent.get(&s).copied().unwrap_or(0)))
                    .or_default() += 1;
            }
        }
        for s in spatial {
            let Some(o) = self.obj(k, s) else { continue };
            let guid = o.text("GlobalId").unwrap_or_default();
            let g = guid_value(&guid);
            let name = o.text("Name").unwrap_or_default();
            let elevation = number(o.get("Elevation")).map(|e| e * length);
            let parent_gid = parent.get(&s).map_or(0, |&p| self.plans[k].global(p));
            let key = (o.entity.clone(), name.clone(), parent_gid);
            let mut target = None;
            if k > 0 && self.options.spatial != SpatialMerge::Separate {
                if let Some(&(gid, Category::Spatial)) = self.guids.get(&g) {
                    target = Some((gid, "GlobalId"));
                }
                if target.is_none()
                    && self.options.spatial == SpatialMerge::Name
                    && !name.is_empty()
                {
                    let tol = self.options.tolerance;
                    if let Some(c) = self.spatial.get(&key) {
                        target = c
                            .iter()
                            .find(|(_, e)| match (e, elevation) {
                                (Some(a), Some(b)) => (a - b).abs() <= tol,
                                _ => true,
                            })
                            .map(|&(gid, _)| (gid, "name"));
                    }
                }
            }
            // The only one of its class under the same parent on both sides
            // (one site, one building) is the same, whatever its name.
            if target.is_none()
                && k > 0
                && self.options.spatial == SpatialMerge::Name
                && o.entity != "IFCSPACE"
                && siblings.get(&(o.entity.clone(), parent.get(&s).copied().unwrap_or(0)))
                    == Some(&1)
                && let Some(c) = self.spatial_children.get(&(o.entity.clone(), parent_gid))
                && c.len() == 1
            {
                target = Some((c[0], "only one"));
            }
            match target {
                Some((gid, by)) => {
                    self.merge(k, s, gid, Category::Spatial, &o, by);
                    pairs.push((s, gid, Category::Spatial));
                }
                None => {
                    let gid = self.plans[k].global(s);
                    self.keep_guid(k, s, g, &guid, Category::Spatial);
                    self.spatial.entry(key).or_default().push((gid, elevation));
                    self.spatial_children
                        .entry((o.entity.clone(), parent_gid))
                        .or_default()
                        .push(gid);
                }
            }
        }
        // Elements and types.
        let mut placements: HashMap<u64, Option<[f64; 12]>> = HashMap::new();
        let products = self.instances_of(k, "IfcProduct");
        let total = products.len() as u64;
        for (n, e) in products.into_iter().enumerate() {
            if n & 0x3ff == 0 {
                self.progress("matching elements", n as u64, total, k);
            }
            if spatial_set.contains(&e) || self.plans[k].drop.contains(&e) {
                continue;
            }
            let Some(o) = self.obj(k, e) else { continue };
            if o.entity == "IFCPROJECT" {
                continue;
            }
            let guid = o.text("GlobalId").unwrap_or_default();
            let g = guid_value(&guid);
            let mut target = None;
            if k > 0
                && self.options.elements != ElementMerge::Keep
                && let Some(&(gid, Category::Element)) = self.guids.get(&g)
            {
                target = Some((gid, "GlobalId"));
            }
            let mut place = None;
            if matches!(
                self.options.elements,
                ElementMerge::Position | ElementMerge::Shape
            ) {
                place = o
                    .reference("ObjectPlacement")
                    .and_then(|p| self.placement(k, p, &mut placements, 0))
                    .map(|m| self.to_base([m[9] * length, m[10] * length, m[11] * length], k));
                let name = o.text("Name").unwrap_or_default();
                if target.is_none()
                    && k > 0
                    && let Some(p) = place
                    && !name.is_empty()
                {
                    let tol = self.options.tolerance;
                    let offset = self.plans[k].offset;
                    if let Some(c) = self.places.get(&(o.entity.clone(), name)) {
                        target = c
                            .iter()
                            .find(|(gid, q)| *gid < offset && dist(&p, q) <= tol)
                            .map(|&(gid, _)| (gid, "position"));
                    }
                }
            }
            // The same class with the same geometry, whatever its name.
            let mut size = None;
            if self.options.elements == ElementMerge::Shape
                && target.is_none()
                && o.reference("Representation").is_some()
            {
                size = self.size(k, e);
                if k > 0
                    && let Some(z) = size
                {
                    target = self.same_size(k, &o.entity, &z).map(|gid| (gid, "shape"));
                }
            }
            match target {
                Some((gid, by)) => {
                    self.merge(k, e, gid, Category::Element, &o, by);
                    pairs.push((e, gid, Category::Element));
                }
                None => {
                    let gid = self.plans[k].global(e);
                    self.keep_guid(k, e, g, &guid, Category::Element);
                    if let Some(z) = size {
                        let cell = self.cell(&z);
                        self.sizes
                            .entry((o.entity.clone(), cell))
                            .or_default()
                            .push((gid, z));
                    }
                    if let Some(p) = place {
                        let name = o.text("Name").unwrap_or_default();
                        if !name.is_empty() {
                            self.places
                                .entry((o.entity.clone(), name))
                                .or_default()
                                .push((gid, p));
                        }
                    }
                }
            }
        }
        for t in self.instances_of(k, "IfcTypeObject") {
            let Some(o) = self.obj(k, t) else { continue };
            let guid = o.text("GlobalId").unwrap_or_default();
            let g = guid_value(&guid);
            if k > 0
                && self.options.elements != ElementMerge::Keep
                && let Some(&(gid, Category::Type)) = self.guids.get(&g)
            {
                self.merge(k, t, gid, Category::Type, &o, "GlobalId");
                pairs.push((t, gid, Category::Type));
            } else {
                self.keep_guid(k, t, g, &guid, Category::Type);
            }
        }
        pairs
    }

    /// Every other object with a `GlobalId` in model `k`: a new one when
    /// that value is already written.
    fn other_roots(&mut self, k: usize) {
        let roots = self.instances_of(k, "IfcRoot");
        for r in roots {
            if self.plans[k].drop.contains(&r) || self.plans[k].guid.contains_key(&r) {
                continue;
            }
            if self.kind(k, r, "IfcProject") && k > 0 {
                continue;
            }
            let Ok(Value::String(guid)) = self.models[k].get(r, "GlobalId") else {
                continue;
            };
            let g = guid_value(&guid);
            match self.guids.get(&g) {
                Some(&(gid, _)) if gid == self.plans[k].global(r) => {}
                Some(_) => self.renew(k, r, &guid),
                None => {
                    let gid = self.plans[k].global(r);
                    let cat = if self.kind(k, r, "IfcProject") {
                        Category::Project
                    } else {
                        Category::Other
                    };
                    self.guids.insert(g, (gid, cat));
                }
            }
        }
    }

    /// Applications are unique by identifier: one written per identifier.
    fn applications(&mut self, k: usize) {
        for a in self.instances_of(k, "IfcApplication") {
            let Some(o) = self.obj(k, a) else { continue };
            let key = o.text("ApplicationIdentifier").unwrap_or_default();
            let full = (
                o.text("ApplicationFullName").unwrap_or_default(),
                o.text("Version").unwrap_or_default(),
            );
            let found = self
                .applications
                .iter()
                .find(|(i, f, _)| *i == key || *f == full)
                .map(|&(_, _, g)| g);
            match found {
                Some(g) => {
                    self.plans[k].redirect.insert(a, g);
                    self.plans[k].drop.insert(a);
                }
                None => {
                    let g = self.plans[k].global(a);
                    self.applications.push((key, full, g));
                }
            }
        }
    }

    /// Instances of model `k` used only by instances left out are left
    /// out too (the geometry and placement of an element merged into
    /// another, the units of its project...), except what is added to an
    /// instance kept.
    fn sweep(&mut self, k: usize) {
        let mut kept: HashSet<u64> = self
            .plans
            .iter()
            .flat_map(|p| p.add.values().flatten().map(|(_, g)| *g))
            .collect();
        for (_, _, params) in &self.news {
            for v in params {
                kept.extend(all_refs(v));
            }
        }
        let mut todo: Vec<u64> = self.plans[k].drop.iter().copied().collect();
        todo.sort_unstable();
        while let Some(d) = todo.pop() {
            let Ok(inst) = self.models[k].instance(d) else {
                continue;
            };
            let mut out = Vec::new();
            for r in inst.body.records() {
                for v in &r.params {
                    refs(v, &mut out, 0);
                }
            }
            out.sort_unstable();
            out.dedup();
            for x in out {
                let plan = &self.plans[k];
                if plan.drop.contains(&x)
                    || plan.redirect.contains_key(&x)
                    || kept.contains(&plan.global(x))
                {
                    continue;
                }
                let users = self.used_in(k, x);
                // Styles of the item and the layers it is in do not keep
                // it: they go with it.
                let mut styles = Vec::new();
                let mut layers = Vec::new();
                let mut keep = false;
                for &u in &users {
                    if self.plans[k].drop.contains(&u) {
                        continue;
                    }
                    if self.kind(k, u, "IfcStyledItem") {
                        styles.push(u);
                    } else if self.kind(k, u, "IfcPresentationLayerAssignment") {
                        layers.push(u);
                    } else {
                        keep = true;
                        break;
                    }
                }
                if !keep {
                    self.plans[k].drop.insert(x);
                    todo.push(x);
                    for u in styles {
                        if self.plans[k].drop.insert(u) {
                            todo.push(u);
                        }
                    }
                    for u in layers {
                        self.trim(k, u, "ASSIGNEDITEMS", x);
                    }
                }
            }
        }
    }

    fn keep_guid(&mut self, k: usize, id: u64, g: u128, guid: &str, cat: Category) {
        if self.guids.contains_key(&g) {
            self.renew(k, id, guid);
        } else {
            let gid = self.plans[k].global(id);
            self.guids.insert(g, (gid, cat));
        }
    }

    fn renew(&mut self, k: usize, id: u64, guid: &str) {
        let mut seed = guid_value(guid) ^ ((k as u128) << 96) ^ (id as u128);
        loop {
            let v = new_guid(seed);
            let s = compress_guid(v);
            if let std::collections::hash_map::Entry::Vacant(e) = self.guids.entry(v) {
                e.insert((self.plans[k].global(id), Category::Other));
                self.plans[k].guid.insert(id, s);
                self.report.files[k].global_ids_renewed += 1;
                return;
            }
            seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        }
    }

    fn merge(&mut self, k: usize, id: u64, gid: u64, cat: Category, o: &Obj, by: &'static str) {
        self.plans[k].redirect.insert(id, gid);
        self.plans[k].drop.insert(id);
        // Its placement is that of the object kept: what is placed
        // relative to it (openings, storeys, parts) is then placed
        // relative to the object kept, where it was: when the two are not
        // at the same place, that is given a placement of its own.
        if let Some(pd) = o.reference("ObjectPlacement")
            && let Some((j, e)) = self.locate(gid)
            && let Some(pe) = self.obj(j, e).and_then(|x| x.reference("ObjectPlacement"))
            && !self.plans[k].redirect.contains_key(&pd)
        {
            let products = self
                .used_in(k, pd)
                .into_iter()
                .filter(|&u| self.kind(k, u, "IfcProduct"))
                .count();
            if products <= 1 {
                let ge = self.plans[j].global(pe);
                let wd = self.world(k, pd);
                let we = self.world(j, pe);
                if let (Some(d), Some(e)) = (wd, we)
                    && !same_place(&d, &e)
                {
                    self.reparent(k, pd, ge, &d, &e);
                }
                self.plans[k].redirect.insert(pd, ge);
                self.plans[k].drop.insert(pd);
            }
        }
        let f = &mut self.report.files[k];
        let kind = match cat {
            Category::Spatial => {
                f.spatial_merged += 1;
                "spatial"
            }
            Category::Type => {
                f.types_merged += 1;
                "type"
            }
            _ => {
                f.elements_merged += 1;
                "element"
            }
        };
        let entity = self
            .ir
            .entity_by_name(&o.entity)
            .map_or(o.entity.clone(), |e| e.name.clone());
        self.example(MergedPair {
            kind,
            entity,
            name: o.text("Name").unwrap_or_default(),
            kept: gid,
            file: k,
            id,
            by,
        });
    }

    /// The model of an id of the result, and its id there.
    fn locate(&self, gid: u64) -> Option<(usize, u64)> {
        let k = self.plans.iter().rposition(|p| p.offset < gid)?;
        Some((k, gid - self.plans[k].offset))
    }

    /// The relationships of an object kept in the result, read once.
    fn object_state(&mut self, gid: u64) {
        if self.objects.contains_key(&gid) {
            return;
        }
        let mut state = ObjectState::default();
        if let Some((j, e)) = self.locate(gid) {
            for r in self.used_in(j, e) {
                if let Some((class, role, others, set)) = self.relation(j, r, e) {
                    if let Some((name, s)) = set {
                        state.sets.entry(name).or_insert(s);
                    }
                    state.relations.push((class, role, others, (j, r)));
                }
            }
        }
        self.objects.insert(gid, state);
    }

    /// Relationship `r` of model `k` as seen by object `id`: its class, the
    /// role of the object, the ids in the result on the other side, and
    /// the property set it gives, by name.
    #[allow(clippy::type_complexity)]
    fn relation(
        &mut self,
        k: usize,
        r: u64,
        id: u64,
    ) -> Option<(String, String, Vec<u64>, Option<(String, SetState)>)> {
        if !self.kind(k, r, "IfcRelationship") {
            return None;
        }
        let o = self.obj(k, r)?;
        let mut role = None;
        let mut others = Vec::new();
        for (n, v) in o.names.iter().zip(&o.params) {
            if n.eq_ignore_ascii_case("OwnerHistory") {
                continue;
            }
            let rs = all_refs(v);
            if rs.contains(&id) {
                role = Some(n.to_ascii_uppercase());
            } else if n.to_ascii_uppercase().starts_with("RELATING") {
                others.extend(rs.iter().map(|&x| self.plans[k].global(x)));
            }
        }
        let role = role?;
        others.sort_unstable();
        let mut set = None;
        if o.entity == "IFCRELDEFINESBYPROPERTIES"
            && role == "RELATEDOBJECTS"
            && let Some(p) = o.reference("RelatingPropertyDefinition")
        {
            set = self.set_state(k, p).map(|(name, mut s)| {
                s.exclusive = s.exclusive && all_refs(o.get("RelatedObjects")).len() == 1;
                s.rel = Some((k, r, id));
                (name, s)
            });
        }
        Some((o.entity, role, others, set))
    }

    /// A property or quantity set: its name and properties.
    fn set_state(&mut self, k: usize, p: u64) -> Option<(String, SetState)> {
        let o = self.obj(k, p)?;
        let slot = if o.names.iter().any(|n| n == "HasProperties") {
            "HasProperties"
        } else if o.names.iter().any(|n| n == "Quantities") {
            "Quantities"
        } else {
            return None;
        };
        let name = o.text("Name")?;
        let mut names = HashSet::new();
        for q in all_refs(o.get(slot)) {
            if let Ok(v) = self.models[k].get(q, "Name")
                && let Some(n) = text(&v)
            {
                names.insert(n);
            }
        }
        // Used by one relationship only (its objects are counted there).
        let users = self
            .used_in(k, p)
            .into_iter()
            .filter(|&u| self.kind(k, u, "IfcRelationship") || self.kind(k, u, "IfcTypeObject"))
            .count();
        Some((
            name,
            SetState {
                file: k,
                id: p,
                exclusive: users == 1,
                slot,
                names,
                rel: None,
                new: None,
            },
        ))
    }

    /// The relationships of `d` (left out of model `k`) given to `e` in
    /// the result, except what `e` already has.
    fn merge_relations(&mut self, k: usize, d: u64, e: u64, cat: Category) {
        self.object_state(e);
        if cat == Category::Type {
            self.merge_type_sets(k, d, e);
        }
        for r in self.used_in(k, d) {
            if self.plans[k].drop.contains(&r) {
                continue;
            }
            let Some((class, role, others, set)) = self.relation(k, r, d) else {
                continue;
            };
            if !role.starts_with("RELATED") {
                // The object is the relating one: what it relates joins
                // the object kept, in its relationship when it can have
                // only one (the occurrences of a type).
                let existing = self.objects.get(&e).and_then(|s| {
                    s.relations
                        .iter()
                        .find(|(c, ro, _, _)| *c == class && *ro == role)
                        .map(|x| x.3)
                });
                // One decomposition only: some entities allow only one
                // (IFC2x3 IfcRoof WR1, IfcStair WR1, ...), and two of the
                // same object say nothing more than one.
                if let Some((ej, er)) = existing
                    && (class == "IFCRELAGGREGATES" || self.relating_once(e, &class, &role))
                {
                    self.fold(k, r, ej, er);
                } else if let Some(st) = self.objects.get_mut(&e) {
                    st.relations.push((class, role, others, (k, r)));
                }
                continue;
            }
            let state = self.objects.get(&e);
            let has_class = state.is_some_and(|s| {
                s.relations
                    .iter()
                    .any(|(c, ro, _, _)| *c == class && *ro == role)
            });
            let duplicate = state.is_some_and(|s| {
                s.relations
                    .iter()
                    .any(|(c, ro, ot, _)| *c == class && *ro == role && *ot == others)
            });
            let single = SINGLE.iter().any(|(c, ro)| *c == class && *ro == role);
            let trim = if let Some((name, s2)) = set {
                self.merge_set(k, e, name, s2)
            } else {
                duplicate || (single && has_class)
            };
            if trim {
                self.trim(k, r, &role, d);
            } else if let Some(st) = self.objects.get_mut(&e) {
                st.relations.push((class, role, others, (k, r)));
            }
        }
    }

    /// Object `gid` of the result can be the `role` of one relationship of
    /// class `class` only (an inverse attribute of at most one).
    fn relating_once(&self, gid: u64, class: &str, role: &str) -> bool {
        let Some((j, e)) = self.locate(gid) else {
            return false;
        };
        let Ok(name) = self.models[j].entity_name(e) else {
            return false;
        };
        let (Some(ent), Some(rel)) = (self.ir.entity_by_name(&name), self.ir.entity_by_name(class))
        else {
            return false;
        };
        let mut todo = vec![ent.id];
        let mut seen = HashSet::new();
        while let Some(x) = todo.pop() {
            if !seen.insert(x) {
                continue;
            }
            let en = self.ir.entity(x);
            for inv in &en.inverse {
                if inv.for_attribute.eq_ignore_ascii_case(role)
                    && self.ir.is_subtype_of(rel.id, inv.entity.id)
                {
                    return inv
                        .aggregate
                        .as_ref()
                        .is_none_or(|a| matches!(a.upper, Bound::Fixed(1)));
                }
            }
            todo.extend(en.supertypes.iter().map(|s| s.id));
        }
        false
    }

    /// Relationship `r` of model `k` left out, what it relates going to
    /// relationship `er` of model `ej`.
    fn fold(&mut self, k: usize, r: u64, ej: usize, er: u64) {
        let Some(o) = self.obj(k, r) else { return };
        for (n, v) in o.names.iter().zip(&o.params) {
            if !n.to_ascii_uppercase().starts_with("RELATED") {
                continue;
            }
            let single = SINGLE
                .iter()
                .any(|(c, ro)| *c == o.entity && ro.eq_ignore_ascii_case(n));
            for x in all_refs(v) {
                let g = self.plans[k].global(x);
                // An object that can be in one such relationship only and
                // already is in another (typed in another model) stays
                // there.
                if single {
                    self.object_state(g);
                    let elsewhere = self.objects.get(&g).is_some_and(|s| {
                        s.relations.iter().any(|(c, ro, _, at)| {
                            *c == o.entity
                                && ro.eq_ignore_ascii_case(n)
                                && *at != (ej, er)
                                && *at != (k, r)
                                && !self.plans[at.0].drop.contains(&at.1)
                        })
                    });
                    if elsewhere {
                        continue;
                    }
                }
                self.plans[ej]
                    .add
                    .entry(er)
                    .or_default()
                    .push((n.clone(), g));
            }
        }
        self.plans[k].drop.insert(r);
        self.report.files[k].relations_dropped += 1;
    }

    /// The property sets of type `d` (left out of model `k`) given to type
    /// `e`: those it lacks, and the properties missing from those it has.
    fn merge_type_sets(&mut self, k: usize, d: u64, e: u64) {
        if !self.typed.contains(&e) {
            self.typed.insert(e);
            if let Some((j, t)) = self.locate(e)
                && let Some(o) = self.obj(j, t)
            {
                for p in all_refs(o.get("HasPropertySets")) {
                    if let Some((name, st)) = self.set_state(j, p)
                        && let Some(state) = self.objects.get_mut(&e)
                    {
                        state.sets.entry(name).or_insert(st);
                    }
                }
            }
        }
        let Some(o) = self.obj(k, d) else { return };
        for p in all_refs(o.get("HasPropertySets")) {
            let Some((name, s2)) = self.set_state(k, p) else {
                continue;
            };
            let new = !self
                .objects
                .get(&e)
                .is_some_and(|st| st.sets.contains_key(&name));
            self.merge_set(k, e, name, s2);
            if new && let Some((j, t)) = self.locate(e) {
                let g = self.plans[k].global(p);
                self.plans[j]
                    .add
                    .entry(t)
                    .or_default()
                    .push(("HasPropertySets".into(), g));
            }
        }
    }

    /// A property set of the object left out: true when the object kept
    /// has all of it already, or receives what it lacks in its own set.
    fn merge_set(&mut self, k: usize, e: u64, name: String, s2: SetState) -> bool {
        let Some(state) = self.objects.get_mut(&e) else {
            return false;
        };
        let s1 = match state.sets.entry(name.clone()) {
            std::collections::hash_map::Entry::Vacant(v) => {
                v.insert(SetState {
                    exclusive: false,
                    ..s2
                });
                self.report.files[k].sets_added += 1;
                return false;
            }
            std::collections::hash_map::Entry::Occupied(o) => o.into_mut(),
        };
        if s1.file == s2.file && s1.id == s2.id {
            return true;
        }
        let extra: Vec<u64> = {
            let m = self.models[k];
            let o = m.get(s2.id, s2.slot).unwrap_or(Value::Null);
            // The first of a name only: a set with two properties of one
            // name (which its schema may forbid) gives one.
            let mut seen = HashSet::new();
            all_refs(&o)
                .into_iter()
                .filter(|&q| {
                    m.get(q, "Name")
                        .ok()
                        .and_then(|v| text(&v))
                        .is_some_and(|n| !s1.names.contains(&n) && seen.insert(n))
                })
                .collect()
        };
        if extra.is_empty() {
            return true;
        }
        if s1.slot != s2.slot {
            return false;
        }
        for &q in &extra {
            if let Ok(v) = self.models[k].get(q, "Name")
                && let Some(n) = text(&v)
            {
                s1.names.insert(n);
            }
        }
        let gids: Vec<u64> = extra.iter().map(|&q| self.plans[k].global(q)).collect();
        let slot = s1.slot;
        if let Some(i) = s1.new {
            // A set made here: the properties go in its list.
            self.add_to_new(i, slot, &gids);
            self.report.files[k].properties_added += extra.len() as u64;
            return true;
        }
        if s1.exclusive {
            let (file, id) = (s1.file, s1.id);
            let adds = self.plans[file].add.entry(id).or_default();
            for g in gids {
                adds.push((slot.to_string(), g));
            }
            self.report.files[k].properties_added += extra.len() as u64;
            return true;
        }
        // Shared with other objects: the object gets a set of its own, a
        // copy with the properties of both, and leaves the shared one.
        if let Some((rf, r1, member)) = s1.rel {
            let (pf, pid) = (s1.file, s1.id);
            if let Some(i) = self.copy_set(pf, pid, rf, r1, e, slot, &gids) {
                if let Some(s1) = self
                    .objects
                    .get_mut(&e)
                    .and_then(|st| st.sets.get_mut(&name))
                {
                    s1.new = Some(i);
                    s1.exclusive = true;
                    s1.rel = None;
                }
                self.trim(rf, r1, "RELATEDOBJECTS", member);
                self.report.files[k].properties_added += extra.len() as u64;
                return true;
            }
        }
        self.warn(format!(
            "{}: some types have two sets named {name}, the first being shared by other types",
            name_of(self.options, k)
        ));
        false
    }

    /// A new `GlobalId`.
    fn fresh_guid(&mut self, seed: u128) -> String {
        let mut seed = seed;
        loop {
            let v = new_guid(seed);
            if let std::collections::hash_map::Entry::Vacant(e) = self.guids.entry(v) {
                e.insert((0, Category::Other));
                return compress_guid(v);
            }
            seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        }
    }

    /// An instance of model `k` copied as a new one of the result, its
    /// references made those of the result and a new `GlobalId`.
    fn copy_new(&mut self, k: usize, id: u64) -> Option<(u64, String, Vec<Value>)> {
        let o = self.obj(k, id)?;
        let mut params = o.params;
        for v in &mut params {
            remap(v, &self.plans[k], 0);
        }
        let gid = self.next_new;
        self.next_new += 1;
        if let Some(i) = o.names.iter().position(|n| n == "GlobalId")
            && let Some(v) = params.get_mut(i)
        {
            *v = Value::String(self.fresh_guid(((gid as u128) << 64) ^ 0x1F3D_5B79));
        }
        Some((gid, o.entity, params))
    }

    fn set_param(&mut self, entity: &str, params: &mut [Value], slot: &str, value: Value) {
        let names = self.names(entity);
        if let Some(i) = names.iter().position(|n| n.eq_ignore_ascii_case(slot))
            && let Some(v) = params.get_mut(i)
        {
            *v = value;
        }
    }

    /// Set `p` of model `pf`, given by relationship `r1` of model `rf`,
    /// copied for object `e` alone with properties `extra` added: a new set
    /// and a new relationship. Gives the index of the new set.
    #[allow(clippy::too_many_arguments)]
    fn copy_set(
        &mut self,
        pf: usize,
        p: u64,
        rf: usize,
        r1: u64,
        e: u64,
        slot: &str,
        extra: &[u64],
    ) -> Option<usize> {
        let (sgid, sentity, mut sparams) = self.copy_new(pf, p)?;
        let (rgid, rentity, mut rparams) = self.copy_new(rf, r1)?;
        let names = self.names(&sentity);
        if let Some(i) = names.iter().position(|n| n == slot)
            && let Some(Value::List(items)) = sparams.get_mut(i)
        {
            for &g in extra {
                if !items.contains(&Value::Ref(g)) {
                    items.push(Value::Ref(g));
                }
            }
        }
        self.set_param(
            &rentity,
            &mut rparams,
            "RelatedObjects",
            Value::List(vec![Value::Ref(e)]),
        );
        self.set_param(
            &rentity,
            &mut rparams,
            "RelatingPropertyDefinition",
            Value::Ref(sgid),
        );
        self.news.push((sgid, sentity, sparams));
        let i = self.news.len() - 1;
        self.news.push((rgid, rentity, rparams));
        Some(i)
    }

    fn add_to_new(&mut self, i: usize, slot: &str, gids: &[u64]) {
        let entity = self.news[i].1.clone();
        let names = self.names(&entity);
        if let Some(j) = names.iter().position(|n| n == slot)
            && let Some(Value::List(items)) = self.news[i].2.get_mut(j)
        {
            for &g in gids {
                if !items.contains(&Value::Ref(g)) {
                    items.push(Value::Ref(g));
                }
            }
        }
    }

    /// Takes `d` out of list attribute `role` of relationship `r`, which
    /// is left out when nothing remains in it.
    fn trim(&mut self, k: usize, r: u64, role: &str, d: u64) {
        self.report.files[k].relations_trimmed += 1;
        let left = match self.plans[k].left.get(&r) {
            Some(&n) => n,
            None => self.obj(k, r).map_or(1, |o| match o.get(role) {
                Value::List(items) => items.len(),
                _ => 1,
            }),
        };
        let left = left.saturating_sub(1);
        self.plans[k].left.insert(r, left);
        if left == 0 {
            self.plans[k].drop.insert(r);
            self.plans[k].remove.remove(&r);
            self.report.files[k].relations_dropped += 1;
            // A property set used by this relationship only goes with it.
            if let Some(o) = self.obj(k, r)
                && let Some(p) = o.reference("RelatingPropertyDefinition")
                && self
                    .used_in(k, p)
                    .into_iter()
                    .filter(|&u| u != r)
                    .all(|u| self.plans[k].drop.contains(&u))
            {
                self.plans[k].drop.insert(p);
            }
        } else {
            self.plans[k]
                .remove
                .entry(r)
                .or_default()
                .push((role.to_string(), d));
        }
    }

    /// The world transformation of placement `p` of model `k`: a 3×3
    /// matrix by columns then the translation.
    fn placement(
        &mut self,
        k: usize,
        p: u64,
        cache: &mut HashMap<u64, Option<[f64; 12]>>,
        depth: u32,
    ) -> Option<[f64; 12]> {
        if let Some(m) = cache.get(&p) {
            return *m;
        }
        if depth > 64 {
            return None;
        }
        let o = self.obj(k, p)?;
        let m = if o.entity == "IFCLOCALPLACEMENT" {
            let local = o
                .reference("RelativePlacement")
                .and_then(|a| self.axis(k, a))
                .unwrap_or(IDENTITY);
            match o.reference("PlacementRelTo") {
                Some(rel) => self
                    .placement(k, rel, cache, depth + 1)
                    .map(|parent| compose(&parent, &local)),
                None => Some(local),
            }
        } else {
            None
        };
        cache.insert(p, m);
        m
    }

    /// The placement `p` of model `k` in the coordinates of the model, in
    /// the base length unit.
    fn world(&mut self, k: usize, p: u64) -> Option<[f64; 12]> {
        let mut cache = HashMap::new();
        let mut m = self.placement(k, p, &mut cache, 0)?;
        let s = self.plans[k].scale;
        for v in &mut m[9..] {
            *v *= s;
        }
        if let Some(geo) = self.plans[k].geo {
            let mut g = geo;
            for v in &mut g[9..] {
                *v /= self.base_length;
            }
            m = compose(&g, &m);
        }
        m.iter().all(|v| v.is_finite()).then_some(m)
    }

    /// The placements of model `k` relative to `pd` (at `wd`) made relative
    /// to `ge`, of the result (at `we`), each where it was: a new
    /// relative placement for each.
    fn reparent(&mut self, k: usize, pd: u64, ge: u64, wd: &[f64; 12], we: &[f64; 12]) {
        let t = compose(&invert(we), wd);
        let scale = self.plans[k].scale;
        for c in self.used_in(k, pd) {
            let Some(o) = self.obj(k, c) else { continue };
            if o.entity != "IFCLOCALPLACEMENT" || o.reference("PlacementRelTo") != Some(pd) {
                continue;
            }
            let mut local = o
                .reference("RelativePlacement")
                .and_then(|a| self.axis(k, a))
                .unwrap_or(IDENTITY);
            for v in &mut local[9..] {
                *v *= scale;
            }
            let m = compose(&t, &local);
            let placement = self.new_axis(&m);
            let set = self.plans[k].set.entry(c).or_default();
            set.push(("PlacementRelTo".into(), Value::Ref(ge)));
            set.push(("RelativePlacement".into(), Value::Ref(placement)));
            self.release(k, c, o.reference("RelativePlacement"));
        }
        if !self.placed_elsewhere.contains(&k) {
            self.placed_elsewhere.push(k);
        }
    }

    fn axis(&mut self, k: usize, a: u64) -> Option<[f64; 12]> {
        let o = self.obj(k, a)?;
        let point = |f: &mut Self, r: Option<u64>| -> Option<Vec<f64>> {
            let p = f.obj(k, r?)?;
            let name = if p.names.iter().any(|n| n == "Coordinates") {
                "Coordinates"
            } else {
                "DirectionRatios"
            };
            match p.get(name) {
                Value::List(items) => Some(items.iter().filter_map(number).collect()),
                _ => None,
            }
        };
        let loc = point(self, o.reference("Location")).unwrap_or_default();
        let t = [
            loc.first().copied().unwrap_or(0.0),
            loc.get(1).copied().unwrap_or(0.0),
            loc.get(2).copied().unwrap_or(0.0),
        ];
        let z = point(self, o.reference("Axis"))
            .map(|v| [v[0], *v.get(1).unwrap_or(&0.0), *v.get(2).unwrap_or(&0.0)])
            .unwrap_or([0.0, 0.0, 1.0]);
        let xr = point(self, o.reference("RefDirection"))
            .map(|v| [v[0], *v.get(1).unwrap_or(&0.0), *v.get(2).unwrap_or(&0.0)])
            .unwrap_or([1.0, 0.0, 0.0]);
        let z = normalize(z).unwrap_or([0.0, 0.0, 1.0]);
        let d = dot(&xr, &z);
        let x = normalize([xr[0] - d * z[0], xr[1] - d * z[1], xr[2] - d * z[2]])
            .unwrap_or([1.0, 0.0, 0.0]);
        let y = cross(&z, &x);
        Some([
            x[0], x[1], x[2], y[0], y[1], y[2], z[0], z[1], z[2], t[0], t[1], t[2],
        ])
    }

    // --- Writing -------------------------------------------------------------

    fn write<W: Write>(&mut self, out: W) -> Result<W, ModelError> {
        let io = |e: io::Error| ModelError::Io(format!("writing the federated model: {e}"));
        let mut w = StepWriter::new(out);
        w.header(&self.models[0].header).map_err(io)?;
        w.begin_data(None, &[]).map_err(io)?;
        let mut conversions: HashMap<String, Rc<Vec<Option<Conv>>>> = HashMap::new();
        for k in 0..self.models.len() {
            let model = self.models[k];
            let plan = &self.plans[k];
            let total = model.len() as u64;
            let mut done = 0u64;
            let mut failure: Option<ModelError> = None;
            let progress = self.options.progress.clone();
            let detail = name_of(self.options, k);
            let mut dropped = 0u64;
            let mut written = 0u64;
            let ir = self.ir;
            model
                .for_each_raw_instance(&mut |pos, bytes| {
                    done += 1;
                    if done & 0x3fff == 0
                        && let Some(p) = &progress
                    {
                        p("writing", done, total, &detail);
                    }
                    let id = Population::id(model, pos);
                    if plan.drop.contains(&id) {
                        dropped += 1;
                        return true;
                    }
                    written += 1;
                    let r = (|| -> Result<(), ModelError> {
                        if k == 0 && !plan.touched(id) {
                            return w.raw_instance(bytes).map_err(io);
                        }
                        let inst = ifcforge_step::decode_instance(bytes, false)
                            .map_err(|e| ModelError::Decode(e.message))?;
                        let mut body = inst.body;
                        if let InstanceBody::Simple(rec) = &mut body {
                            let entity = rec.name.to_ascii_uppercase();
                            let conv = conversions
                                .entry(entity.clone())
                                .or_insert_with(|| Rc::new(conversions_of(ir, &entity)))
                                .clone();
                            let slot = |name: &str| {
                                ir.entity_by_name(&entity).and_then(|e| {
                                    e.layout
                                        .iter()
                                        .position(|s| s.name.eq_ignore_ascii_case(name))
                                })
                            };
                            if let Some(rs) = plan.remove.get(&id) {
                                for (name, r) in rs {
                                    if let Some(i) = slot(name)
                                        && let Some(Value::List(items)) = rec.params.get_mut(i)
                                    {
                                        items.retain(|v| *v != Value::Ref(*r));
                                    }
                                }
                            }
                            for v in &mut rec.params {
                                remap(v, plan, 0);
                            }
                            if let Some(adds) = plan.add.get(&id) {
                                for (name, g) in adds {
                                    if let Some(i) = slot(name)
                                        && let Some(v) = rec.params.get_mut(i)
                                    {
                                        match v {
                                            Value::List(items) => {
                                                if !items.contains(&Value::Ref(*g)) {
                                                    items.push(Value::Ref(*g));
                                                }
                                            }
                                            _ => *v = Value::List(vec![Value::Ref(*g)]),
                                        }
                                    }
                                }
                            }
                            if let Some(sets) = plan.set.get(&id) {
                                for (name, value) in sets {
                                    if let Some(i) = slot(name)
                                        && let Some(v) = rec.params.get_mut(i)
                                    {
                                        *v = value.clone();
                                    }
                                }
                            }
                            if let Some(g) = plan.guid.get(&id)
                                && let Some(i) = slot("GlobalId")
                                && let Some(v) = rec.params.get_mut(i)
                            {
                                *v = Value::String(g.clone());
                            }
                            if plan.scale != 1.0 {
                                for (v, c) in rec.params.iter_mut().zip(conv.iter()) {
                                    if let Some(c) = c {
                                        scale(ir, v, c, plan.scale, 0);
                                    }
                                }
                            }
                        } else {
                            for r in body.records_mut() {
                                for v in &mut r.params {
                                    remap(v, plan, 0);
                                }
                            }
                        }
                        w.instance(plan.offset + id, &body).map_err(io)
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
            self.report.files[k].instances_dropped = dropped;
            self.written += written;
        }
        let unused = self.unused_news();
        for (gid, entity, params) in &self.news {
            if unused.contains(gid) {
                continue;
            }
            let name = self
                .ir
                .entity_by_name(entity)
                .map_or(entity.clone(), |e| e.name.to_ascii_uppercase());
            let body = InstanceBody::Simple(ifcforge_step::Record {
                name,
                params: params.clone(),
            });
            w.instance(*gid, &body).map_err(io)?;
            self.written += 1;
        }
        w.end_data().map_err(io)?;
        w.finish().map_err(io)
    }
}

impl Federation<'_> {
    /// The placements made by the federation that end up used by nothing,
    /// with their points and directions: a placement given a new one twice
    /// (brought into the base's coordinates, then under a merged spatial
    /// element) keeps the last, and one of an object left out is not
    /// needed. Written, they would break buildingSMART rule IFC106.
    fn unused_news(&self) -> HashSet<u64> {
        const RESOURCES: [&str; 3] = ["IFCAXIS2PLACEMENT3D", "IFCCARTESIANPOINT", "IFCDIRECTION"];
        let mut used: HashMap<u64, u32> = HashMap::new();
        let mut out = Vec::new();
        for plan in &self.plans {
            for (id, sets) in &plan.set {
                if plan.drop.contains(id) {
                    continue;
                }
                // The last value of each attribute is the one written.
                let mut last: HashMap<&str, &Value> = HashMap::new();
                for (name, value) in sets {
                    last.insert(name.as_str(), value);
                }
                for v in last.values() {
                    refs(v, &mut out, 0);
                }
            }
        }
        for (_, _, params) in &self.news {
            for v in params {
                refs(v, &mut out, 0);
            }
        }
        for r in out.drain(..) {
            *used.entry(r).or_default() += 1;
        }
        let by_id: HashMap<u64, usize> = self
            .news
            .iter()
            .enumerate()
            .map(|(i, (gid, _, _))| (*gid, i))
            .collect();
        let mut unused = HashSet::new();
        let mut todo: Vec<u64> = self
            .news
            .iter()
            .filter(|(gid, entity, _)| {
                RESOURCES.contains(&entity.as_str()) && !used.contains_key(gid)
            })
            .map(|(gid, _, _)| *gid)
            .collect();
        while let Some(gid) = todo.pop() {
            if !unused.insert(gid) {
                continue;
            }
            let Some(&i) = by_id.get(&gid) else { continue };
            let (_, _, params) = &self.news[i];
            for v in params {
                refs(v, &mut out, 0);
            }
            for r in out.drain(..) {
                if let Some(n) = used.get_mut(&r) {
                    *n = n.saturating_sub(1);
                    if *n == 0
                        && let Some(&j) = by_id.get(&r)
                        && RESOURCES.contains(&self.news[j].1.as_str())
                    {
                        todo.push(r);
                    }
                }
            }
        }
        unused
    }
}

fn remap(v: &mut Value, plan: &Plan, depth: u32) {
    if depth > 32 {
        return;
    }
    match v {
        Value::Ref(r) => *r = plan.global(*r),
        Value::List(items) => {
            for i in items {
                remap(i, plan, depth + 1);
            }
        }
        Value::Typed(_, inner) => remap(inner, plan, depth + 1),
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Units of values, from the schema
// ---------------------------------------------------------------------------

/// How a value converts with the length unit.
#[derive(Debug, Clone, PartialEq)]
enum Conv {
    /// A length (1), an area (2) or a volume (3).
    Power(i32),
    List(Box<Conv>),
    /// A SELECT: typed values say what they are.
    Select,
}

fn conversions_of(ir: &SchemaIr, entity: &str) -> Vec<Option<Conv>> {
    ir.entity_by_name(entity)
        .map(|e| e.layout.iter().map(|s| conv(ir, &s.ty, 0)).collect())
        .unwrap_or_default()
}

fn measure_power(name: &str) -> Option<i32> {
    match name.to_ascii_uppercase().as_str() {
        "IFCLENGTHMEASURE" => Some(1),
        "IFCAREAMEASURE" => Some(2),
        "IFCVOLUMEMEASURE" => Some(3),
        _ => None,
    }
}

fn conv(ir: &SchemaIr, ty: &TypeRef, depth: u32) -> Option<Conv> {
    if depth > 16 {
        return None;
    }
    match ty {
        TypeRef::Defined { id, name } => {
            if let Some(p) = measure_power(name) {
                return Some(Conv::Power(p));
            }
            match &ir.defined_type(*id).underlying {
                Underlying::Alias { ty, .. } => conv(ir, ty, depth + 1),
                Underlying::Select { .. } => Some(Conv::Select),
                _ => None,
            }
        }
        TypeRef::Aggregation(a) => conv(ir, &a.element, depth + 1).map(|c| Conv::List(Box::new(c))),
        _ => None,
    }
}

fn scale(ir: &SchemaIr, v: &mut Value, c: &Conv, s: f64, depth: u32) {
    if depth > 16 {
        return;
    }
    match (c, v) {
        (Conv::Power(p), v) => match v {
            Value::Real(x) => *x *= s.powi(*p),
            Value::Integer(i) => {
                let x = *i as f64 * s.powi(*p);
                *v = Value::Real(x);
            }
            Value::Typed(_, inner) => scale(ir, inner, c, s, depth + 1),
            _ => {}
        },
        (Conv::List(inner), Value::List(items)) => {
            for i in items {
                scale(ir, i, inner, s, depth + 1);
            }
        }
        (Conv::Select, Value::Typed(name, inner)) => {
            if let Some(t) = ir.type_by_name(name) {
                let ty = TypeRef::Defined {
                    id: t.id,
                    name: t.name.clone(),
                };
                if let Some(c) = conv(ir, &ty, depth + 1)
                    && c != Conv::Select
                {
                    scale(ir, inner, &c, s, depth + 1);
                }
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// GlobalIds and geometry
// ---------------------------------------------------------------------------

const GUID_CHARS: &[u8; 64] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_$";

/// The 128 bits of a `GlobalId`; a hash of the text when it is not one.
pub(crate) fn guid_value(s: &str) -> u128 {
    let b = s.as_bytes();
    if b.len() == 22 {
        let mut v: u128 = 0;
        let mut ok = true;
        for &c in b {
            match GUID_CHARS.iter().position(|&x| x == c) {
                Some(d) => v = (v << 6) | d as u128,
                None => ok = false,
            }
        }
        if ok && GUID_CHARS[..4].contains(&b[0]) {
            return v;
        }
    }
    // FNV-1a over the text, spread over 128 bits.
    let mut h: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    for &c in b {
        h ^= c as u128;
        h = h.wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013B);
    }
    h
}

pub(crate) fn compress_guid(v: u128) -> String {
    let mut s = String::with_capacity(22);
    s.push(GUID_CHARS[(v >> 126) as usize] as char);
    for i in 0..21 {
        s.push(GUID_CHARS[((v >> (120 - 6 * i)) & 63) as usize] as char);
    }
    s
}

fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A version 4 UUID made from `seed`.
pub(crate) fn new_guid(seed: u128) -> u128 {
    let hi = mix((seed >> 64) as u64 ^ 0x5851_F42D_4C95_7F2D);
    let lo = mix(seed as u64 ^ hi.rotate_left(17));
    let v = ((hi as u128) << 64) | lo as u128;
    let v = (v & !(0xF << 76)) | (0x4 << 76);
    (v & !(0x3 << 62)) | (0x2 << 62)
}

/// Two placements are at the same place: the same axes and origin, but for
/// rounding.
fn same_place(a: &[f64; 12], b: &[f64; 12]) -> bool {
    let scale = a[9..]
        .iter()
        .chain(&b[9..])
        .fold(1.0f64, |m, v| m.max(v.abs()));
    (0..9).all(|i| (a[i] - b[i]).abs() <= 1e-9)
        && (9..12).all(|i| (a[i] - b[i]).abs() <= 1e-9 * scale)
}

/// The inverse of a placement (orthonormal axes and an origin).
fn invert(m: &[f64; 12]) -> [f64; 12] {
    let mut r = [0.0; 12];
    for c in 0..3 {
        for i in 0..3 {
            r[c * 3 + i] = m[i * 3 + c];
        }
    }
    for i in 0..3 {
        r[9 + i] = -(0..3).map(|j| r[j * 3 + i] * m[9 + j]).sum::<f64>();
    }
    r
}

/// A point transformed by `m`.
fn apply(m: &[f64; 12], p: &[f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|r| m[r] * p[0] + m[3 + r] * p[1] + m[6 + r] * p[2] + m[9 + r])
}

/// The inverse of a rotation scaled by the same factor on every axis, and
/// an origin.
fn invert_similar(m: &[f64; 12]) -> [f64; 12] {
    let s2 = m[0] * m[0] + m[1] * m[1] + m[2] * m[2];
    let s2 = if s2 > 0.0 && s2.is_finite() { s2 } else { 1.0 };
    let mut r = [0.0; 12];
    for c in 0..3 {
        for i in 0..3 {
            r[c * 3 + i] = m[i * 3 + c] / s2;
        }
    }
    for i in 0..3 {
        r[9 + i] = -(0..3).map(|j| r[j * 3 + i] * m[9 + j]).sum::<f64>();
    }
    r
}

/// The rotation of `m` (its axes made unit) and its origin.
fn orthonormal(m: &[f64; 12]) -> [f64; 12] {
    let mut r = *m;
    for c in 0..3 {
        let n = (r[c * 3] * r[c * 3] + r[c * 3 + 1] * r[c * 3 + 1] + r[c * 3 + 2] * r[c * 3 + 2])
            .sqrt();
        if n > 0.0 && n.is_finite() {
            for i in 0..3 {
                r[c * 3 + i] /= n;
            }
        }
    }
    r
}

const IDENTITY: [f64; 12] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

fn compose(a: &[f64; 12], b: &[f64; 12]) -> [f64; 12] {
    let mut m = [0.0; 12];
    for c in 0..4 {
        for r in 0..3 {
            let mut s = if c == 3 { a[9 + r] } else { 0.0 };
            for i in 0..3 {
                s += a[i * 3 + r] * b[c * 3 + i];
            }
            m[c * 3 + r] = s;
        }
    }
    m
}

fn dot(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: &[f64; 3], b: &[f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(v: [f64; 3]) -> Option<[f64; 3]> {
    let n = dot(&v, &v).sqrt();
    (n > 1e-12 && n.is_finite()).then(|| [v[0] / n, v[1] / n, v[2] / n])
}

fn dist(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_ids_round_trip() {
        for v in [
            0u128,
            1,
            u128::MAX >> 2,
            0x1234_5678_9abc_def0_1122_3344_5566_7788,
        ] {
            assert_eq!(guid_value(&compress_guid(v)), v);
        }
        let g = new_guid(42);
        assert_eq!(compress_guid(g).len(), 22);
        assert_ne!(new_guid(42), new_guid(43));
    }

    #[test]
    fn placements_compose() {
        // A quarter turn about z, then a point one unit along x.
        let a = [0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 10.0, 0.0, 0.0];
        let mut b = IDENTITY;
        b[9] = 1.0;
        let m = compose(&a, &b);
        assert!((m[9] - 10.0).abs() < 1e-12 && (m[10] - 1.0).abs() < 1e-12);
        // A placement and its inverse make no placement.
        let i = compose(&invert(&m), &m);
        assert!(same_place(&i, &IDENTITY));
        assert!(!same_place(&a, &IDENTITY));
    }
}
