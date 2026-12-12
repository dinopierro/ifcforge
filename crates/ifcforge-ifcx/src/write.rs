// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Writing a model as IFCX: one node per object of the spatial structure,
//! a product at a time.
//!
//! - **Objects**: the project, then what each object aggregates, contains
//!   or nests, as `children`, the path being the UUID of the `GlobalId`.
//!   Products that nothing places in the structure go under the project.
//! - **Class**: `bsi::ifc::class`, the entity and its buildingSMART URI.
//! - **Data**: `bsi::ifc::prop::<Name>` for the attributes of simple type
//!   (`Name`, `Description`, `PredefinedType`, `Elevation`...), and every
//!   property and quantity of the property sets, in SI units (metres,
//!   square and cubic metres, radians, kilograms), complex properties as
//!   `Complex.Name`. A name met again with another value keeps the first.
//! - **Placement**: `usd::xformop`, relative to the parent node (IFCX
//!   composes transforms down the tree).
//! - **Geometry**: a `Body` child per colour, `usd::usdgeom::mesh` in the
//!   coordinates of the product, metres, openings cut; spaces are written
//!   invisible.
//! - **Types, materials, colours**: nodes of their own that the objects
//!   inherit (`TypeProduct`, `material`, `style`), written once.
//! - **Classifications**: `<system>::class`, code and URI.
//!
//! Every attribute that the imported buildingSMART schemas do not define
//! gets a schema in the file, so the result validates.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Write};

use ifcforge_geometry::{Color, Coordinates, Engine, Options, Transform, Vec3};
use ifcforge_model::Model;
use ifcforge_step::Value;

use crate::ids::{guid_to_uuid, name_uuid};
use crate::json;

/// The schemas every written file imports.
pub const IMPORTS: [&str; 3] = [
    "https://ifcx.dev/@standards.buildingsmart.org/ifc/core/ifc@v5a.ifcx",
    "https://ifcx.dev/@standards.buildingsmart.org/ifc/core/prop@v5a.ifcx",
    "https://ifcx.dev/@openusd.org/usd@v1.ifcx",
];

