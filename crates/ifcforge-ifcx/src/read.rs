// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Reading IFCX: layers composed into one graph of nodes, then an IFC
//! model built from it.
//!
//! - **Composition**: the layers in order, a later one winning; for each
//!   path, `children`, `inherits` and `attributes` are merged by name, and
//!   `null` deletes what an earlier layer said. A node then has its own
//!   attributes and children and those of the nodes it inherits (its own
//!   win), through any depth (at most 64 steps, cycles ignored).
//! - **Model**: the nodes with a `bsi::ifc::class` are the IFC objects,
//!   the tree of `children` their structure: the project, spatial
//!   elements (aggregated), elements contained in the nearest spatial
//!   element or parts of the element above them. A class the schema does
//!   not have becomes an `IfcBuildingElementProxy` (its code in
//!   `ObjectType`), or the entity of its longest known prefix with the rest
//!   as predefined type (`IfcSlabFLOOR`). The path, a UUID, becomes the
//!   `GlobalId`.
//! - **Placement**: `usd::xformop` composed down the tree; each object is
//!   placed relative to its IFC parent, the rest of the transform (a scale,
//!   a mirror) applied to its meshes.
//! - **Geometry**: the `usd::usdgeom::mesh` of the nodes below an object
//!   that are not objects themselves, as triangulated face sets, coloured
//!   by `bsi::ifc::presentation::diffuseColor` and `opacity`: those of its
//!   children named `Body` when it has some (the others being other
//!   representations, like an axis), without space boundaries, and for
//!   an element without what is invisible (the void of a window).
//! - **Data**: `bsi::ifc::prop::<Name>` sets the naming attribute of the
//!   entity when it has one that takes the value (`Name`, `Description`,
//!   `ObjectType`, `LongName`, `Tag`, `PredefinedType`, `ElementType`),
//!   else it goes to the property set `Properties`,
//!   with its quantity kind as measure type (`IfcLengthMeasure`...).
//!   `bsi::ifc::material` becomes an `IfcMaterial`, `<system>::class` a
//!   classification reference; other attributes of simple values go to a
//!   property set named after their namespace (`nlsfb::...`).
//!
//! The layers are read once, streaming (see [`crate::scan`]): of each
//! attribute value only its place in the file is kept, and values are read
//! back from the file one node at a time while the model is built, so that
//! memory grows with the number of nodes, not with the size of the values
//! (meshes above all). The model itself spills as any other.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

use ifcforge_author::{
    Author, ColorSpec, Ctx, ElementSpec, MeshSpec, Placement, ProjectSpec, PropertiesSpec,
    SpatialSpec,
};
use ifcforge_geometry::{Transform, Vec3};
use ifcforge_model::{Model, OpenOptions, SchemaIr, Value};
use ifcforge_step::ByteSource;
use serde_json::Value as Json;

use crate::ids::uuid_to_guid;
use crate::scan::{self, Event, Loc};

/// Why IFCX could not be read.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadError(pub String);

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ReadError {}

/// What was read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReadSummary {
    pub layers: usize,
    /// The IFCX version the (last) header declares (`ifcx_alpha`).
    pub version: Option<String>,
    /// Nodes after composition.
    pub nodes: usize,
    /// IFC objects created, and those of a class the schema lacks
    /// (written as proxies).
    pub objects: usize,
    pub proxies: usize,
    pub meshes: usize,
    pub triangles: usize,
    pub properties: usize,
    pub materials: usize,
    pub classifications: usize,
    /// Attributes not carried over (arrays, unknown kinds of value).
    pub skipped: usize,
    /// The first problems met (at most 100).
    pub warnings: Vec<String>,
}

/// A node after composition: what the layers say of one path.
#[derive(Debug, Default, Clone)]
pub struct Node {
    /// Name and path, in the order first met.
    pub children: Vec<(String, String)>,
    pub inherits: Vec<(String, String)>,
    /// Name and where the value is.
    pub attributes: Vec<(String, Loc)>,
}

fn set_entry<T>(list: &mut Vec<(String, T)>, name: &str, value: Option<T>) {
    let at = list.iter().position(|(k, _)| k == name);
    match (at, value) {
        (Some(i), Some(v)) => list[i].1 = v,
        (Some(i), None) => {
            list.remove(i);
        }
        (None, Some(v)) => list.push((name.to_string(), v)),
        (None, None) => {}
    }
}

/// Layers composed: the nodes by path and the value descriptions the
/// layers declare.
pub struct Composed<'a> {
    /// The layers, from which values are read.
    sources: Vec<&'a dyn ByteSource>,
    pub nodes: HashMap<String, Node>,
    /// Path order of first appearance.
    pub order: Vec<String>,
    /// Attribute name → value description (JSON).
    pub schemas: HashMap<String, Json>,
    /// The header of the last layer.
    pub header: Option<Json>,
}

impl fmt::Debug for Composed<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Composed")
            .field("layers", &self.sources.len())
            .field("nodes", &self.nodes.len())
            .finish()
    }
}