/// The attributes the imported schemas define, with their value
/// description (as written in those schemas).
const IMPORTED: &[(&str, &str)] = &[
    ("bsi::ifc::class", OBJECT_CODE_URI),
    ("bsi::ifc::material", OBJECT_CODE_URI),
    (
        "bsi::ifc::presentation::diffuseColor",
        r#"{"dataType":"Array","arrayRestrictions":{"value":{"dataType":"Real"}}}"#,
    ),
    ("bsi::ifc::presentation::opacity", r#"{"dataType":"Real"}"#),
    ("usd::usdgeom::mesh", ""),
    ("usd::usdgeom::visibility", ""),
    ("usd::xformop", ""),
    ("bsi::ifc::prop::Name", r#"{"dataType":"String"}"#),
    ("bsi::ifc::prop::Description", r#"{"dataType":"String"}"#),
    ("bsi::ifc::prop::UsageType", r#"{"dataType":"String"}"#),
    ("bsi::ifc::prop::RefElevation", REAL_LENGTH),
    ("bsi::ifc::prop::ElevationOfRefHeight", REAL_LENGTH),
    ("bsi::ifc::prop::ElevationOfTerrain", REAL_LENGTH),
    (
        "bsi::ifc::prop::NumberOfStoreys",
        r#"{"dataType":"Integer"}"#,
    ),
    ("bsi::ifc::prop::IsExternal", r#"{"dataType":"Boolean"}"#),
    ("bsi::ifc::prop::Volume", REAL_VOLUME),
    ("bsi::ifc::prop::NetVolume", REAL_VOLUME),
    ("bsi::ifc::prop::Height", REAL_LENGTH),
    ("bsi::ifc::prop::Width", REAL_LENGTH),
    ("bsi::ifc::prop::Length", REAL_LENGTH),
    ("bsi::ifc::prop::Depth", REAL_LENGTH),
    ("bsi::ifc::prop::NetArea", REAL_AREA),
    ("bsi::ifc::prop::NetSideArea", REAL_AREA),
    ("bsi::ifc::prop::CrossSectionArea", REAL_AREA),
    ("bsi::ifc::prop::Station", r#"{"dataType":"Real"}"#),
    ("bsi::ifc::prop::TypeName", r#"{"dataType":"String"}"#),
];

const OBJECT_CODE_URI: &str = r#"{"dataType":"Object","objectRestrictions":{"values":{"code":{"dataType":"String"},"uri":{"dataType":"String"}}}}"#;
const REAL_LENGTH: &str = r#"{"dataType":"Real","quantityKind":"Length"}"#;
const REAL_AREA: &str = r#"{"dataType":"Real","quantityKind":"Area"}"#;
const REAL_VOLUME: &str = r#"{"dataType":"Real","quantityKind":"Volume"}"#;

/// What goes into the header.
#[derive(Debug, Clone, Default)]
pub struct WriteOptions {
    /// The identifier of the dataset (a name or a path, e.g. the file
    /// name).
    pub id: String,
    /// Who made it; `ifcforge` when empty.
    pub author: String,
    /// ISO 8601; the current time when empty.
    pub timestamp: String,
}

/// What was written.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WriteSummary {
    /// Nodes of IFC objects (project, spatial elements, elements).
    pub objects: usize,
    /// Type nodes.
    pub types: usize,
    pub materials: usize,
    pub styles: usize,
    /// Body nodes and their triangles.
    pub meshes: usize,
    pub triangles: usize,
    /// Property values written (attributes, properties, quantities).
    pub properties: usize,
    /// Products whose geometry failed, wholly or in part.
    pub geometry_errors: usize,
    /// The first problems met (at most 100).
    pub warnings: Vec<String>,
}

/// Called with the objects written and their total.
pub type Progress<'a> = &'a mut dyn FnMut(usize, usize);

/// Writes `model` as IFCX to `out`, an object at a time. The class codes
/// are the model's entities: write IFC4.3 (or IFC4.4) models, migrating
/// others first, for the IFC5 classes, which follow IFC4.3.
pub fn write_ifcx<W: Write>(
    model: &Model,
    out: W,
    options: &WriteOptions,
    progress: Option<Progress>,
) -> io::Result<(W, WriteSummary)> {
    let engine = Engine::new(
        model,
        Options {
            coordinates: Coordinates::Project,
            openings: true,
            spaces: true,
            drawings: false,
            ..Options::default()
        },
    );
    let mut w = Writer {
        model,
        engine,
        factors: Factors::read(model),
        index: Index::build(model),
        out,
        written: HashSet::new(),
        schemas: BTreeMap::new(),
        attrs: HashMap::new(),
        summary: WriteSummary::default(),
        version: class_version(&model.schema().name),
    };
    w.run(options, progress)?;
    Ok((w.out, w.summary))
}

/// The version of the class URIs.
fn class_version(schema: &str) -> &'static str {
    let s = schema.to_ascii_uppercase();
    if s.starts_with("IFC4X4") {
        "4.4"
    } else if s.starts_with("IFC4X3") {
        "4.3"
    } else if s.starts_with("IFC4X2") {
        "4.2"
    } else if s.starts_with("IFC4X1") {
        "4.1"
    } else if s.starts_with("IFC4") {
        "4"
    } else {
        "2x3"
    }
}

/// The SI value of one unit of the project, by kind of measure.
#[derive(Debug, Clone, Copy)]
struct Factors {
    length: f64,
    area: f64,
    volume: f64,
    angle: f64,
    mass: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Length,
    Area,
    Volume,
    Angle,
    Mass,
}

impl Kind {
    /// The kind of measure of a defined type (`IfcPositiveLengthMeasure`).
    fn of(ty: &str) -> Option<Kind> {
        let t = ty.to_ascii_uppercase();
        if t.contains("COMPOUNDPLANEANGLEMEASURE") {
            // Degrees, minutes, seconds: see `Writer::scalar`.
            None
        } else if t.contains("LENGTHMEASURE") {
            Some(Kind::Length)
        } else if t.contains("AREAMEASURE") {
            Some(Kind::Area)
        } else if t.contains("VOLUMEMEASURE") {
            Some(Kind::Volume)
        } else if t.contains("PLANEANGLEMEASURE") {
            Some(Kind::Angle)
        } else if t.contains("MASSMEASURE") {
            Some(Kind::Mass)
        } else {
            None
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Length => "Length",
            Kind::Area => "Area",
            Kind::Volume => "Volume",
            Kind::Angle => "Plane angle",
            Kind::Mass => "Mass",
        }
    }
}

fn prefix(p: &str) -> f64 {
    match p.to_ascii_uppercase().as_str() {
        "EXA" => 1e18,
        "PETA" => 1e15,
        "TERA" => 1e12,
        "GIGA" => 1e9,
        "MEGA" => 1e6,
        "KILO" => 1e3,
        "HECTO" => 1e2,
        "DECA" => 1e1,
        "DECI" => 1e-1,
        "CENTI" => 1e-2,
        "MILLI" => 1e-3,
        "MICRO" => 1e-6,
        "NANO" => 1e-9,
        "PICO" => 1e-12,
        "FEMTO" => 1e-15,
        "ATTO" => 1e-18,
        _ => 1.0,
    }
}

impl Factors {
    fn read(model: &Model) -> Factors {
        let mut f = Factors {
            length: 1.0,
            area: 1.0,
            volume: 1.0,
            angle: 1.0,
            mass: 1.0,
        };
        let get = |id: u64, a: &str| model.get(id, a).unwrap_or(Value::Null);
        let Some(assignment) = model
            .instances_of("IfcUnitAssignment", false)
            .unwrap_or_default()
            .first()
            .copied()
        else {
            return f;
        };
        for unit in refs(&get(assignment, "Units")) {
            let ty = match get(unit, "UnitType") {
                Value::Enumeration(t) => t.to_ascii_uppercase(),
                _ => continue,
            };
            let Some(v) = unit_factor(model, unit, 0) else {
                continue;
            };
            match ty.as_str() {
                "LENGTHUNIT" => f.length = v,
                "AREAUNIT" => f.area = v,
                "VOLUMEUNIT" => f.volume = v,
                "PLANEANGLEUNIT" => f.angle = v,
                "MASSUNIT" => f.mass = v,
                _ => {}
            }
        }
        f
    }

    fn of(&self, k: Kind) -> f64 {
        match k {
            Kind::Length => self.length,
            Kind::Area => self.area,
            Kind::Volume => self.volume,
            Kind::Angle => self.angle,
            Kind::Mass => self.mass,
        }
    }
}

/// The SI value of a unit (`IfcSIUnit` or `IfcConversionBasedUnit`).
fn unit_factor(model: &Model, unit: u64, depth: u32) -> Option<f64> {
    if depth > 8 {
        return None;
    }
    let get = |a: &str| model.get(unit, a).unwrap_or(Value::Null);
    let entity = model.entity_name(unit).ok()?.to_ascii_uppercase();
    if entity == "IFCSIUNIT" {
        let p = match get("Prefix") {
            Value::Enumeration(p) => prefix(&p),
            _ => 1.0,
        };
        let name = match get("Name") {
            Value::Enumeration(n) => n.to_ascii_uppercase(),
            _ => return None,
        };
        return Some(match name.as_str() {
            "SQUARE_METRE" => p * p,
            "CUBIC_METRE" => p * p * p,
            "GRAM" => p * 1e-3,
            _ => p,
        });
    }
    if entity.starts_with("IFCCONVERSIONBASEDUNIT") {
        let m = reference(&get("ConversionFactor"))?;
        let value = number(&model.get(m, "ValueComponent").ok()?)?;
        let base = reference(&model.get(m, "UnitComponent").ok()?)?;
        return Some(value * unit_factor(model, base, depth + 1)?);
    }
    None
}

fn refs(v: &Value) -> Vec<u64> {
    let mut out = Vec::new();
    collect_refs(v, &mut out, 0);
    out
}

fn collect_refs(v: &Value, out: &mut Vec<u64>, depth: u32) {
    match v {
        Value::Ref(i) => out.push(*i),
        Value::List(l) if depth < 4 => {
            for x in l {
                collect_refs(x, out, depth + 1);
            }
        }
        Value::Typed(_, inner) if depth < 4 => collect_refs(inner, out, depth + 1),
        _ => {}
    }
}

fn reference(v: &Value) -> Option<u64> {
    match v {
        Value::Ref(i) => Some(*i),
        _ => None,
    }
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Real(x) => Some(*x),
        Value::Integer(i) => Some(*i as f64),
        Value::Typed(_, inner) => number(inner),
        _ => None,
    }
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Typed(_, inner) => text(inner),
        _ => None,
    }
}

/// The relationships, by the object they concern.
#[derive(Debug, Default)]
struct Index {
    /// Aggregated, contained or nested objects, in that order.
    children: HashMap<u64, Vec<u64>>,
    parent: HashMap<u64, u64>,
    psets: HashMap<u64, Vec<u64>>,
    types: HashMap<u64, u64>,
    materials: HashMap<u64, Vec<u64>>,
    classes: HashMap<u64, Vec<u64>>,
    projects: Vec<u64>,
}

impl Index {
    fn build(model: &Model) -> Index {
        let mut ix = Index::default();
        let get = |id: u64, a: &str| model.get(id, a).unwrap_or(Value::Null);
        let all = |e: &str| model.instances_of(e, true).unwrap_or_default();
        let openings: HashSet<u64> = all("IfcFeatureElementSubtraction").into_iter().collect();
        for (rel, whole, parts) in [
            ("IfcRelAggregates", "RelatingObject", "RelatedObjects"),
            (
                "IfcRelContainedInSpatialStructure",
                "RelatingStructure",
                "RelatedElements",
            ),
            ("IfcRelNests", "RelatingObject", "RelatedObjects"),
        ] {
            for r in all(rel) {
                let Some(p) = reference(&get(r, whole)) else {
                    continue;
                };
                for c in refs(&get(r, parts)) {
                    if c == p || openings.contains(&c) || ix.parent.contains_key(&c) {
                        continue;
                    }
                    ix.parent.insert(c, p);
                    ix.children.entry(p).or_default().push(c);
                }
            }
        }
        for r in all("IfcRelDefinesByProperties") {
            let defs = refs(&get(r, "RelatingPropertyDefinition"));
            for o in refs(&get(r, "RelatedObjects")) {
                ix.psets.entry(o).or_default().extend(defs.iter().copied());
            }
        }
        for r in all("IfcRelDefinesByType") {
            let Some(t) = reference(&get(r, "RelatingType")) else {
                continue;
            };
            for o in refs(&get(r, "RelatedObjects")) {
                ix.types.entry(o).or_insert(t);
            }
        }
        for r in all("IfcRelAssociatesMaterial") {
            let Some(m) = reference(&get(r, "RelatingMaterial")) else {
                continue;
            };
            for o in refs(&get(r, "RelatedObjects")) {
                ix.materials.entry(o).or_default().push(m);
            }
        }
        for r in all("IfcRelAssociatesClassification") {
            let Some(c) = reference(&get(r, "RelatingClassification")) else {
                continue;
            };
            for o in refs(&get(r, "RelatedObjects")) {
                ix.classes.entry(o).or_default().push(c);
            }
        }
        ix.projects = model.instances_of("IfcProject", true).unwrap_or_default();
        // Products that the structure does not reach go under the first
        // project (their topmost ancestor, once).
        let mut reached = HashSet::new();
        let mut stack: Vec<u64> = ix.projects.clone();
        while let Some(id) = stack.pop() {
            if reached.insert(id) {
                if let Some(c) = ix.children.get(&id) {
                    stack.extend(c.iter().copied());
                }
            }
        }
        let mut orphans = Vec::new();
        let mut seen = HashSet::new();
        for p in all("IfcProduct") {
            if reached.contains(&p) || openings.contains(&p) {
                continue;
            }
            let mut top = p;
            let mut steps = 0;
            while let Some(&up) = ix.parent.get(&top) {
                if steps > 10_000 || reached.contains(&up) {
                    break;
                }
                top = up;
                steps += 1;
            }
            if !reached.contains(&top) && seen.insert(top) {
                orphans.push(top);
            }
        }
        orphans.sort_unstable();
        if let Some(&project) = ix.projects.first() {
            for o in orphans {
                if o != project {
                    ix.children.entry(project).or_default().push(o);
                }
            }
        } else {
            ix.projects = orphans;
        }
        ix
    }
}

/// A value of an attribute, a property or a quantity.
#[derive(Debug, Clone, PartialEq)]
enum Scalar {
    Real(f64, Option<Kind>),
    Int(i64),
    Bool(bool),
    Str(String),
    List(Vec<Scalar>),
}

impl Scalar {
    /// The value description of the schema of an attribute holding it.
    fn description(&self) -> String {
        match self {
            Scalar::Real(_, Some(k)) => {
                format!(r#"{{"dataType":"Real","quantityKind":"{}"}}"#, k.name())
            }
            Scalar::Real(_, None) => r#"{"dataType":"Real"}"#.into(),
            Scalar::Int(_) => r#"{"dataType":"Integer"}"#.into(),
            Scalar::Bool(_) => r#"{"dataType":"Boolean"}"#.into(),
            Scalar::Str(_) => r#"{"dataType":"String"}"#.into(),
            Scalar::List(l) => {
                let inner = l
                    .first()
                    .map_or(r#"{"dataType":"String"}"#.into(), |x| x.description());
                format!(r#"{{"dataType":"Array","arrayRestrictions":{{"value":{inner}}}}}"#)
            }
        }
    }

    fn write(&self, out: &mut String) {
        match self {
            Scalar::Real(v, _) => json::real(out, *v),
            Scalar::Int(i) => out.push_str(&i.to_string()),
            Scalar::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Scalar::Str(s) => json::string(out, s),
            Scalar::List(l) => {
                out.push('[');
                for (k, x) in l.iter().enumerate() {
                    if k > 0 {
                        out.push(',');
                    }
                    x.write(out);
                }
                out.push(']');
            }
        }
    }

    /// The value as the type of description `d` asks, if it can be.
    fn fit(&self, d: &str) -> Option<Scalar> {
        if self.description() == d {
            return Some(self.clone());
        }
        let real = d.starts_with(r#"{"dataType":"Real""#);
        match self {
            Scalar::Int(i) if real => Some(Scalar::Real(*i as f64, None)),
            Scalar::Real(v, _) if real => Some(Scalar::Real(*v, None)),
            Scalar::Real(v, _) if d == r#"{"dataType":"Integer"}"# && v.fract() == 0.0 => {
                Some(Scalar::Int(*v as i64))
            }
            _ => None,
        }
    }
}

/// A node being written.
#[derive(Debug, Default)]
struct Node {
    path: String,
    children: Vec<(String, String)>,
    inherits: Vec<(String, String)>,
    /// Attribute and its value as JSON text.
    attributes: Vec<(String, String)>,
}

impl Node {
    fn new(path: String) -> Node {
        Node {
            path,
            ..Node::default()
        }
    }

    fn has(&self, key: &str) -> bool {
        self.attributes.iter().any(|(k, _)| k == key)
    }

    /// A child name not taken yet among the children: `name`, `name_1`...
    fn child_name(&self, name: &str) -> String {
        let taken = |n: &str| self.children.iter().any(|(k, _)| k == n);
        if !taken(name) {
            return name.to_string();
        }
        (1..)
            .map(|k| format!("{name}_{k}"))
            .find(|n| !taken(n))
            .unwrap_or_default()
    }

    fn inherit_name(&self, name: &str) -> String {
        let taken = |n: &str| self.inherits.iter().any(|(k, _)| k == n);
        if !taken(name) {
            return name.to_string();
        }
        (1..)
            .map(|k| format!("{name}_{k}"))
            .find(|n| !taken(n))
            .unwrap_or_default()
    }

    fn text(&self) -> String {
        let mut s = String::with_capacity(256);
        s.push_str("{\"path\":");
        json::string(&mut s, &self.path);
        for (field, list) in [("children", &self.children), ("inherits", &self.inherits)] {
            if list.is_empty() {
                continue;
            }
            s.push_str(",\"");
            s.push_str(field);
            s.push_str("\":{");
            for (k, (name, path)) in list.iter().enumerate() {
                if k > 0 {
                    s.push(',');
                }
                json::string(&mut s, name);
                s.push(':');
                json::string(&mut s, path);
            }
            s.push('}');
        }
        if !self.attributes.is_empty() {
            s.push_str(",\"attributes\":{");
            for (k, (name, value)) in self.attributes.iter().enumerate() {
                if k > 0 {
                    s.push(',');
                }
                json::string(&mut s, name);
                s.push(':');
                s.push_str(value);
            }
            s.push('}');
        }
        s.push('}');
        s
    }
}

/// A name usable as a child name: letters, digits and `_`.
fn child_key(name: &str) -> String {
    let mut s = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c);
        } else if !s.ends_with('_') {
            s.push('_');
        }
    }
    let s = s.trim_matches('_').to_string();
    if s.is_empty() { "Object".into() } else { s }
}

/// A simple attribute of an entity: name, position, declared type.
type SimpleAttr = (String, usize, String);

struct Writer<'m, W: Write> {
    model: &'m Model,
    engine: Engine<'m>,
    factors: Factors,
    index: Index,
    out: W,
    /// Paths of the shared nodes written (types, materials, styles).
    written: HashSet<String>,
    /// Attribute → value description, for the attributes written that the
    /// imports do not define.
    schemas: BTreeMap<String, String>,
    attrs: HashMap<String, Vec<SimpleAttr>>,
    summary: WriteSummary,
    version: &'static str,
}

impl<W: Write> Writer<'_, W> {
    fn warn(&mut self, w: String) {
        if self.summary.warnings.len() < 100 {
            self.summary.warnings.push(w);
        }
    }

    fn get(&self, id: u64, a: &str) -> Value {
        self.model.get(id, a).unwrap_or(Value::Null)
    }

    fn entity(&self, id: u64) -> String {
        self.model.entity_name(id).unwrap_or_default()
    }

    fn kind_of(&self, id: u64, e: &str) -> bool {
        self.model.is_kind_of(id, e).unwrap_or(false)
    }

    fn path_of(&self, id: u64) -> String {
        match self.get(id, "GlobalId") {
            Value::String(g) => guid_to_uuid(&g).unwrap_or_else(|| name_uuid(&format!("guid:{g}"))),
            _ => name_uuid(&format!("instance:{id}")),
        }
    }

    fn emit(&mut self, node: &Node) -> io::Result<()> {
        self.out.write_all(b",\n")?;
        self.out.write_all(node.text().as_bytes())
    }

    fn run(&mut self, options: &WriteOptions, mut progress: Option<Progress>) -> io::Result<()> {
        let author = if options.author.is_empty() {
            "ifcforge"
        } else {
            &options.author
        };
        let timestamp = if options.timestamp.is_empty() {
            now_iso()
        } else {
            options.timestamp.clone()
        };
        let mut head = String::from("{\n\"header\":{\"id\":");
        json::string(&mut head, &options.id);
        head.push_str(",\"ifcxVersion\":\"ifcx_alpha\",\"dataVersion\":\"1.0.0\",\"author\":");
        json::string(&mut head, author);
        head.push_str(",\"timestamp\":");
        json::string(&mut head, &timestamp);
        head.push_str("},\n\"imports\":[");
        for (k, u) in IMPORTS.iter().enumerate() {
            if k > 0 {
                head.push(',');
            }
            head.push_str("{\"uri\":");
            json::string(&mut head, u);
            head.push('}');
        }
        head.push_str("],\n\"data\":[\n");
        self.out.write_all(head.as_bytes())?;
        // The root: the projects (or what stands alone when none).
        let mut root = Node::new(name_uuid(&format!("root:{}", options.id)));
        let tops = self.index.projects.clone();
        for &p in &tops {
            let name = child_key(&self.name_of(p));
            let key = root.child_name(&name);
            root.children.push((key, self.path_of(p)));
        }
        self.out.write_all(root.text().as_bytes())?;
        // Every object, depth first; the stack holds the parent's world
        // placement.
        let total = {
            let mut n = 0usize;
            let mut seen = HashSet::new();
            let mut stack = tops.clone();
            while let Some(id) = stack.pop() {
                if seen.insert(id) {
                    n += 1;
                    if let Some(c) = self.index.children.get(&id) {
                        stack.extend(c.iter().copied());
                    }
                }
            }
            n
        };
        let mut done = HashSet::new();
        let mut stack: Vec<(u64, Transform)> = tops
            .iter()
            .rev()
            .map(|&p| (p, Transform::IDENTITY))
            .collect();
        while let Some((id, parent_world)) = stack.pop() {
            if !done.insert(id) {
                continue;
            }
            if let Some(p) = progress.as_mut() {
                p(done.len() - 1, total);
            }
            let world = self.object(id, parent_world)?;
            if let Some(children) = self.index.children.get(&id) {
                for &c in children.iter().rev() {
                    if !done.contains(&c) {
                        stack.push((c, world));
                    }
                }
            }
        }
        if let Some(p) = progress.as_mut() {
            p(total, total);
        }
        // The schemas of what the imports do not define.
        let mut tail = String::from("\n],\n\"schemas\":{");
        let mut first = true;
        for (k, d) in &self.schemas {
            if !first {
                tail.push(',');
            }
            first = false;
            tail.push('\n');
            json::string(&mut tail, k);
            tail.push_str(":{\"value\":");
            tail.push_str(d);
            tail.push('}');
        }
        tail.push_str("\n}\n}\n");
        self.out.write_all(tail.as_bytes())
    }

    fn name_of(&self, id: u64) -> String {
        text(&self.get(id, "Name")).unwrap_or_else(|| self.entity(id))
    }

    /// Writes the node of object `#id` and returns its world placement.
    fn object(&mut self, id: u64, parent_world: Transform) -> io::Result<Transform> {
        let path = self.path_of(id);
        let mut node = Node::new(path.clone());
        let product = self.kind_of(id, "IfcProduct");
        let world = if product {
            self.engine
                .product_placement(id)
                .unwrap_or(Transform::IDENTITY)
        } else {
            Transform::IDENTITY
        };
        // Children objects.
        let children = self.index.children.get(&id).cloned().unwrap_or_default();
        for c in children {
            let key = node.child_name(&child_key(&self.name_of(c)));
            node.children.push((key, self.path_of(c)));
        }
        self.class(id, &mut node);
        self.simple_attributes(id, &mut node);
        for def in self.index.psets.get(&id).cloned().unwrap_or_default() {
            self.property_set(def, &mut node);
        }
        self.classifications(id, &mut node);
        if let Some(&t) = self.index.types.get(&id) {
            let tp = self.type_node(t)?;
            let key = node.inherit_name("TypeProduct");
            node.inherits.push((key, tp));
        }
        for m in self.index.materials.get(&id).cloned().unwrap_or_default() {
            for mp in self.materials(m)? {
                let key = node.inherit_name("material");
                node.inherits.push((key, mp));
            }
        }
        // Placement relative to the parent.
        let local = parent_world
            .inverse()
            .map_or(world, |inv| inv.then_after(&world));
        if !near_identity(&local) {
            node.attributes
                .push(("usd::xformop".into(), xformop(&local)));
        }
        // Geometry.
        if product && !self.kind_of(id, "IfcFeatureElementSubtraction") {
            self.bodies(id, &path, &world, &mut node)?;
        }
        self.emit(&node)?;
        self.summary.objects += 1;
        Ok(world)
    }

    fn class(&mut self, id: u64, node: &mut Node) {
        let e = self.entity(id);
        let mut v = String::from("{\"code\":");
        json::string(&mut v, &e);
        v.push_str(",\"uri\":");
        json::string(
            &mut v,
            &format!(
                "https://identifier.buildingsmart.org/uri/buildingsmart/ifc/{}/class/{e}",
                self.version
            ),
        );
        v.push('}');
        node.attributes.push(("bsi::ifc::class".into(), v));
    }

    /// The explicit attributes of simple type (not references).
    fn simple_attributes(&mut self, id: u64, node: &mut Node) {
        let Ok(inst) = self.model.instance(id) else {
            return;
        };
        let records = inst.body.records();
        let [record] = records else {
            return;
        };
        let entity = record.name.clone();
        if !self.attrs.contains_key(&entity) {
            let list = self
                .model
                .attributes(&entity)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|a| match a.kind {
                    ifcforge_model::AttributeKind::Explicit(i)
                        if !a.name.eq_ignore_ascii_case("GlobalId") =>
                    {
                        Some((a.name, i, a.ty))
                    }
                    _ => None,
                })
                .collect();
            self.attrs.insert(entity.clone(), list);
        }
        let list = self.attrs.get(&entity).cloned().unwrap_or_default();
        for (name, i, ty) in list {
            let Some(v) = record.params.get(i) else {
                continue;
            };
            if let Some(s) = self.scalar(v, &ty, 0) {
                self.prop(node, &name, s);
            }
        }
    }

    /// The value of an attribute or property, in SI units.
    fn scalar(&self, v: &Value, ty: &str, depth: u32) -> Option<Scalar> {
        if depth > 4 {
            return None;
        }
        // A latitude or longitude (degrees, minutes, seconds, millionths
        // of a second) as decimal degrees.
        if ty
            .to_ascii_uppercase()
            .contains("COMPOUNDPLANEANGLEMEASURE")
        {
            let parts: Vec<f64> = match v {
                Value::List(l) => l.iter().filter_map(number).collect(),
                Value::Typed(_, inner) => return self.scalar(inner, ty, depth + 1),
                _ => Vec::new(),
            };
            if parts.is_empty() {
                return None;
            }
            let scale = [1.0, 60.0, 3600.0, 3.6e9];
            let deg: f64 = parts.iter().zip(scale).map(|(x, s)| x / s).sum();
            return Some(Scalar::Real(deg, None));
        }
        match v {
            Value::Typed(t, inner) => self.scalar(inner, t, depth + 1),
            Value::Real(x) => {
                let k = Kind::of(ty);
                Some(Scalar::Real(x * k.map_or(1.0, |k| self.factors.of(k)), k))
            }
            Value::Integer(i) => match Kind::of(ty) {
                Some(k) => Some(Scalar::Real(*i as f64 * self.factors.of(k), Some(k))),
                None => Some(Scalar::Int(*i)),
            },
            Value::String(s) if s.is_empty() => None,
            Value::String(s) => Some(Scalar::Str(s.clone())),
            Value::Enumeration(e) => {
                let u = e.to_ascii_uppercase();
                let t = ty.to_ascii_uppercase();
                let logical = t.contains("BOOLEAN") || t.contains("LOGICAL");
                match u.as_str() {
                    "T" if logical || ty.is_empty() => Some(Scalar::Bool(true)),
                    "F" if logical || ty.is_empty() => Some(Scalar::Bool(false)),
                    "U" if logical => Some(Scalar::Str("UNKNOWN".into())),
                    _ => Some(Scalar::Str(e.clone())),
                }
            }
            Value::List(l) => {
                let items: Vec<Scalar> = l
                    .iter()
                    .filter_map(|x| self.scalar(x, ty, depth + 1))
                    .filter(|x| !matches!(x, Scalar::List(_)))
                    .collect();
                if items.is_empty() {
                    return None;
                }
                // One type for every element.
                let d = items[0].description();
                if items.iter().all(|x| x.description() == d) {
                    Some(Scalar::List(items))
                } else {
                    Some(Scalar::List(
                        items
                            .into_iter()
                            .map(|x| {
                                let mut s = String::new();
                                x.write(&mut s);
                                Scalar::Str(s.trim_matches('"').to_string())
                            })
                            .collect(),
                    ))
                }
            }
            _ => None,
        }
    }

    /// Adds `bsi::ifc::prop::<name>` to the node, its schema declared when
    /// needed. A name already on the node keeps its first value; a type
    /// the declared schema does not allow goes to `<name>_<type>`.
    fn prop(&mut self, node: &mut Node, name: &str, value: Scalar) {
        let base = format!("bsi::ifc::prop::{}", child_key(name));
        let mut key = base.clone();
        let mut value = value;
        let wanted = value.description();
        let declared = IMPORTED
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, d)| d.to_string())
            .or_else(|| self.schemas.get(&key).cloned());
        match declared {
            Some(d) => match value.fit(&d) {
                Some(v) => value = v,
                None => {
                    let suffix = match &value {
                        Scalar::Real(..) => "real",
                        Scalar::Int(_) => "integer",
                        Scalar::Bool(_) => "boolean",
                        Scalar::Str(_) => "text",
                        Scalar::List(_) => "list",
                    };
                    key = format!("{base}_{suffix}");
                    match self.schemas.get(&key) {
                        Some(d2) if *d2 != wanted => return,
                        Some(_) => {}
                        None => {
                            self.schemas.insert(key.clone(), wanted);
                        }
                    }
                }
            },
            None => {
                self.schemas.insert(key.clone(), wanted);
            }
        }
        if node.has(&key) {
            return;
        }
        let mut s = String::new();
        value.write(&mut s);
        node.attributes.push((key, s));
        self.summary.properties += 1;
    }

    /// The properties and quantities of a property set definition.
    fn property_set(&mut self, def: u64, node: &mut Node) {
        let e = self.entity(def).to_ascii_uppercase();
        if e == "IFCPROPERTYSET" {
            for p in refs(&self.get(def, "HasProperties")) {
                self.property(p, "", node, 0);
            }
        } else if e == "IFCELEMENTQUANTITY" {
            for q in refs(&self.get(def, "Quantities")) {
                self.quantity(q, "", node, 0);
            }
        }
    }

    fn property(&mut self, p: u64, prefix: &str, node: &mut Node, depth: u32) {
        if depth > 8 {
            return;
        }
        let Some(name) = text(&self.get(p, "Name")) else {
            return;
        };
        let name = format!("{prefix}{name}");
        let e = self.entity(p).to_ascii_uppercase();
        let value = match e.as_str() {
            "IFCPROPERTYSINGLEVALUE" => self.get(p, "NominalValue"),
            "IFCPROPERTYENUMERATEDVALUE" => match self.get(p, "EnumerationValues") {
                Value::List(l) if l.len() == 1 => l[0].clone(),
                v => v,
            },
            "IFCPROPERTYLISTVALUE" => self.get(p, "ListValues"),
            "IFCCOMPLEXPROPERTY" => {
                for sub in refs(&self.get(p, "HasProperties")) {
                    self.property(sub, &format!("{name}."), node, depth + 1);
                }
                return;
            }
            _ => return,
        };
        if let Some(s) = self.scalar(&value, "", 0) {
            self.prop(node, &name, s);
        }
    }

    fn quantity(&mut self, q: u64, prefix: &str, node: &mut Node, depth: u32) {
        if depth > 8 {
            return;
        }
        let Some(name) = text(&self.get(q, "Name")) else {
            return;
        };
        let name = format!("{prefix}{name}");
        let e = self.entity(q).to_ascii_uppercase();
        let (attr, ty) = match e.as_str() {
            "IFCQUANTITYLENGTH" => ("LengthValue", "IfcLengthMeasure"),
            "IFCQUANTITYAREA" => ("AreaValue", "IfcAreaMeasure"),
            "IFCQUANTITYVOLUME" => ("VolumeValue", "IfcVolumeMeasure"),
            "IFCQUANTITYWEIGHT" => ("WeightValue", "IfcMassMeasure"),
            "IFCQUANTITYCOUNT" => ("CountValue", "IfcCountMeasure"),
            "IFCQUANTITYTIME" => ("TimeValue", "IfcTimeMeasure"),
            "IFCQUANTITYNUMBER" => ("NumberValue", "IfcNumericMeasure"),
            "IFCPHYSICALCOMPLEXQUANTITY" => {
                for sub in refs(&self.get(q, "HasQuantities")) {
                    self.quantity(sub, &format!("{name}."), node, depth + 1);
                }
                return;
            }
            _ => return,
        };
        if let Some(s) = self.scalar(&self.get(q, attr), ty, 0) {
            self.prop(node, &name, s);
        }
    }

    /// `<system>::class` for each classification reference.
    fn classifications(&mut self, id: u64, node: &mut Node) {
        for c in self.index.classes.get(&id).cloned().unwrap_or_default() {
            let e = self.entity(c).to_ascii_uppercase();
            let (code, uri, system) = if e == "IFCCLASSIFICATIONREFERENCE" {
                let code = text(&self.get(c, "Identification"))
                    .or_else(|| text(&self.get(c, "ItemReference")))
                    .or_else(|| text(&self.get(c, "Name")));
                let uri = text(&self.get(c, "Location"));
                // The classification at the top of the references.
                let mut source = reference(&self.get(c, "ReferencedSource"));
                let mut system = None;
                let mut steps = 0;
                while let Some(s) = source {
                    if steps > 16 {
                        break;
                    }
                    steps += 1;
                    if self.kind_of(s, "IfcClassification") {
                        system = text(&self.get(s, "Name"));
                        break;
                    }
                    source = reference(&self.get(s, "ReferencedSource"));
                }
                (code, uri, system)
            } else if e == "IFCCLASSIFICATION" {
                (
                    text(&self.get(c, "Name")),
                    text(&self.get(c, "Location")).or_else(|| text(&self.get(c, "Specification"))),
                    text(&self.get(c, "Name")),
                )
            } else {
                continue;
            };
            let Some(code) = code else { continue };
            let ns = child_key(&system.unwrap_or_else(|| "classification".into())).to_lowercase();
            let mut key = format!("{ns}::class");
            let mut k = 1;
            while node.has(&key) {
                key = format!("{ns}::class_{k}");
                k += 1;
            }
            self.schemas.insert(key.clone(), OBJECT_CODE_URI.into());
            let mut v = String::from("{\"code\":");
            json::string(&mut v, &code);
            v.push_str(",\"uri\":");
            json::string(&mut v, &uri.unwrap_or_default());
            v.push('}');
            node.attributes.push((key, v));
        }
    }

    /// The node of a type object (written once); its path.
    fn type_node(&mut self, t: u64) -> io::Result<String> {
        let path = self.path_of(t);
        if !self.written.insert(path.clone()) {
            return Ok(path);
        }
        let mut node = Node::new(path.clone());
        self.class(t, &mut node);
        self.simple_attributes(t, &mut node);
        for def in refs(&self.get(t, "HasPropertySets")) {
            self.property_set(def, &mut node);
        }
        for def in self.index.psets.get(&t).cloned().unwrap_or_default() {
            self.property_set(def, &mut node);
        }
        self.classifications(t, &mut node);
        for m in self.index.materials.get(&t).cloned().unwrap_or_default() {
            for mp in self.materials(m)? {
                let key = node.inherit_name("material");
                node.inherits.push((key, mp));
            }
        }
        self.emit(&node)?;
        self.summary.types += 1;
        Ok(path)
    }

    /// The material nodes of a material definition (a material, a layer,
    /// profile or constituent set, a list), written once; their paths.
    fn materials(&mut self, m: u64) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        let mut stack = vec![(m, 0u32)];
        let mut seen = HashSet::new();
        while let Some((id, depth)) = stack.pop() {
            if depth > 8 || !seen.insert(id) {
                continue;
            }
            let e = self.entity(id).to_ascii_uppercase();
            if e == "IFCMATERIAL" {
                if let Some(n) = text(&self.get(id, "Name")) {
                    if !names.contains(&n) {
                        names.push(n);
                    }
                }
                continue;
            }
            let next: &[&str] = match e.as_str() {
                "IFCMATERIALLAYERSETUSAGE" => &["ForLayerSet"],
                "IFCMATERIALLAYERSET" => &["MaterialLayers"],
                "IFCMATERIALLAYER" | "IFCMATERIALLAYERWITHOFFSETS" => &["Material"],
                "IFCMATERIALPROFILESETUSAGE" | "IFCMATERIALPROFILESETUSAGETAPERING" => {
                    &["ForProfileSet", "ForProfileEndSet"]
                }
                "IFCMATERIALPROFILESET" => &["MaterialProfiles"],
                "IFCMATERIALPROFILE" | "IFCMATERIALPROFILEWITHOFFSETS" => &["Material"],
                "IFCMATERIALCONSTITUENTSET" => &["MaterialConstituents"],
                "IFCMATERIALCONSTITUENT" => &["Material"],
                "IFCMATERIALLIST" => &["Materials"],
                _ => &[],
            };
            let mut more = Vec::new();
            for a in next {
                more.extend(refs(&self.get(id, a)));
            }
            for x in more.into_iter().rev() {
                stack.push((x, depth + 1));
            }
        }
        let mut paths = Vec::new();
        for n in names {
            let path = name_uuid(&format!("material:{n}"));
            if self.written.insert(path.clone()) {
                let mut node = Node::new(path.clone());
                let mut v = String::from("{\"code\":");
                json::string(&mut v, &n);
                v.push_str(",\"uri\":\"\"}");
                node.attributes.push(("bsi::ifc::material".into(), v));
                self.emit(&node)?;
                self.summary.materials += 1;
            }
            paths.push(path);
        }
        Ok(paths)
    }

    /// The node of a colour (written once); its path.
    fn style(&mut self, c: Color) -> io::Result<String> {
        let rgba = [c.r, c.g, c.b, c.a].map(|x| (x.clamp(0.0, 1.0) * 1000.0).round() / 1000.0);
        let path = name_uuid(&format!(
            "style:{},{},{},{}",
            rgba[0], rgba[1], rgba[2], rgba[3]
        ));
        if self.written.insert(path.clone()) {
            let mut node = Node::new(path.clone());
            let mut v = String::from("[");
            for (k, x) in rgba[..3].iter().enumerate() {
                if k > 0 {
                    v.push(',');
                }
                json::real(&mut v, f64::from(*x));
            }
            v.push(']');
            node.attributes
                .push(("bsi::ifc::presentation::diffuseColor".into(), v));
            let mut o = String::new();
            json::real(&mut o, f64::from(rgba[3]));
            node.attributes
                .push(("bsi::ifc::presentation::opacity".into(), o));
            self.emit(&node)?;
            self.summary.styles += 1;
        }
        Ok(path)
    }

    /// The meshes of a product, one `Body` child per colour.
    fn bodies(
        &mut self,
        id: u64,
        path: &str,
        world: &Transform,
        node: &mut Node,
    ) -> io::Result<()> {
        let shape = match self.engine.product_shape(id) {
            Ok(Some(s)) => s,
            Ok(None) => return Ok(()),
            Err(e) => {
                self.summary.geometry_errors += 1;
                self.warn(format!("#{id}: {e}"));
                return Ok(());
            }
        };
        if !shape.errors.is_empty() {
            self.summary.geometry_errors += 1;
            if let Some(e) = shape.errors.first() {
                self.warn(format!("#{id}: {e}"));
            }
        }
        // From the coordinates of the shape to those of the node.
        let to_node = world
            .inverse()
            .map_or(shape.placement, |inv| inv.then_after(&shape.placement));
        let same = near_identity(&to_node);
        let hidden = self.kind_of(id, "IfcSpace")
            || self.kind_of(id, "IfcSpatialZone")
            || self.kind_of(id, "IfcExternalSpatialElement");
        // Pieces grouped by colour, in the order met.
        let mut groups: Vec<(Option<Color>, Vec<usize>)> = Vec::new();
        for (k, p) in shape.pieces.iter().enumerate() {
            if p.mesh.triangles.is_empty() {
                continue;
            }
            match groups.iter_mut().find(|(c, _)| *c == p.color) {
                Some(g) => g.1.push(k),
                None => groups.push((p.color, vec![k])),
            }
        }
        for (n, (color, pieces)) in groups.into_iter().enumerate() {
            let name = if n == 0 {
                "Body".to_string()
            } else {
                format!("Body_{n}")
            };
            let body_path = name_uuid(&format!("{path}/{name}"));
            let mut body = Node::new(body_path.clone());
            let mut points = String::from("[");
            let mut indices = String::from("[");
            let mut base = 0u32;
            let mut first_point = true;
            let mut first_index = true;
            for k in pieces {
                let mesh = &shape.pieces[k].mesh;
                for v in &mesh.positions {
                    let q: Vec3 = if same { *v } else { to_node.point(*v) };
                    if !first_point {
                        points.push(',');
                    }
                    first_point = false;
                    points.push('[');
                    json::coordinate(&mut points, q.x);
                    points.push(',');
                    json::coordinate(&mut points, q.y);
                    points.push(',');
                    json::coordinate(&mut points, q.z);
                    points.push(']');
                }
                for t in &mesh.triangles {
                    for i in t {
                        if !first_index {
                            indices.push(',');
                        }
                        first_index = false;
                        indices.push_str(&(base + i).to_string());
                    }
                }
                self.summary.triangles += mesh.triangles.len();
                base += mesh.positions.len() as u32;
            }
            points.push(']');
            indices.push(']');
            body.attributes.push((
                "usd::usdgeom::mesh".into(),
                format!("{{\"faceVertexIndices\":{indices},\"points\":{points}}}"),
            ));
            if hidden {
                body.attributes.push((
                    "usd::usdgeom::visibility".into(),
                    "{\"visibility\":\"invisible\"}".into(),
                ));
            }
            if let Some(c) = color {
                let sp = self.style(c)?;
                body.inherits.push(("style".into(), sp));
            }
            self.emit(&body)?;
            self.summary.meshes += 1;
            let key = node.child_name(&name);
            node.children.push((key, body_path));
        }
        Ok(())
    }
}