/// Composes `layers` (IFCX documents, the first the weakest), each read
/// once, streaming.
pub fn compose<'a>(layers: &[&'a dyn ByteSource]) -> Result<Composed<'a>, ReadError> {
    let mut c = Composed {
        sources: layers.to_vec(),
        nodes: HashMap::new(),
        order: Vec::new(),
        schemas: HashMap::new(),
        header: None,
    };
    for (k, source) in layers.iter().enumerate() {
        let layer = u32::try_from(k).map_err(|_| ReadError("too many layers".into()))?;
        scan::scan(*source, layer, &mut |e| {
            match e {
                Event::Header(h) => c.header = serde_json::from_str(&h).ok(),
                Event::Schema(name, text) => {
                    if let Ok(v) = serde_json::from_str::<Json>(&text) {
                        if let Some(d) = v.get("value") {
                            c.schemas.insert(name, d.clone());
                        }
                    }
                }
                Event::Node(n) => {
                    if !c.nodes.contains_key(&n.path) {
                        c.order.push(n.path.clone());
                    }
                    let node = c.nodes.entry(n.path).or_default();
                    for (name, p) in n.children {
                        set_entry(&mut node.children, &name, p);
                    }
                    for (name, p) in n.inherits {
                        set_entry(&mut node.inherits, &name, p);
                    }
                    for (name, v) in n.attributes {
                        set_entry(&mut node.attributes, &name, v);
                    }
                }
            }
            Ok(())
        })
        .map_err(|e| ReadError(format!("layer {}: not IFCX: {e}", k + 1)))?;
    }
    // Children and inherits sorted by name within each node, for an order
    // that does not depend on the order of the layers' keys.
    for n in c.nodes.values_mut() {
        n.children.sort();
        n.inherits.sort();
    }
    Ok(c)
}

impl Composed<'_> {
    /// The value at `loc`, as JSON text.
    pub fn text(&self, loc: Loc) -> Option<String> {
        let source = self.sources.get(loc.layer as usize)?;
        scan::text_at(*source, loc).ok()
    }

    /// The value at `loc`.
    pub fn json(&self, loc: Loc) -> Option<Json> {
        serde_json::from_str(&self.text(loc)?).ok()
    }

    /// The attributes of `path` with those it inherits (its own win):
    /// names and where their values are.
    pub fn attributes(&self, path: &str) -> Vec<(String, Loc)> {
        let mut out: Vec<(String, Loc)> = Vec::new();
        let mut seen = HashSet::new();
        self.collect(path, 0, &mut seen, &mut |n: &Node| {
            for (k, v) in &n.attributes {
                if !out.iter().any(|(o, _)| o == k) {
                    out.push((k.clone(), *v));
                }
            }
        });
        out
    }

    /// The children of `path` with those it inherits (its own win).
    pub fn children(&self, path: &str) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        let mut seen = HashSet::new();
        self.collect(path, 0, &mut seen, &mut |n: &Node| {
            for (k, v) in &n.children {
                if !out.iter().any(|(o, _)| o == k) {
                    out.push((k.clone(), v.clone()));
                }
            }
        });
        out
    }

    /// Visits `path`, then what it inherits, depth first.
    fn collect(
        &self,
        path: &str,
        depth: u32,
        seen: &mut HashSet<String>,
        f: &mut dyn FnMut(&Node),
    ) {
        if depth > 64 || !seen.insert(path.to_string()) {
            return;
        }
        let Some(n) = self.nodes.get(path) else {
            return;
        };
        f(n);
        for (_, p) in &n.inherits {
            self.collect(p, depth + 1, seen, f);
        }
    }

    /// The nodes no other node names as a child or inherits: the roots of
    /// the tree, in the order met.
    pub fn roots(&self) -> Vec<String> {
        let mut named = HashSet::new();
        for n in self.nodes.values() {
            for (_, p) in n.children.iter().chain(n.inherits.iter()) {
                named.insert(p.as_str());
            }
        }
        self.order
            .iter()
            .filter(|p| !named.contains(p.as_str()))
            .cloned()
            .collect()
    }
}

/// An attribute's value.
fn value(c: &Composed<'_>, attrs: &[(String, Loc)], key: &str) -> Option<Json> {
    attrs
        .iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| c.json(*v))
}

/// `usd::xformop` as a transform (rows: the axes, then the translation).
fn xform(c: &Composed<'_>, attrs: &[(String, Loc)]) -> Option<Transform> {
    let v = value(c, attrs, "usd::xformop")?;
    let rows = v.get("transform")?.as_array()?;
    if rows.len() != 4 {
        return None;
    }
    let row = |i: usize| -> Option<Vec3> {
        let r = rows[i].as_array()?;
        Some(Vec3 {
            x: r.first()?.as_f64()?,
            y: r.get(1)?.as_f64()?,
            z: r.get(2)?.as_f64()?,
        })
    };
    let t = Transform {
        x: row(0)?,
        y: row(1)?,
        z: row(2)?,
        t: row(3)?,
    };
    t.is_finite().then_some(t)
}

/// The rotation and translation of `t` (its axes made orthonormal).
fn rigid(t: &Transform) -> Transform {
    let z = t.z.normalized().unwrap_or(Vec3::Z);
    let x = (t.x - z * t.x.dot(z)).normalized().unwrap_or_else(|| {
        // An x axis along z: any other axis.
        let a = if z.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
        (a - z * a.dot(z)).normalized().unwrap_or(Vec3::X)
    });
    let y = z.cross(x);
    Transform { x, y, z, t: t.t }
}