fn near_identity(t: &Transform) -> bool {
    let d = |a: Vec3, b: Vec3| (a.x - b.x).abs() + (a.y - b.y).abs() + (a.z - b.z).abs();
    d(t.x, Vec3::X) < 1e-12
        && d(t.y, Vec3::Y) < 1e-12
        && d(t.z, Vec3::Z) < 1e-12
        && d(t.t, Vec3::ZERO) < 1e-9
}

/// A transform as a USD matrix: rows are the axes, then the translation
/// (row vectors).
fn xformop(t: &Transform) -> String {
    let mut s = String::from("{\"transform\":[");
    for (k, (v, w)) in [(t.x, 0.0), (t.y, 0.0), (t.z, 0.0), (t.t, 1.0)]
        .into_iter()
        .enumerate()
    {
        if k > 0 {
            s.push(',');
        }
        s.push('[');
        for (j, x) in [v.x, v.y, v.z, w].into_iter().enumerate() {
            if j > 0 {
                s.push(',');
            }
            let r = (x * 1e12).round() / 1e12;
            json::real(&mut s, if r == 0.0 { 0.0 } else { r });
        }
        s.push(']');
    }
    s.push_str("]}");
    s
}

/// The current time, ISO 8601 in UTC (the epoch on WebAssembly, which has
/// no clock).
fn now_iso() -> String {
    #[cfg(not(target_family = "wasm"))]
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    #[cfg(target_family = "wasm")]
    let secs = 0i64;
    iso(secs)
}

/// Seconds since 1970 as ISO 8601 (UTC).
pub fn iso(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil date from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_names() {
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(1_797_000_000), "2026-12-11T14:40:00Z");
        assert_eq!(iso(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(child_key("00 groundfloor - house"), "00_groundfloor_house");
        assert_eq!(child_key("***"), "Object");
        assert_eq!(Kind::of("IfcPositiveLengthMeasure"), Some(Kind::Length));
        assert_eq!(Kind::of("IfcAreaDensityMeasure"), None);
        assert_eq!(Kind::of("IfcMassDensityMeasure"), None);
        assert_eq!(Kind::of("IfcVolumetricFlowRateMeasure"), None);
    }

    #[test]
    fn matrices_are_row_vectors() {
        let t = Transform::translation(Vec3 {
            x: 1.0,
            y: 2.0,
            z: 3.0,
        });
        assert_eq!(
            xformop(&t),
            "{\"transform\":[[1,0,0,0],[0,1,0,0],[0,0,1,0],[1,2,3,1]]}"
        );
    }
}