fn placement(t: &Transform) -> Placement {
    let r = |v: f64| (v * 1e9).round() / 1e9;
    Placement {
        location: [r(t.t.x), r(t.t.y), r(t.t.z)],
        axis: Some([r(t.z.x), r(t.z.y), r(t.z.z)]),
        ref_direction: Some([r(t.x.x), r(t.x.y), r(t.x.z)]),
        relative_to: None,
        absolute: false,
    }
}

/// What kind of IFC object an entity is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Project,
    Spatial,
    Element,
    /// Neither a product nor the project (a type, a group...): not
    /// created, its children go to the object above.
    Other,
}

/// The schema IFCX is read into: the IFC5 classes follow IFC4.3.
pub const SCHEMA: &str = "IFC4X3_ADD2";

/// Whether a file starting with `head` (its first few KiB) is IFCX: a
/// JSON object whose header names an IFCX version.
pub fn is_ifcx(head: &[u8]) -> bool {
    let head = head.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(head);
    let start = head.iter().position(|b| !b.is_ascii_whitespace());
    start.is_some_and(|i| head[i] == b'{')
        && head
            .windows(5)
            .any(|w| w.eq_ignore_ascii_case(b"\"ifcx") || w.eq_ignore_ascii_case(b"ifcx_"))
}

/// Whether `source` holds IFCX (from its first bytes).
pub fn is_ifcx_source(source: &dyn ByteSource) -> bool {
    let mut head = vec![0u8; source.len().min(4096) as usize];
    source.read_exact_at(0, &mut head).is_ok() && is_ifcx(&head)
}

/// IFCX layers as an IFC4.3 Part 21 file, for what reads Part 21 only
/// (the check): the model [`read_ifcx`] builds, written to bytes kept
/// within the memory budget of `options` (spilled beyond it), with the
/// model itself.
pub fn to_step(
    layers: &[&dyn ByteSource],
    ir: Rc<SchemaIr>,
    options: OpenOptions,
) -> Result<(ifcforge_model::migrate::SpillBytes, Model, ReadSummary), ReadError> {
    let bytes = ifcforge_model::migrate::SpillBytes::new(
        options.memory_budget.map(|b| (b / 4).max(1 << 16)),
        options.spill.clone(),
    );
    let (model, summary) = read_ifcx(layers, ir, options)?;
    let bytes = model
        .write_step(bytes)
        .map_err(|e| ReadError(format!("writing the IFC4.3 model: {e}")))?;
    Ok((bytes, model, summary))
}

/// The note of a report checked through the conversion of IFCX to IFC4.3.
pub fn check_note(s: &ReadSummary) -> String {
    format!(
        "IFC5 (IFCX{}) is not based on EXPRESS: the file was converted to {SCHEMA} (the IFC5 classes follow IFC4.3), and the checks below are those of the converted model ({} objects, {} as proxies, {} meshes)",
        s.version
            .as_deref()
            .map(|v| format!(" {v}"))
            .unwrap_or_default(),
        s.objects,
        s.proxies,
        s.meshes
    )
}

/// What was read, in one line.
pub fn summary_text(s: &ReadSummary) -> String {
    let mut info = format!(
        "IFCX{}, {} layer{}, {} nodes: {} objects ({} as proxies), {} meshes, {} properties, {} materials, {} classifications",
        s.version
            .as_deref()
            .map(|v| format!(" ({v})"))
            .unwrap_or_default(),
        s.layers,
        if s.layers == 1 { "" } else { "s" },
        s.nodes,
        s.objects,
        s.proxies,
        s.meshes,
        s.properties,
        s.materials,
        s.classifications
    );
    if s.skipped > 0 {
        info.push_str(&format!(", {} values not carried over", s.skipped));
    }
    info
}

/// Reads IFCX layers (the first the weakest) into a new model of schema
/// `ir` ([`SCHEMA`] for the IFC5 classes, which follow IFC4.3), opened
/// with `options` (memory budget, spill).
pub fn read_ifcx(
    layers: &[&dyn ByteSource],
    ir: Rc<SchemaIr>,
    options: OpenOptions,
) -> Result<(Model, ReadSummary), ReadError> {
    let composed = compose(layers)?;
    // Built by editing, then read-only if asked.
    let read_only = options.read_only;
    let mut model = Model::new_with(
        ir,
        OpenOptions {
            read_only: false,
            ..options
        },
    );
    let mut author = Author::default();
    let mut summary = ReadSummary {
        layers: layers.len(),
        version: composed
            .header
            .as_ref()
            .and_then(|h| h.get("ifcxVersion"))
            .and_then(Json::as_str)
            .map(str::to_string),
        nodes: composed.nodes.len(),
        ..ReadSummary::default()
    };
    {
        let mut b = Builder {
            c: &composed,
            ctx: Ctx::new(&mut model, &mut author),
            summary: &mut summary,
            roles: HashMap::new(),
            materials: HashMap::new(),
            systems: HashMap::new(),
            done: HashSet::new(),
            project: None,
            site: None,
        };
        b.run()?;
    }
    if read_only {
        model.set_read_only(true);
    }
    Ok((model, summary))
}

/// An IFC object made, for those below it.
#[derive(Debug, Clone, Copy)]
struct Made {
    id: u64,
    role: Role,
    /// Its placement in the world (rigid).
    placement: Transform,
}

struct Builder<'c, 'a, 'm> {
    c: &'c Composed<'a>,
    ctx: Ctx<'m>,
    summary: &'m mut ReadSummary,
    roles: HashMap<String, Option<Role>>,
    materials: HashMap<String, u64>,
    systems: HashMap<String, u64>,
    done: HashSet<String>,
    project: Option<Made>,
    site: Option<Made>,
}

/// A walk step: the node, its world transform, the nearest IFC object
/// above, the nearest spatial element (or project) above.
type Step = (String, Transform, Option<Made>, Option<Made>, u32);

impl Builder<'_, '_, '_> {
    fn warn(&mut self, w: String) {
        if self.summary.warnings.len() < 100 {
            self.summary.warnings.push(w);
        }
    }

    fn model(&mut self) -> &mut Model {
        self.ctx.model_mut()
    }

    /// The role of an entity of the schema; None when the schema lacks it.
    fn role(&mut self, entity: &str) -> Option<Role> {
        if let Some(r) = self.roles.get(entity) {
            return *r;
        }
        let m = self.ctx.model();
        let r = match m.entity_info(entity) {
            Err(_) => None,
            Ok(info) => {
                let kind = |e: &str| subtype_of(m, entity, e);
                // A product with mandatory attributes of its own (the axes of
                // an IfcGrid) cannot be made from IFCX data: read as a proxy,
                // its class kept.
                let own_mandatory = info.attributes.iter().any(|a| {
                    !a.optional
                        && matches!(a.kind, ifcforge_model::AttributeKind::Explicit(_))
                        && !a.name.eq_ignore_ascii_case("GlobalId")
                        && !a.name.eq_ignore_ascii_case("OwnerHistory")
                        && !subtype_of(m, "IfcElement", &a.entity)
                });
                if kind("IfcProject") {
                    Some(Role::Project)
                } else if kind("IfcSpatialElement") || kind("IfcSpatialStructureElement") {
                    Some(Role::Spatial)
                } else if kind("IfcProduct") {
                    (!own_mandatory).then_some(Role::Element)
                } else {
                    Some(Role::Other)
                }
            }
        };
        self.roles.insert(entity.to_string(), r);
        r
    }

    fn run(&mut self) -> Result<(), ReadError> {
        let roots = self.c.roots();
        let mut stack: Vec<Step> = roots
            .into_iter()
            .rev()
            .map(|p| (p, Transform::IDENTITY, None, None, 0))
            .collect();
        while let Some((path, parent_world, above, spatial, depth)) = stack.pop() {
            if depth > 256 {
                self.warn(format!("{path}: deeper than 256 levels, not read"));
                continue;
            }
            let attrs = self.c.attributes(&path);
            let local = xform(self.c, &attrs).unwrap_or(Transform::IDENTITY);
            let world = parent_world.then_after(&local);
            let class = value(self.c, &attrs, "bsi::ifc::class")
                .and_then(|c| c.get("code").and_then(Json::as_str).map(str::to_string));
            let mut made = None;
            if let Some(code) = class {
                if !self.done.insert(path.clone()) {
                    continue;
                }
                made = self
                    .object(&path, &code, &attrs, &world, above, spatial)
                    .map_err(|e| ReadError(format!("{path} ({code}): {e}")))?;
            }
            let above_next = made.or(above);
            let spatial_next = match made {
                Some(m) if m.role != Role::Element => Some(m),
                _ => spatial,
            };
            for (_, child) in self.c.children(&path).into_iter().rev() {
                // Nodes below an object that are not objects are its
                // geometry, read with it.
                if made.is_some() && !self.has_object_below(&child, 0) {
                    continue;
                }
                stack.push((child, world, above_next, spatial_next, depth + 1));
            }
        }
        if self.project.is_none() {
            self.ensure_project()?;
        }
        Ok(())
    }

    /// Whether `path` or a node below it is an object.
    fn has_object_below(&self, path: &str, depth: u32) -> bool {
        if depth > 64 {
            return false;
        }
        let attrs = self.c.attributes(path);
        if attrs.iter().any(|(k, _)| k == "bsi::ifc::class") {
            return true;
        }
        self.c
            .children(path)
            .iter()
            .any(|(_, p)| self.has_object_below(p, depth + 1))
    }

    fn ensure_project(&mut self) -> Result<Made, ReadError> {
        if let Some(p) = self.project {
            return Ok(p);
        }
        let name = self
            .c
            .header
            .as_ref()
            .and_then(|h| h.get("id").and_then(Json::as_str).map(str::to_string))
            .unwrap_or_else(|| "Project".into());
        let ids = self
            .ctx
            .project(&ProjectSpec {
                name,
                unit: "m".into(),
                site: String::new(),
                building: String::new(),
                storeys: vec![],
            })
            .map_err(|e| ReadError(e.to_string()))?;
        let p = Made {
            id: ids.project,
            role: Role::Project,
            placement: Transform::IDENTITY,
        };
        self.project = Some(p);
        Ok(p)
    }

    /// A spatial element for elements that have none above them: a site.
    fn ensure_site(&mut self) -> Result<Made, ReadError> {
        if let Some(s) = self.site {
            return Ok(s);
        }
        let project = self.ensure_project()?;
        let id = self
            .ctx
            .spatial(&SpatialSpec {
                entity: "IfcSite".into(),
                name: Some("Site".into()),
                long_name: None,
                parent: project.id,
                elevation: None,
                placement: None,
                items: vec![],
                predefined_type: None,
            })
            .map_err(|e| ReadError(e.to_string()))?;
        let s = Made {
            id,
            role: Role::Spatial,
            placement: Transform::IDENTITY,
        };
        self.site = Some(s);
        Ok(s)
    }

    /// The entity for a class code, its predefined type, and whether it
    /// is a proxy for a class the schema lacks.
    fn entity_for(&mut self, code: &str) -> (String, Option<String>, Option<Role>) {
        if let Some(r) = self.role(code) {
            return (code.to_string(), None, Some(r));
        }
        // `IfcSlabFLOOR`: an entity followed by a predefined type.
        let cut: Vec<usize> = code
            .char_indices()
            .filter(|(i, c)| *i > 3 && c.is_ascii_uppercase())
            .map(|(i, _)| i)
            .collect();
        for i in cut.into_iter().rev() {
            let (e, rest) = code.split_at(i);
            if rest.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
                if let Some(r) = self.role(e) {
                    return (e.to_string(), Some(rest.to_string()), Some(r));
                }
            }
        }
        ("IfcBuildingElementProxy".into(), None, None)
    }

    fn object(
        &mut self,
        path: &str,
        code: &str,
        attrs: &[(String, Loc)],
        world: &Transform,
        above: Option<Made>,
        spatial: Option<Made>,
    ) -> Result<Option<Made>, String> {
        let (entity, predefined, role) = self.entity_for(code);
        let proxy = role.is_none();
        let role = role.unwrap_or(Role::Element);
        let name = value(self.c, attrs, "bsi::ifc::prop::Name")
            .and_then(|v| v.as_str().map(str::to_string));
        let pose = rigid(world);
        let made = match role {
            Role::Other => return Ok(None),
            Role::Project => {
                if self.project.is_some() {
                    self.warn(format!("{path}: a second project, read as a site"));
                    return self.spatial_object(path, "IfcSite", None, name, attrs, world, above);
                }
                let p = self.ensure_project().map_err(|e| e.0)?;
                if let Some(n) = &name {
                    let _ = self.model().set(p.id, "Name", Value::String(n.clone()));
                }
                p
            }
            Role::Spatial => {
                return self.spatial_object(path, &entity, predefined, name, attrs, world, above);
            }
            Role::Element => {
                let part_of = above.filter(|a| a.role == Role::Element);
                let container = match spatial {
                    Some(s) if s.role == Role::Spatial => s,
                    _ => self.ensure_site().map_err(|e| e.0)?,
                };
                let base = part_of.unwrap_or(container);
                let local = base
                    .placement
                    .inverse()
                    .map_or(pose, |inv| inv.then_after(&pose));
                let residual = pose
                    .inverse()
                    .map_or(Transform::IDENTITY, |inv| inv.then_after(world));
                let items = self.meshes(path, &residual, false)?;
                let ids = self
                    .ctx
                    .element(&ElementSpec {
                        entity: entity.clone(),
                        name: name.clone(),
                        description: None,
                        object_type: proxy.then(|| code.to_string()),
                        predefined_type: predefined.clone(),
                        container: Some(container.id),
                        part_of: part_of.map(|p| p.id),
                        placement: Some(placement(&local)),
                        items,
                    })
                    .map_err(|e| e.to_string())?;
                if proxy {
                    self.summary.proxies += 1;
                }
                Made {
                    id: ids.element,
                    role: Role::Element,
                    placement: pose,
                }
            }
        };
        self.finish(path, made.id, attrs);
        Ok(Some(made))
    }

    #[allow(clippy::too_many_arguments)]
    fn spatial_object(
        &mut self,
        path: &str,
        entity: &str,
        predefined: Option<String>,
        name: Option<String>,
        attrs: &[(String, Loc)],
        world: &Transform,
        above: Option<Made>,
    ) -> Result<Option<Made>, String> {
        let parent = match above {
            Some(a) => a,
            None => self.ensure_project().map_err(|e| e.0)?,
        };
        let pose = rigid(world);
        let local = parent
            .placement
            .inverse()
            .map_or(pose, |inv| inv.then_after(&pose));
        let residual = pose
            .inverse()
            .map_or(Transform::IDENTITY, |inv| inv.then_after(world));
        let items = self.meshes(path, &residual, true)?;
        let id = self
            .ctx
            .spatial(&SpatialSpec {
                entity: entity.to_string(),
                name,
                long_name: None,
                parent: parent.id,
                elevation: None,
                placement: Some(placement(&local)),
                items,
                predefined_type: predefined,
            })
            .map_err(|e| e.to_string())?;
        if entity.eq_ignore_ascii_case("IfcSite") && self.site.is_none() {
            self.site = Some(Made {
                id,
                role: Role::Spatial,
                placement: pose,
            });
        }
        self.finish(path, id, attrs);
        Ok(Some(Made {
            id,
            role: Role::Spatial,
            placement: pose,
        }))
    }

    /// The meshes of object `path` and of the nodes below it that are
    /// not objects, in the coordinates of the object: `residual` takes the
    /// object's own coordinates to those of its placement (what `rigid`
    /// left out: a scale, a mirror).
    fn meshes(
        &mut self,
        path: &str,
        residual: &Transform,
        spatial: bool,
    ) -> Result<Vec<u64>, String> {
        let mut items = Vec::new();
        // Children named `Body` hold the body when there are some; other
        // children are then other representations (an axis, a footprint).
        let bodies = self
            .c
            .children(path)
            .iter()
            .any(|(k, _)| k == "Body" || k.starts_with("Body_"));
        let mut stack: Vec<(String, Transform, u32)> = vec![(path.to_string(), *residual, 0)];
        let mut seen = HashSet::new();
        while let Some((p, here, depth)) = stack.pop() {
            if depth > 64 || !seen.insert(p.clone()) {
                continue;
            }
            let attrs = self.c.attributes(&p);
            let here = if depth == 0 {
                here
            } else {
                // Objects of their own, space boundaries, and (for an
                // element) what is invisible, like the void of a window.
                let skip = attrs
                    .iter()
                    .any(|(k, _)| k == "bsi::ifc::class" || k == "bsi::ifc::spaceBoundary")
                    || (!spatial
                        && value(self.c, &attrs, "usd::usdgeom::visibility")
                            .and_then(|v| {
                                v.get("visibility")
                                    .and_then(Json::as_str)
                                    .map(str::to_string)
                            })
                            .is_some_and(|v| v == "invisible"));
                if skip {
                    continue;
                }
                here.then_after(&xform(self.c, &attrs).unwrap_or(Transform::IDENTITY))
            };
            if let Some(m) = value(self.c, &attrs, "usd::usdgeom::mesh") {
                if let Some(item) = self.mesh(&p, &m, &here, &attrs)? {
                    items.push(item);
                }
            }
            for (k, c) in self.c.children(&p).into_iter().rev() {
                if depth == 0 && bodies && !(k == "Body" || k.starts_with("Body_")) {
                    continue;
                }
                stack.push((c, here, depth + 1));
            }
        }
        Ok(items)
    }

    /// One mesh as a shape item, `to_object` taking its points to the
    /// object's coordinates; coloured when its node has a colour.
    fn mesh(
        &mut self,
        path: &str,
        m: &Json,
        to_object: &Transform,
        attrs: &[(String, Loc)],
    ) -> Result<Option<u64>, String> {
        let (Some(points), Some(indices)) = (
            m.get("points").and_then(Json::as_array),
            m.get("faceVertexIndices").and_then(Json::as_array),
        ) else {
            self.warn(format!(
                "{path}: a mesh without points or faceVertexIndices"
            ));
            return Ok(None);
        };
        let mut positions = Vec::with_capacity(points.len() * 3);
        for p in points {
            let c: Vec<f64> = p
                .as_array()
                .map(|a| a.iter().filter_map(Json::as_f64).collect())
                .unwrap_or_default();
            if c.len() != 3 || !c.iter().all(|x| x.is_finite()) {
                self.warn(format!("{path}: a point that is not three numbers"));
                return Ok(None);
            }
            let q = to_object.point(Vec3 {
                x: c[0],
                y: c[1],
                z: c[2],
            });
            positions.extend([q.x, q.y, q.z]);
        }
        let n = points.len() as u64;
        let mut idx: Vec<u32> = Vec::with_capacity(indices.len());
        for i in indices {
            match i.as_u64() {
                Some(v) if v < n => idx.push(v as u32),
                _ => {
                    self.warn(format!("{path}: an index outside the points"));
                    return Ok(None);
                }
            }
        }
        // Faces given by counts (polygons) are fans; triangles otherwise.
        if let Some(counts) = m.get("faceVertexCounts").and_then(Json::as_array) {
            let mut tri = Vec::new();
            let mut at = 0usize;
            for c in counts {
                let c = c.as_u64().unwrap_or(0) as usize;
                if c >= 3 && at + c <= idx.len() {
                    for k in 1..c - 1 {
                        tri.extend([idx[at], idx[at + k], idx[at + k + 1]]);
                    }
                }
                at += c;
            }
            idx = tri;
        }
        idx.truncate(idx.len() / 3 * 3);
        if idx.is_empty() {
            return Ok(None);
        }
        if to_object.determinant() < 0.0 {
            for t in idx.chunks_exact_mut(3) {
                t.swap(1, 2);
            }
        }
        let triangles = idx.len() / 3;
        let item = self
            .ctx
            .mesh(&MeshSpec {
                positions,
                indices: idx,
                closed: None,
                brep: false,
            })
            .map_err(|e| format!("{path}: {e}"))?;
        self.summary.meshes += 1;
        self.summary.triangles += triangles;
        let color = value(self.c, attrs, "bsi::ifc::presentation::diffuseColor").and_then(|c| {
            let a: Vec<f64> = c.as_array()?.iter().filter_map(Json::as_f64).collect();
            (a.len() >= 3).then(|| [a[0], a[1], a[2]].map(|x| x.clamp(0.0, 1.0)))
        });
        let opacity = value(self.c, attrs, "bsi::ifc::presentation::opacity")
            .and_then(|o| o.as_f64())
            .map_or(1.0, |o| o.clamp(0.0, 1.0));
        if let Some(color) = color {
            self.ctx
                .color(&ColorSpec {
                    items: vec![item],
                    color,
                    transparency: 1.0 - opacity,
                    name: None,
                })
                .map_err(|e| format!("{path}: {e}"))?;
        }
        Ok(Some(item))
    }

    /// The GlobalId, attributes, properties, material and classifications
    /// of a new object.
    fn finish(&mut self, path: &str, id: u64, attrs: &[(String, Loc)]) {
        self.summary.objects += 1;
        if let Some(g) = uuid_to_guid(path) {
            if let Err(e) = self.model().set(id, "GlobalId", Value::String(g)) {
                self.warn(format!("{path}: GlobalId: {e}"));
            }
        }
        let mut sets: Vec<(String, serde_json::Map<String, Json>)> = Vec::new();
        let add = |sets: &mut Vec<(String, serde_json::Map<String, Json>)>,
                   set: &str,
                   name: String,
                   v: Json| {
            match sets.iter_mut().find(|(s, _)| s == set) {
                Some((_, m)) => {
                    m.insert(name, v);
                }
                None => {
                    let mut m = serde_json::Map::new();
                    m.insert(name, v);
                    sets.push((set.to_string(), m));
                }
            }
        };
        for (key, loc) in attrs {
            let Some(v) = self.c.json(*loc) else {
                self.warn(format!("{path}: {key}: not a JSON value"));
                continue;
            };
            if key == "bsi::ifc::class"
                || key.starts_with("usd::")
                || key.starts_with("bsi::ifc::presentation::")
            {
                continue;
            }
            if key == "bsi::ifc::material" {
                if let Some(code) = v.get("code").and_then(Json::as_str) {
                    self.material(id, code);
                }
                continue;
            }
            if let Some(ns) = key.strip_suffix("::class") {
                if let Some(code) = v.get("code").and_then(Json::as_str) {
                    let uri = v.get("uri").and_then(Json::as_str).unwrap_or("");
                    self.classification(id, ns, code, uri);
                    continue;
                }
            }
            let (set, name) = match key.strip_prefix("bsi::ifc::prop::") {
                Some(n) => {
                    if self.attribute(id, n, &v) {
                        continue;
                    }
                    ("Properties".to_string(), n.to_string())
                }
                None => match key.rsplit_once("::") {
                    Some((ns, n)) => (ns.replace("::", "_"), n.to_string()),
                    None => ("Properties".to_string(), key.clone()),
                },
            };
            let kind = self
                .c
                .schemas
                .get(key.as_str())
                .and_then(|d| d.get("quantityKind"))
                .and_then(Json::as_str)
                .and_then(measure);
            match v {
                Json::Number(_) => {
                    let pv = match kind {
                        Some(ty) => {
                            serde_json::json!({"type": ty, "value": v.as_f64().unwrap_or(0.0)})
                        }
                        None => v,
                    };
                    add(&mut sets, &set, name, pv);
                }
                Json::Bool(_) | Json::String(_) => add(&mut sets, &set, name, v),
                Json::Object(o) => {
                    for (k, x) in o {
                        if matches!(x, Json::Number(_) | Json::Bool(_) | Json::String(_)) {
                            add(&mut sets, &set, format!("{name}.{k}"), x);
                        } else {
                            self.summary.skipped += 1;
                        }
                    }
                }
                _ => self.summary.skipped += 1,
            }
        }
        for (set, properties) in sets {
            let n = properties.len();
            match self.ctx.properties(&PropertiesSpec {
                objects: vec![id],
                name: set.clone(),
                properties,
            }) {
                Ok(_) => self.summary.properties += n,
                Err(e) => self.warn(format!("{path}: property set {set}: {e}")),
            }
        }
    }

    /// Sets attribute `name` of `#id` from an IFCX value when the entity
    /// has it and it takes the value.
    fn attribute(&mut self, id: u64, name: &str, v: &Json) -> bool {
        // The naming attributes of objects; the others (elevations,
        // addresses...) stay properties, some being deprecated.
        const NAMING: [&str; 7] = [
            "Name",
            "Description",
            "ObjectType",
            "LongName",
            "Tag",
            "PredefinedType",
            "ElementType",
        ];
        if !NAMING.contains(&name) {
            return false;
        }
        let m = self.model();
        let Ok(entity) = m.entity_name(id) else {
            return false;
        };
        let Some(attr) = m
            .attributes(&entity)
            .unwrap_or_default()
            .into_iter()
            .find(|a| {
                a.name == name && matches!(a.kind, ifcforge_model::AttributeKind::Explicit(_))
            })
        else {
            return false;
        };
        let tries: Vec<Value> = match v {
            Json::String(s) => vec![
                Value::String(s.clone()),
                Value::Enumeration(s.to_ascii_uppercase()),
            ],
            Json::Bool(b) => vec![Value::Enumeration(if *b { "T" } else { "F" }.into())],
            Json::Number(n) => {
                let mut t = Vec::new();
                if let Some(i) = n.as_i64() {
                    t.push(Value::Integer(i));
                }
                t.push(Value::Real(n.as_f64().unwrap_or(0.0)));
                t
            }
            _ => vec![],
        };
        for t in tries {
            if m.set(id, &attr.name, t).is_ok() {
                return true;
            }
        }
        false
    }

    fn material(&mut self, id: u64, code: &str) {
        let mat = match self.materials.get(code) {
            Some(&m) => m,
            None => match self
                .model()
                .create("IfcMaterial", &[("Name", Value::String(code.to_string()))])
            {
                Ok(m) => {
                    self.materials.insert(code.to_string(), m);
                    self.summary.materials += 1;
                    m
                }
                Err(e) => {
                    self.warn(format!("material {code}: {e}"));
                    return;
                }
            },
        };
        let r = self.ctx.create_rooted(
            "IfcRelAssociatesMaterial",
            None,
            vec![
                ("RelatedObjects", Value::List(vec![Value::Ref(id)])),
                ("RelatingMaterial", Value::Ref(mat)),
            ],
        );
        if let Err(e) = r {
            self.warn(format!("material {code}: {e}"));
        }
    }

    fn classification(&mut self, id: u64, system: &str, code: &str, uri: &str) {
        let source = match self.systems.get(system) {
            Some(&s) => s,
            None => match self.model().create(
                "IfcClassification",
                &[("Name", Value::String(system.to_string()))],
            ) {
                Ok(s) => {
                    self.systems.insert(system.to_string(), s);
                    s
                }
                Err(e) => {
                    self.warn(format!("classification {system}: {e}"));
                    return;
                }
            },
        };
        let m = self.model();
        let mut values = vec![("ReferencedSource", Value::Ref(source))];
        let code_attr = if m
            .entity_attribute_type("IfcClassificationReference", "Identification")
            .is_ok()
        {
            "Identification"
        } else {
            "ItemReference"
        };
        values.push((code_attr, Value::String(code.to_string())));
        if !uri.is_empty() {
            values.push(("Location", Value::String(uri.to_string())));
        }
        let reference = match m.create("IfcClassificationReference", &values) {
            Ok(r) => r,
            Err(e) => {
                self.warn(format!("classification {system} {code}: {e}"));
                return;
            }
        };
        let r = self.ctx.create_rooted(
            "IfcRelAssociatesClassification",
            None,
            vec![
                ("RelatedObjects", Value::List(vec![Value::Ref(id)])),
                ("RelatingClassification", Value::Ref(reference)),
            ],
        );
        match r {
            Ok(_) => self.summary.classifications += 1,
            Err(e) => self.warn(format!("classification {system} {code}: {e}")),
        }
    }
}

/// The measure type of a quantity kind.
fn measure(kind: &str) -> Option<&'static str> {
    Some(match kind.to_ascii_lowercase().as_str() {
        "length" => "IfcLengthMeasure",
        "area" => "IfcAreaMeasure",
        "volume" => "IfcVolumeMeasure",
        "plane angle" | "planeangle" | "angle" => "IfcPlaneAngleMeasure",
        "mass" => "IfcMassMeasure",
        "time" => "IfcTimeMeasure",
        _ => return None,
    })
}

/// Whether `entity` is `of` or one of its subtypes, by the schema.
fn subtype_of(m: &Model, entity: &str, of: &str) -> bool {
    let mut stack = vec![entity.to_string()];
    let mut seen = HashSet::new();
    while let Some(e) = stack.pop() {
        if e.eq_ignore_ascii_case(of) {
            return true;
        }
        if !seen.insert(e.to_ascii_uppercase()) || seen.len() > 64 {
            continue;
        }
        if let Ok(info) = m.entity_info(&e) {
            stack.extend(info.supertypes);
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_compose_and_delete() {
        let a = br#"{"header":{"id":"a"},"imports":[],"schemas":{},"data":[
            {"path":"r","children":{"w":"w1","x":"x1"}},
            {"path":"w1","attributes":{"k::a":1,"k::b":"t"},"inherits":{"t":"ty"}},
            {"path":"ty","attributes":{"k::a":5,"k::c":true}}
        ]}"#;
        let b = br#"{"header":{"id":"b"},"data":[
            {"path":"r","children":{"x":null}},
            {"path":"w1","attributes":{"k::b":null,"k::d":2}}
        ]}"#;
        let (a, b) = (a.to_vec(), b.to_vec());
        let c = compose(&[&a as &dyn ByteSource, &b]).unwrap();
        assert_eq!(c.roots(), vec!["r".to_string()]);
        assert_eq!(c.children("r"), vec![("w".into(), "w1".into())]);
        let attrs = c.attributes("w1");
        let get = |k: &str| {
            attrs
                .iter()
                .find(|(n, _)| n == k)
                .and_then(|(_, v)| c.text(*v))
        };
        assert_eq!(get("k::a").as_deref(), Some("1"));
        assert_eq!(get("k::b"), None);
        assert_eq!(get("k::c").as_deref(), Some("true"));
        assert_eq!(get("k::d").as_deref(), Some("2"));
        assert_eq!(
            c.header.as_ref().and_then(|h| h.get("id")),
            Some(&Json::from("b"))
        );
        let bad = b"[1,2".to_vec();
        assert!(compose(&[&bad as &dyn ByteSource]).is_err());
    }

    #[test]
    fn inheritance_cycles_end() {
        let a = br#"{"data":[{"path":"a","inherits":{"b":"b"},"attributes":{"x::a":1}},
            {"path":"b","inherits":{"a":"a"},"attributes":{"x::b":2}}]}"#;
        let a = a.to_vec();
        let c = compose(&[&a as &dyn ByteSource]).unwrap();
        assert_eq!(c.attributes("a").len(), 2);
    }

    #[test]
    fn rigid_keeps_rotations() {
        let r = Transform::rotation_z(0.5);
        let q = rigid(&r);
        assert!((q.x.x - r.x.x).abs() < 1e-12 && (q.y.y - r.y.y).abs() < 1e-12);
        let s = Transform::scale(2.0, 2.0, 2.0);
        let q = rigid(&s);
        assert!((q.x.x - 1.0).abs() < 1e-12);
    }
}
