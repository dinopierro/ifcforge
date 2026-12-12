// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! High-level authoring of IFC models: the project structure (project,
//! units, contexts, site, building, storeys), spatial elements, extruded
//! solids, triangle meshes, building elements with their placement and
//! shape, openings and fillings, colours, property sets and
//! georeferencing.
//!
//! Every function works on IFC2X3, IFC4 and IFC4X3 models: what differs
//! between versions is found in the schema (an attribute or an entity that
//! exists or not, the type of an attribute), never by the schema's name.
//!
//! Lengths are given in **metres**, the unit of every ifcforge result,
//! and written in the project's length unit; directions are vectors with
//! no unit; angles are in degrees. Each function returns the ids of the
//! instances it created. [`run`] takes and gives the same as JSON, for the
//! C API and the bindings.

use std::collections::HashMap;
use std::fmt;

mod shapes;
pub use shapes::{
    AdvancedBrepSpec, Axis2Spec, BooleanSpec, BrepSpec, CircleSpec, ClipSpec, CompositeSpec,
    FaceSpec, InstanceSpec, Motion, NurbsCurveSpec, NurbsSurfaceSpec, PipeSpec, PlaneSpec,
    PolylineSpec, PrimitiveSpec, RevolutionSpec, RotateSpec, SweepSpec, TransformSpec,
};

use ifcforge_model::{AttributeKind, Model, ModelError, TypeKind, Value};
use serde::Deserialize;
use serde_json::{Value as Json, json};

/// An authoring failure.
#[derive(Debug)]
pub enum Error {
    /// The model refused a change.
    Model(ModelError),
    /// A request that cannot be carried out (wrong ids, values, missing
    /// project...).
    Argument(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Model(e) => write!(f, "{e}"),
            Error::Argument(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<ModelError> for Error {
    fn from(e: ModelError) -> Self {
        Error::Model(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn arg<T>(m: impl Into<String>) -> Result<T> {
    Err(Error::Argument(m.into()))
}

/// The state kept between authoring calls on one model: the generator of
/// `GlobalId`s, the time written in owner histories, and the relations
/// that new elements join.
#[derive(Debug, Clone)]
pub struct Author {
    state: [u64; 2],
    time: Option<i64>,
    owner: Option<u64>,
    aggregates: HashMap<u64, u64>,
    contained: HashMap<u64, u64>,
    /// The representation type found for items of these entities (sorted),
    /// so that the schema's rules run once per combination.
    rep_types: HashMap<Vec<String>, String>,
}

impl Default for Author {
    /// Seeded from the system's randomness where there is one. On
    /// WebAssembly there is none: call [`Author::seed`] (the JavaScript
    /// binding does) so that `GlobalId`s differ between sessions.
    fn default() -> Self {
        Author {
            state: [entropy(1), entropy(2)],
            time: None,
            owner: None,
            aggregates: HashMap::new(),
            contained: HashMap::new(),
            rep_types: HashMap::new(),
        }
    }
}

fn entropy(salt: u64) -> u64 {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(salt);
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    #[cfg(not(target_family = "wasm"))]
    if let Ok(d) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        h.write_u128(d.as_nanos());
    }
    h.finish()
}

fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

const GUID_CHARS: &[u8; 64] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_$";

/// A 128-bit value as an IFC `GlobalId` (22 characters).
pub fn compress_guid(v: u128) -> String {
    let mut s = String::with_capacity(22);
    s.push(GUID_CHARS[(v >> 126) as usize] as char);
    for i in 0..21 {
        s.push(GUID_CHARS[((v >> (120 - 6 * i)) & 63) as usize] as char);
    }
    s
}

impl Author {
    /// Seeds the `GlobalId` generator with 128 bits.
    pub fn seed(&mut self, seed: u128) {
        self.state = [(seed >> 64) as u64, seed as u64];
    }

    /// The time (seconds since 1970) written in owner histories; the
    /// system clock when not set (0 on WebAssembly).
    pub fn set_time(&mut self, seconds: i64) {
        self.time = Some(seconds);
    }

    fn now(&self) -> i64 {
        if let Some(t) = self.time {
            return t;
        }
        #[cfg(not(target_family = "wasm"))]
        if let Ok(d) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            return d.as_secs() as i64;
        }
        0
    }

    /// A new random `GlobalId` (a version 4 UUID, compressed).
    pub fn global_id(&mut self) -> String {
        self.state[0] = self.state[0].wrapping_add(0x9E37_79B9_7F4A_7C15);
        self.state[1] = self.state[1].wrapping_add(0xD1B5_4A32_D192_ED03);
        let hi = mix(self.state[0]) ^ mix(self.state[1].rotate_left(29));
        let lo = mix(self.state[1]) ^ mix(self.state[0].rotate_left(41));
        let mut v = ((hi as u128) << 64) | lo as u128;
        v = (v & !(0xF << 76)) | (0x4 << 76);
        v = (v & !(0x3 << 62)) | (0x2 << 62);
        compress_guid(v)
    }
}

/// A placement, relative to another placement or absolute.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Placement {
    /// Metres.
    pub location: [f64; 3],
    /// The local Z axis; `[0, 0, 1]` when not given.
    pub axis: Option<[f64; 3]>,
    /// The local X axis; `[1, 0, 0]` when not given.
    pub ref_direction: Option<[f64; 3]>,
    /// The `IfcObjectPlacement` (or the product whose placement) this one
    /// is relative to; the container's when not given.
    pub relative_to: Option<u64>,
    /// Relative to the world coordinate system.
    pub absolute: bool,
}

/// The project structure to create.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectSpec {
    pub name: String,
    /// The length unit: `m`, `mm`, `cm`, `ft` or `in`.
    pub unit: String,
    /// The site's name; no site when empty.
    pub site: String,
    /// The building's name; no building when empty.
    pub building: String,
    pub storeys: Vec<StoreySpec>,
}

impl Default for ProjectSpec {
    fn default() -> Self {
        ProjectSpec {
            name: "Project".into(),
            unit: "m".into(),
            site: "Site".into(),
            building: "Building".into(),
            storeys: vec![StoreySpec {
                name: "Level 0".into(),
                elevation: 0.0,
            }],
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StoreySpec {
    pub name: String,
    /// Metres.
    #[serde(default)]
    pub elevation: f64,
}

/// What [`Ctx::project`] created.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectIds {
    pub project: u64,
    pub units: u64,
    pub context: u64,
    pub body: u64,
    pub site: Option<u64>,
    pub building: Option<u64>,
    pub storeys: Vec<u64>,
    pub owner_history: Option<u64>,
}

/// A spatial element (a storey, a space, a building...) to add.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SpatialSpec {
    /// `IfcBuildingStorey`, `IfcSpace`, `IfcBuilding`, ...
    pub entity: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub long_name: Option<String>,
    /// The spatial element (or project) it is part of.
    pub parent: u64,
    /// Metres, for a storey: its placement's height when no placement is
    /// given.
    #[serde(default)]
    pub elevation: Option<f64>,
    #[serde(default)]
    pub placement: Option<Placement>,
    #[serde(default)]
    pub items: Vec<u64>,
    #[serde(default)]
    pub predefined_type: Option<String>,
}

/// A profile: exactly one of `rectangle`, `circle` and `polygon`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ProfileSpec {
    /// Width (along X) and depth (along Y), metres, centred on the origin.
    pub rectangle: Option<[f64; 2]>,
    /// Radius, metres, centred on the origin.
    pub circle: Option<f64>,
    /// The outer boundary, metres, at least three points.
    pub polygon: Option<Vec<[f64; 2]>>,
    /// Holes of a polygon.
    pub holes: Vec<Vec<[f64; 2]>>,
    /// A closed curve in the plane (from `polyline`, `circle`, `nurbsCurve`
    /// or `compositeCurve`).
    pub curve: Option<u64>,
    /// The centre of a rectangle or a circle; the origin when not given.
    pub center: Option<[f64; 2]>,
    pub name: Option<String>,
}

/// An extruded solid.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ExtrusionSpec {
    pub profile: ProfileSpec,
    /// Metres.
    pub depth: f64,
    /// The position of the profile's plane in the element's coordinates.
    #[serde(default)]
    pub position: Option<Placement>,
    /// The extrusion direction in the profile's coordinates; `[0, 0, 1]`.
    #[serde(default)]
    pub direction: Option<[f64; 3]>,
}

/// A triangle mesh: `positions` are x, y, z in metres, `indices` three
/// per triangle (from 0), as ifcforge's geometry results give them.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct MeshSpec {
    pub positions: Vec<f64>,
    pub indices: Vec<u32>,
    /// Whether it encloses a volume; found from the edges when not given.
    pub closed: Option<bool>,
    /// An `IfcFacetedBrep` even where the schema has
    /// `IfcTriangulatedFaceSet` (for Boolean operands).
    pub brep: bool,
}

/// A product to create: a building element, an opening, a furnishing...
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ElementSpec {
    /// `IfcWall`, `IfcSlab`, `IfcBeam`, ...
    pub entity: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub object_type: Option<String>,
    #[serde(default)]
    pub predefined_type: Option<String>,
    /// The spatial element containing it; the only storey when not given.
    #[serde(default)]
    pub container: Option<u64>,
    /// The element it is a part of (an `IfcRelAggregates`: a slab of a
    /// roof, a member of an assembly), instead of a container; its
    /// placement is relative to that element's.
    #[serde(default)]
    pub part_of: Option<u64>,
    #[serde(default)]
    pub placement: Option<Placement>,
    /// Shape items (extrusions, meshes, any geometric representation
    /// item) in the element's coordinates.
    #[serde(default)]
    pub items: Vec<u64>,
}

/// An opening cut in a host element.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct OpeningSpec {
    pub host: u64,
    #[serde(default)]
    pub name: Option<String>,
    /// Relative to the host's placement.
    #[serde(default)]
    pub placement: Option<Placement>,
    pub items: Vec<u64>,
}

/// What [`Ctx::element`] and [`Ctx::opening`] created.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ElementIds {
    pub element: u64,
    pub placement: u64,
    pub shape: Option<u64>,
    pub relation: Option<u64>,
    /// What the schema has no place for (a predefined type in IFC2X3...).
    pub notes: Vec<String>,
}

/// A colour for shape items.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ColorSpec {
    pub items: Vec<u64>,
    /// Red, green, blue from 0 to 1.
    pub color: [f64; 3],
    /// From 0 (opaque) to 1.
    #[serde(default)]
    pub transparency: f64,
    #[serde(default)]
    pub name: Option<String>,
}

/// A property set for objects.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PropertiesSpec {
    pub objects: Vec<u64>,
    pub name: String,
    /// Name to value: `true`, a number, a text, or `{"type":
    /// "IfcLengthMeasure", "value": 2.5}` for a value of a given type.
    pub properties: serde_json::Map<String, Json>,
}

/// Deserializes a CRS given as a code (number or text) or a name.
pub fn code_or_name<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<String, D::Error> {
    match Json::deserialize(d)? {
        Json::String(s) => Ok(s),
        Json::Number(n) if n.is_u64() => Ok(n.to_string()),
        other => Err(serde::de::Error::custom(format!(
            "{other} is not a CRS: give an EPSG code or a name"
        ))),
    }
}

/// Georeferencing of the project.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GeoreferenceSpec {
    /// A projected CRS of the EPSG Dataset: `EPSG:32632`, `32632` (a text
    /// or a number) or a name.
    #[serde(deserialize_with = "code_or_name")]
    pub crs: String,
    /// WGS 84 degrees of the project origin.
    pub latitude: f64,
    pub longitude: f64,
    /// Height of the project origin above the vertical datum, metres.
    #[serde(default)]
    pub height: f64,
    /// The angle from the project's Y axis to true north, degrees,
    /// counter-clockwise.
    #[serde(default)]
    pub true_north: f64,
}

/// What [`Ctx::georeference`] created.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GeoreferenceIds {
    /// `IfcProjectedCRS` (IFC4, IFC4X3), or the `ePset_ProjectedCRS`
    /// property set (IFC2X3).
    pub crs: u64,
    /// `IfcMapConversion`, or the `ePset_MapConversion` property set.
    pub conversion: u64,
    pub eastings: f64,
    pub northings: f64,
    pub x_axis_abscissa: f64,
    pub x_axis_ordinate: f64,
    pub scale: f64,
}

/// Authoring on a model: what [`Author`] keeps between calls, with the
/// model and its length unit.
#[derive(Debug)]
pub struct Ctx<'a> {
    m: &'a mut Model,
    a: &'a mut Author,
    /// Metres per project length unit.
    unit: f64,
    attrs: HashMap<String, Vec<(String, bool, String)>>,
}

fn real(v: f64) -> Value {
    Value::Real(v)
}

fn r(id: u64) -> Value {
    Value::Ref(id)
}

fn text(s: &str) -> Value {
    Value::String(s.to_string())
}

fn item(s: &str) -> Value {
    Value::Enumeration(s.to_ascii_uppercase())
}

fn typed(ty: &str, v: Value) -> Value {
    Value::Typed(ty.to_ascii_uppercase(), Box::new(v))
}

fn refs(ids: &[u64]) -> Value {
    Value::List(ids.iter().map(|&i| r(i)).collect())
}

fn finite(v: &[f64], what: &str) -> Result<()> {
    if v.iter().all(|x| x.is_finite()) {
        Ok(())
    } else {
        arg(format!("{what}: every number must be finite"))
    }
}

fn reference(v: &Value) -> Option<u64> {
    match v {
        Value::Ref(id) => Some(*id),
        _ => None,
    }
}

impl<'a> Ctx<'a> {
    pub fn new(m: &'a mut Model, a: &'a mut Author) -> Self {
        let unit = {
            let reader = ifcforge_geometry::Reader::new(m);
            ifcforge_geometry::Units::of_project(&reader).length
        };
        Ctx {
            m,
            a,
            unit: if unit.is_finite() && unit > 0.0 {
                unit
            } else {
                1.0
            },
            attrs: HashMap::new(),
        }
    }

    /// Metres per project length unit.
    pub fn unit(&self) -> f64 {
        self.unit
    }

    /// The model authored.
    pub fn model(&self) -> &Model {
        self.m
    }

    /// The model authored, to change it directly.
    pub fn model_mut(&mut self) -> &mut Model {
        self.m
    }

    /// Creates an `IfcRoot` with a new `GlobalId` (and the owner history
    /// where the schema requires one); returns its id.
    pub fn create_rooted(
        &mut self,
        entity: &str,
        name: Option<&str>,
        values: Vec<(&str, Value)>,
    ) -> Result<u64> {
        self.rooted(entity, name, values)
    }

    fn exists(&self, entity: &str) -> bool {
        self.m.entity_info(entity).is_ok()
    }

    fn explicit(&mut self, entity: &str) -> Result<&Vec<(String, bool, String)>> {
        let key = entity.to_ascii_uppercase();
        if !self.attrs.contains_key(&key) {
            let list = self
                .m
                .attributes(entity)?
                .into_iter()
                .filter(|a| matches!(a.kind, AttributeKind::Explicit(_)))
                .map(|a| (a.name, a.optional, a.ty))
                .collect();
            self.attrs.insert(key.clone(), list);
        }
        Ok(&self.attrs[&key])
    }

    fn has(&mut self, entity: &str, attribute: &str) -> bool {
        self.explicit(entity)
            .map(|l| l.iter().any(|(n, _, _)| n.eq_ignore_ascii_case(attribute)))
            .unwrap_or(false)
    }

    /// Creates `entity` with the values whose attribute it has (the others
    /// differ between schema versions and are left out). A required
    /// enumeration left out is `NOTDEFINED` where the enumeration has it.
    fn make(&mut self, entity: &str, values: Vec<(&str, Value)>) -> Result<u64> {
        let names = self.explicit(entity)?.clone();
        let mut kept: Vec<(&str, Value)> = values
            .into_iter()
            .filter(|(n, v)| {
                !matches!(v, Value::Null) && names.iter().any(|(a, _, _)| a.eq_ignore_ascii_case(n))
            })
            .collect();
        for (name, optional, ty) in &names {
            if *optional || kept.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
                continue;
            }
            if let Ok(info) = self.m.type_info(ty) {
                if let TypeKind::Enumeration(items) = info.kind {
                    if items.iter().any(|i| i.eq_ignore_ascii_case("NOTDEFINED")) {
                        kept.push((name.as_str(), item("NOTDEFINED")));
                    }
                }
            }
        }
        Ok(self.m.create(entity, &kept)?)
    }

    /// Creates an `IfcRoot`: `GlobalId`, owner history where the schema
    /// requires one, `Name`.
    fn rooted(
        &mut self,
        entity: &str,
        name: Option<&str>,
        mut values: Vec<(&str, Value)>,
    ) -> Result<u64> {
        let gid = self.a.global_id();
        values.push(("GlobalId", text(&gid)));
        if let Some(o) = self.owner_history()? {
            values.push(("OwnerHistory", r(o)));
        }
        if let Some(n) = name {
            values.push(("Name", text(n)));
        }
        self.make(entity, values)
    }

    /// The owner history of every rooted instance: required in IFC2X3,
    /// by a rule of IfcProject in IFC4, optional later, always valid.
    fn owner_history(&mut self) -> Result<Option<u64>> {
        if !self.has("IfcRoot", "OwnerHistory") {
            return Ok(None);
        }
        if let Some(o) = self.a.owner.filter(|&o| self.m.contains(o)) {
            return Ok(Some(o));
        }
        if let Some(&o) = self.m.instances_of("IfcOwnerHistory", true)?.first() {
            self.a.owner = Some(o);
            return Ok(Some(o));
        }
        let person = self.make("IfcPerson", vec![("FamilyName", text("Unknown"))])?;
        let org = self.make("IfcOrganization", vec![("Name", text("ifcforge"))])?;
        let user = self.make(
            "IfcPersonAndOrganization",
            vec![("ThePerson", r(person)), ("TheOrganization", r(org))],
        )?;
        let app = self.make(
            "IfcApplication",
            vec![
                ("ApplicationDeveloper", r(org)),
                ("Version", text(env!("CARGO_PKG_VERSION"))),
                ("ApplicationFullName", text("ifcforge")),
                ("ApplicationIdentifier", text("ifcforge")),
            ],
        )?;
        let now = self.a.now();
        let o = self.make(
            "IfcOwnerHistory",
            vec![
                ("OwningUser", r(user)),
                ("OwningApplication", r(app)),
                ("ChangeAction", item("ADDED")),
                ("LastModifiedDate", Value::Integer(now)),
                ("CreationDate", Value::Integer(now)),
            ],
        )?;
        self.a.owner = Some(o);
        Ok(Some(o))
    }

    fn point3(&mut self, p: [f64; 3]) -> Result<u64> {
        finite(&p, "point")?;
        let u = self.unit;
        self.make(
            "IfcCartesianPoint",
            vec![(
                "Coordinates",
                Value::List(p.iter().map(|v| real(v / u)).collect()),
            )],
        )
    }

    fn point2(&mut self, p: [f64; 2]) -> Result<u64> {
        finite(&p, "point")?;
        let u = self.unit;
        self.make(
            "IfcCartesianPoint",
            vec![(
                "Coordinates",
                Value::List(p.iter().map(|v| real(v / u)).collect()),
            )],
        )
    }

    fn direction(&mut self, d: &[f64]) -> Result<u64> {
        finite(d, "direction")?;
        if d.iter().all(|v| *v == 0.0) {
            return arg("a direction cannot be zero");
        }
        self.make(
            "IfcDirection",
            vec![(
                "DirectionRatios",
                Value::List(d.iter().map(|&v| real(v)).collect()),
            )],
        )
    }

    fn axis2(&mut self, p: &Placement) -> Result<u64> {
        let location = self.point3(p.location)?;
        let axis = match p.axis {
            Some(a) => r(self.direction(&a)?),
            None => Value::Null,
        };
        let refd = match p.ref_direction {
            Some(a) => r(self.direction(&a)?),
            None => Value::Null,
        };
        if axis != Value::Null && refd == Value::Null || axis == Value::Null && refd != Value::Null
        {
            return arg("give both axis and ref_direction of a placement, or neither");
        }
        self.make(
            "IfcAxis2Placement3D",
            vec![
                ("Location", r(location)),
                ("Axis", axis),
                ("RefDirection", refd),
            ],
        )
    }

    /// The `IfcObjectPlacement` of `id`: itself when it is one, else the
    /// `ObjectPlacement` of a product.
    fn placement_of(&mut self, id: u64) -> Result<Option<u64>> {
        if self.m.is_kind_of(id, "IfcObjectPlacement")? {
            return Ok(Some(id));
        }
        if self.m.is_kind_of(id, "IfcProduct")? {
            return Ok(reference(&self.m.get(id, "ObjectPlacement")?));
        }
        arg(format!("#{id} is neither a placement nor a product"))
    }

    fn local_placement(&mut self, p: &Placement, default_parent: Option<u64>) -> Result<u64> {
        let parent = if p.absolute {
            None
        } else {
            match p.relative_to {
                Some(id) => self.placement_of(id)?,
                None => default_parent,
            }
        };
        let rel = self.axis2(p)?;
        self.make(
            "IfcLocalPlacement",
            vec![
                ("PlacementRelTo", parent.map_or(Value::Null, r)),
                ("RelativePlacement", r(rel)),
            ],
        )
    }

    fn si_unit(&mut self, unit_type: &str, prefix: Option<&str>, name: &str) -> Result<u64> {
        self.make(
            "IfcSIUnit",
            vec![
                ("UnitType", item(unit_type)),
                ("Prefix", prefix.map_or(Value::Null, item)),
                ("Name", item(name)),
            ],
        )
    }

    /// A length unit of `factor` metres: an SI unit for 1 m, mm and cm,
    /// a conversion-based unit otherwise.
    fn length_unit(&mut self, factor: f64, name: &str) -> Result<u64> {
        let prefix = match factor {
            1.0 => return self.si_unit("LENGTHUNIT", None, "METRE"),
            0.001 => Some("MILLI"),
            0.01 => Some("CENTI"),
            _ => None,
        };
        if prefix.is_some() {
            return self.si_unit("LENGTHUNIT", prefix, "METRE");
        }
        let metre = self.si_unit("LENGTHUNIT", None, "METRE")?;
        let dims = self.make(
            "IfcDimensionalExponents",
            vec![
                ("LengthExponent", Value::Integer(1)),
                ("MassExponent", Value::Integer(0)),
                ("TimeExponent", Value::Integer(0)),
                ("ElectricCurrentExponent", Value::Integer(0)),
                ("ThermodynamicTemperatureExponent", Value::Integer(0)),
                ("AmountOfSubstanceExponent", Value::Integer(0)),
                ("LuminousIntensityExponent", Value::Integer(0)),
            ],
        )?;
        let factor_value = self.make(
            "IfcMeasureWithUnit",
            vec![
                ("ValueComponent", typed("IfcLengthMeasure", real(factor))),
                ("UnitComponent", r(metre)),
            ],
        )?;
        self.make(
            "IfcConversionBasedUnit",
            vec![
                ("Dimensions", r(dims)),
                ("UnitType", item("LENGTHUNIT")),
                ("Name", text(name)),
                ("ConversionFactor", r(factor_value)),
            ],
        )
    }

    /// The parent's relation of `kind` (aggregation or containment) that
    /// new children join, or a new one.
    fn join(&mut self, aggregate: bool, parent: u64, child: u64) -> Result<u64> {
        let (entity, relating, related) = if aggregate {
            ("IfcRelAggregates", "RelatingObject", "RelatedObjects")
        } else {
            (
                "IfcRelContainedInSpatialStructure",
                "RelatingStructure",
                "RelatedElements",
            )
        };
        let cached = if aggregate {
            self.a.aggregates.get(&parent).copied()
        } else {
            self.a.contained.get(&parent).copied()
        };
        let valid = |m: &Model, rel: u64| {
            m.contains(rel)
                && m.is_kind_of(rel, entity).unwrap_or(false)
                && m.get(rel, relating).ok().as_ref().and_then(reference) == Some(parent)
        };
        let mut found = cached.filter(|&rel| valid(self.m, rel));
        if found.is_none() {
            for rel in self.m.instances_of(entity, false)? {
                if valid(self.m, rel) {
                    found = Some(rel);
                    break;
                }
            }
        }
        let rel = match found {
            Some(rel) => {
                self.m.aggregate_add(rel, related, r(child))?;
                rel
            }
            None => self.rooted(
                entity,
                None,
                vec![(relating, r(parent)), (related, refs(&[child]))],
            )?,
        };
        if aggregate {
            self.a.aggregates.insert(parent, rel);
        } else {
            self.a.contained.insert(parent, rel);
        }
        Ok(rel)
    }

    /// Creates the project with its units, its model context and body
    /// subcontext, a site, a building and storeys.
    pub fn project(&mut self, spec: &ProjectSpec) -> Result<ProjectIds> {
        if let Some(&p) = self.m.instances_of("IfcProject", true)?.first() {
            return arg(format!("the model already has a project (#{p})"));
        }
        let (factor, name) = match spec.unit.as_str() {
            "m" => (1.0, "METRE"),
            "mm" => (0.001, "METRE"),
            "cm" => (0.01, "METRE"),
            "ft" => (0.3048, "FOOT"),
            "in" => (0.0254, "INCH"),
            u => return arg(format!("unit {u:?}: use m, mm, cm, ft or in")),
        };
        let owner_history = self.owner_history()?;
        let length = self.length_unit(factor, name)?;
        let area = self.si_unit("AREAUNIT", None, "SQUARE_METRE")?;
        let volume = self.si_unit("VOLUMEUNIT", None, "CUBIC_METRE")?;
        let angle = self.si_unit("PLANEANGLEUNIT", None, "RADIAN")?;
        let units = self.make(
            "IfcUnitAssignment",
            vec![("Units", refs(&[length, area, volume, angle]))],
        )?;
        self.unit = factor;
        let wcs = self.axis2(&Placement::default())?;
        let context = self.make(
            "IfcGeometricRepresentationContext",
            vec![
                ("ContextType", text("Model")),
                ("CoordinateSpaceDimension", Value::Integer(3)),
                ("Precision", real(1e-5)),
                ("WorldCoordinateSystem", r(wcs)),
            ],
        )?;
        let body = self.make(
            "IfcGeometricRepresentationSubContext",
            vec![
                ("ContextIdentifier", text("Body")),
                ("ContextType", text("Model")),
                ("ParentContext", r(context)),
                ("TargetView", item("MODEL_VIEW")),
            ],
        )?;
        let project = self.rooted(
            "IfcProject",
            Some(&spec.name),
            vec![
                ("RepresentationContexts", refs(&[context])),
                ("UnitsInContext", r(units)),
            ],
        )?;
        let mut ids = ProjectIds {
            project,
            units,
            context,
            body,
            owner_history,
            ..Default::default()
        };
        let mut parent = project;
        if !spec.site.is_empty() {
            let site = self.spatial(&SpatialSpec {
                entity: "IfcSite".into(),
                name: Some(spec.site.clone()),
                long_name: None,
                parent,
                elevation: None,
                placement: None,
                items: vec![],
                predefined_type: None,
            })?;
            ids.site = Some(site);
            parent = site;
        }
        if !spec.building.is_empty() {
            let building = self.spatial(&SpatialSpec {
                entity: "IfcBuilding".into(),
                name: Some(spec.building.clone()),
                long_name: None,
                parent,
                elevation: None,
                placement: None,
                items: vec![],
                predefined_type: None,
            })?;
            ids.building = Some(building);
            parent = building;
        }
        for s in &spec.storeys {
            ids.storeys.push(self.spatial(&SpatialSpec {
                entity: "IfcBuildingStorey".into(),
                name: Some(s.name.clone()),
                long_name: None,
                parent,
                elevation: Some(s.elevation),
                placement: None,
                items: vec![],
                predefined_type: None,
            })?);
        }
        Ok(ids)
    }

    /// Adds a spatial element (site, building, storey, space...) as a
    /// part of `parent`; returns its id.
    pub fn spatial(&mut self, spec: &SpatialSpec) -> Result<u64> {
        if !self.m.contains(spec.parent) {
            return arg(format!("parent #{} does not exist", spec.parent));
        }
        let parent_placement = if self.m.is_kind_of(spec.parent, "IfcProduct")? {
            reference(&self.m.get(spec.parent, "ObjectPlacement")?)
        } else {
            None
        };
        let placement = match &spec.placement {
            Some(p) => p.clone(),
            None => Placement {
                location: [0.0, 0.0, spec.elevation.unwrap_or(0.0)],
                ..Default::default()
            },
        };
        let lp = self.local_placement(&placement, parent_placement)?;
        let shape = self.shape(&spec.items)?;
        let values = vec![
            ("ObjectPlacement", r(lp)),
            ("CompositionType", item("ELEMENT")),
            (
                "LongName",
                spec.long_name.as_deref().map_or(Value::Null, text),
            ),
            ("Representation", shape.map_or(Value::Null, r)),
            (
                "PredefinedType",
                spec.predefined_type.as_deref().map_or(Value::Null, item),
            ),
        ];
        // The elevation is in the placement: the Elevation attribute is
        // deprecated in IFC4.3.
        if let Some(e) = spec.elevation {
            finite(&[e], "elevation")?;
        }
        let id = self.rooted(&spec.entity, spec.name.as_deref(), values)?;
        if !self.m.is_kind_of(id, "IfcProduct")? {
            self.m.delete(id)?;
            return arg(format!("{} is not a product", spec.entity));
        }
        self.join(true, spec.parent, id)?;
        Ok(id)
    }

    fn polyline(&mut self, points: &[[f64; 2]]) -> Result<u64> {
        if points.len() < 3 {
            return arg("a polygon needs at least three points");
        }
        let mut ids = Vec::with_capacity(points.len() + 1);
        for p in points {
            ids.push(self.point2(*p)?);
        }
        if points.first() != points.last() {
            ids.push(ids[0]);
        }
        self.make("IfcPolyline", vec![("Points", refs(&ids))])
    }

    fn profile(&mut self, p: &ProfileSpec) -> Result<u64> {
        let given = [
            p.rectangle.is_some(),
            p.circle.is_some(),
            p.polygon.is_some(),
            p.curve.is_some(),
        ];
        if given.iter().filter(|g| **g).count() != 1 {
            return arg("a profile is exactly one of rectangle, circle, polygon and curve");
        }
        if p.center.is_some() && p.rectangle.is_none() && p.circle.is_none() {
            return arg("a profile's center is for a rectangle or a circle");
        }
        let center = p.center.unwrap_or([0.0, 0.0]);
        if let Some(c) = p.curve {
            if !self.m.contains(c) || !self.m.is_kind_of(c, "IfcCurve")? {
                return arg(format!("profile: #{c} is not a curve"));
            }
            let name = p.name.as_deref().map_or(Value::Null, text);
            let mut inner = Vec::new();
            for h in &p.holes {
                inner.push(self.polyline(h)?);
            }
            return if inner.is_empty() {
                self.make(
                    "IfcArbitraryClosedProfileDef",
                    vec![
                        ("ProfileType", item("AREA")),
                        ("ProfileName", name),
                        ("OuterCurve", r(c)),
                    ],
                )
            } else {
                self.make(
                    "IfcArbitraryProfileDefWithVoids",
                    vec![
                        ("ProfileType", item("AREA")),
                        ("ProfileName", name),
                        ("OuterCurve", r(c)),
                        ("InnerCurves", refs(&inner)),
                    ],
                )
            };
        }
        let name = p.name.as_deref().map_or(Value::Null, text);
        let u = self.unit;
        if let Some([x, y]) = p.rectangle {
            finite(&[x, y], "rectangle")?;
            if x <= 0.0 || y <= 0.0 {
                return arg("a rectangle's sides must be positive");
            }
            let origin = self.point2(center)?;
            let pos = self.make("IfcAxis2Placement2D", vec![("Location", r(origin))])?;
            return self.make(
                "IfcRectangleProfileDef",
                vec![
                    ("ProfileType", item("AREA")),
                    ("ProfileName", name),
                    ("Position", r(pos)),
                    ("XDim", real(x / u)),
                    ("YDim", real(y / u)),
                ],
            );
        }
        if let Some(radius) = p.circle {
            finite(&[radius], "circle")?;
            if radius <= 0.0 {
                return arg("a circle's radius must be positive");
            }
            let origin = self.point2(center)?;
            let pos = self.make("IfcAxis2Placement2D", vec![("Location", r(origin))])?;
            return self.make(
                "IfcCircleProfileDef",
                vec![
                    ("ProfileType", item("AREA")),
                    ("ProfileName", name),
                    ("Position", r(pos)),
                    ("Radius", real(radius / u)),
                ],
            );
        }
        let outer = self.polyline(p.polygon.as_deref().unwrap_or_default())?;
        if p.holes.is_empty() {
            return self.make(
                "IfcArbitraryClosedProfileDef",
                vec![
                    ("ProfileType", item("AREA")),
                    ("ProfileName", name),
                    ("OuterCurve", r(outer)),
                ],
            );
        }
        let mut inner = Vec::new();
        for h in &p.holes {
            inner.push(self.polyline(h)?);
        }
        self.make(
            "IfcArbitraryProfileDefWithVoids",
            vec![
                ("ProfileType", item("AREA")),
                ("ProfileName", name),
                ("OuterCurve", r(outer)),
                ("InnerCurves", refs(&inner)),
            ],
        )
    }

    /// An `IfcExtrudedAreaSolid`; returns its id.
    pub fn extrusion(&mut self, spec: &ExtrusionSpec) -> Result<u64> {
        finite(&[spec.depth], "depth")?;
        if spec.depth <= 0.0 {
            return arg("the depth must be positive");
        }
        let profile = self.profile(&spec.profile)?;
        let position = self.axis2(&spec.position.clone().unwrap_or_default())?;
        let direction = self.direction(&spec.direction.unwrap_or([0.0, 0.0, 1.0]))?;
        let u = self.unit;
        self.make(
            "IfcExtrudedAreaSolid",
            vec![
                ("SweptArea", r(profile)),
                ("Position", r(position)),
                ("ExtrudedDirection", r(direction)),
                ("Depth", real(spec.depth / u)),
            ],
        )
    }

    /// A triangle mesh as an `IfcTriangulatedFaceSet` where the schema
    /// has it (IFC4 and later), else as an `IfcFacetedBrep` (closed) or
    /// an `IfcShellBasedSurfaceModel` (open). Returns its id.
    pub fn mesh(&mut self, spec: &MeshSpec) -> Result<u64> {
        let p = &spec.positions;
        if p.len() % 3 != 0 || p.is_empty() {
            return arg("positions are x, y, z for each vertex");
        }
        finite(p, "positions")?;
        let n = (p.len() / 3) as u32;
        if spec.indices.len() % 3 != 0 || spec.indices.is_empty() {
            return arg("indices are three for each triangle");
        }
        if let Some(i) = spec.indices.iter().find(|&&i| i >= n) {
            return arg(format!("index {i} is past the {n} vertices"));
        }
        let triangles: Vec<[u32; 3]> = spec
            .indices
            .chunks_exact(3)
            .map(|t| [t[0], t[1], t[2]])
            .filter(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2])
            .collect();
        if triangles.is_empty() {
            return arg("every triangle repeats a vertex");
        }
        let closed = spec.closed.unwrap_or_else(|| is_closed(&triangles, p));
        let u = self.unit;
        if self.exists("IfcTriangulatedFaceSet") && !spec.brep {
            let coords = Value::List(
                p.chunks_exact(3)
                    .map(|c| Value::List(c.iter().map(|v| real(v / u)).collect()))
                    .collect(),
            );
            let list = self.make("IfcCartesianPointList3D", vec![("CoordList", coords)])?;
            let index = Value::List(
                triangles
                    .iter()
                    .map(|t| Value::List(t.iter().map(|&i| Value::Integer(i as i64 + 1)).collect()))
                    .collect(),
            );
            return self.make(
                "IfcTriangulatedFaceSet",
                vec![
                    ("Coordinates", r(list)),
                    ("Closed", item(if closed { "T" } else { "F" })),
                    ("CoordIndex", index),
                ],
            );
        }
        let mut points = Vec::with_capacity(n as usize);
        for c in p.chunks_exact(3) {
            points.push(self.point3([c[0], c[1], c[2]])?);
        }
        let mut faces = Vec::with_capacity(triangles.len());
        for t in &triangles {
            let lp = self.make(
                "IfcPolyLoop",
                vec![("Polygon", refs(&t.map(|i| points[i as usize])))],
            )?;
            let bound = self.make(
                "IfcFaceOuterBound",
                vec![("Bound", r(lp)), ("Orientation", item("T"))],
            )?;
            faces.push(self.make("IfcFace", vec![("Bounds", refs(&[bound]))])?);
        }
        if closed {
            let shell = self.make("IfcClosedShell", vec![("CfsFaces", refs(&faces))])?;
            self.make("IfcFacetedBrep", vec![("Outer", r(shell))])
        } else {
            let shell = self.make("IfcOpenShell", vec![("CfsFaces", refs(&faces))])?;
            self.make(
                "IfcShellBasedSurfaceModel",
                vec![("SbsmBoundary", refs(&[shell]))],
            )
        }
    }

    /// The body representation of `items` with its product shape.
    fn shape(&mut self, items: &[u64]) -> Result<Option<u64>> {
        if items.is_empty() {
            return Ok(None);
        }
        let rep = self.representation(items)?;
        Ok(Some(self.make(
            "IfcProductDefinitionShape",
            vec![("Representations", refs(&[rep]))],
        )?))
    }

    /// An `IfcShapeRepresentation` of `items` in the body context, of a
    /// representation type the schema's rules accept for them (tried in
    /// turn). CSG primitives, which some schemas take only inside an
    /// `IfcCsgSolid`, are wrapped in one when no type takes them.
    fn representation(&mut self, items: &[u64]) -> Result<u64> {
        // The schema's function of representation types gives UNKNOWN,
        // which a rule takes as holding, for a type it does not know: only
        // the types of the schema's generation are tried. IFC4 (with
        // tessellations) added Tessellation, AdvancedBrep, AdvancedSurface,
        // Curve3D and Surface3D to those of IFC2x3.
        let ifc4 = self.exists("IfcTessellatedFaceSet");
        let types: Vec<&str> = [
            ("SweptSolid", false),
            ("AdvancedSweptSolid", false),
            ("Tessellation", true),
            ("Brep", false),
            ("AdvancedBrep", true),
            ("CSG", false),
            ("Clipping", false),
            ("SurfaceModel", false),
            ("AdvancedSurface", true),
            ("Surface3D", true),
            ("SolidModel", false),
            ("MappedRepresentation", false),
            ("Curve3D", true),
            ("GeometricCurveSet", false),
            ("GeometricSet", false),
            ("Curve2D", false),
        ]
        .iter()
        .filter(|(_, new)| ifc4 || !new)
        .map(|(t, _)| *t)
        .collect();
        let mut kinds = Vec::new();
        for &id in items {
            if !self.m.contains(id) {
                return arg(format!("shape item #{id} does not exist"));
            }
            if !self.m.is_kind_of(id, "IfcRepresentationItem")? {
                return arg(format!("#{id} is not a representation item"));
            }
            let kind = [
                ("IfcBooleanClippingResult", "Clipping"),
                ("IfcBooleanResult", "CSG"),
                ("IfcCsgPrimitive3D", "CSG"),
                ("IfcExtrudedAreaSolid", "SweptSolid"),
                ("IfcRevolvedAreaSolid", "SweptSolid"),
                ("IfcSweptAreaSolid", "AdvancedSweptSolid"),
                ("IfcSweptDiskSolid", "AdvancedSweptSolid"),
                ("IfcTessellatedFaceSet", "Tessellation"),
                ("IfcFacetedBrep", "Brep"),
                ("IfcAdvancedBrep", "AdvancedBrep"),
                ("IfcManifoldSolidBrep", "Brep"),
                ("IfcShellBasedSurfaceModel", "SurfaceModel"),
                ("IfcFaceBasedSurfaceModel", "SurfaceModel"),
                ("IfcBSplineSurface", "AdvancedSurface"),
                ("IfcSurface", "Surface3D"),
                ("IfcMappedItem", "MappedRepresentation"),
                ("IfcCsgSolid", "CSG"),
                ("IfcCurve", "Curve3D"),
            ]
            .iter()
            .find(|(e, _)| self.exists(e) && self.m.is_kind_of(id, e).unwrap_or(false))
            .map_or("SolidModel", |(_, k)| k);
            kinds.push(kind);
        }
        let guess = if kinds.iter().all(|k| *k == kinds[0]) {
            kinds[0]
        } else {
            "SolidModel"
        };
        let context = self.body_context()?;
        let rep = self.make(
            "IfcShapeRepresentation",
            vec![
                ("ContextOfItems", r(context)),
                ("RepresentationIdentifier", text("Body")),
                ("RepresentationType", text(guess)),
                ("Items", refs(items)),
            ],
        )?;
        let guess = if types.contains(&guess) {
            guess
        } else {
            "SolidModel"
        };
        let key = self.rep_key(items)?;
        if let Some(kind) = key.as_ref().and_then(|k| self.a.rep_types.get(k)).cloned() {
            self.m.set(rep, "RepresentationType", text(&kind))?;
            return Ok(rep);
        }
        if self.first_valid_type(rep, guess, &types)? {
            if let (Some(key), Value::String(kind)) = (key, self.m.get(rep, "RepresentationType")?)
            {
                self.a.rep_types.insert(key, kind);
            }
            return Ok(rep);
        }
        if self.exists("IfcCsgSolid") {
            let mut wrapped = Vec::with_capacity(items.len());
            let mut any = false;
            for &id in items {
                if self.m.is_kind_of(id, "IfcCsgPrimitive3D")?
                    || (self.m.is_kind_of(id, "IfcBooleanResult")?
                        && !self.m.is_kind_of(id, "IfcBooleanClippingResult")?)
                {
                    any = true;
                    wrapped.push(self.make("IfcCsgSolid", vec![("TreeRootExpression", r(id))])?);
                } else {
                    wrapped.push(id);
                }
            }
            if any {
                self.m.set(rep, "Items", refs(&wrapped))?;
                if self.first_valid_type(rep, "SolidModel", &types)? {
                    return Ok(rep);
                }
                self.m.set(rep, "Items", refs(items))?;
            }
        }
        // Items of kinds no one type accepts together (a clipping and a
        // mapped item): each becomes a mapped item of its own, which
        // MappedRepresentation accepts.
        if items.len() > 1 {
            let mut mapped = Vec::with_capacity(items.len());
            for &id in items {
                if self.m.is_kind_of(id, "IfcMappedItem")? {
                    mapped.push(id);
                } else {
                    let one = shapes::InstanceSpec {
                        items: vec![id],
                        ..Default::default()
                    };
                    mapped.push(self.instance(&one)?.0);
                }
            }
            self.m.set(rep, "Items", refs(&mapped))?;
            if self.first_valid_type(rep, "MappedRepresentation", &types)? {
                return Ok(rep);
            }
            self.m.set(rep, "Items", refs(items))?;
        }
        self.m.set(rep, "RepresentationType", text(guess))?;
        Ok(rep)
    }

    /// The entities of the items, sorted, when the representation types
    /// accept them by entity alone: three-dimensional items. Curves and
    /// points are also told apart by their dimension (`Curve2D`), so their
    /// type is always checked.
    fn rep_key(&self, items: &[u64]) -> Result<Option<Vec<String>>> {
        const SOLIDS: [&str; 9] = [
            "IfcSolidModel",
            "IfcBooleanResult",
            "IfcCsgPrimitive3D",
            "IfcHalfSpaceSolid",
            "IfcMappedItem",
            "IfcTessellatedItem",
            "IfcShellBasedSurfaceModel",
            "IfcFaceBasedSurfaceModel",
            "IfcSurface",
        ];
        let mut key = Vec::with_capacity(items.len());
        for &id in items {
            let mut solid = false;
            for e in SOLIDS {
                if self.exists(e) && self.m.is_kind_of(id, e)? {
                    solid = true;
                    break;
                }
            }
            if !solid {
                return Ok(None);
            }
            key.push(self.m.entity_name(id)?.to_string());
        }
        key.sort();
        key.dedup();
        Ok(Some(key))
    }

    /// The rules of a representation that fail with representation type
    /// `kind`.
    fn failing(&mut self, rep: u64, kind: &str) -> Result<Vec<String>> {
        self.m.set(rep, "RepresentationType", text(kind))?;
        let v = self.m.validate_instance(rep)?;
        let mut out: Vec<String> = v
            .rules
            .map(|r| {
                r.failures
                    .into_iter()
                    .filter(|f| f.id == Some(rep))
                    .map(|f| format!("{}.{}", f.declared_in, f.rule))
                    .collect()
            })
            .unwrap_or_default();
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// Sets the representation type, `first` then `others`, that the
    /// schema's rules accept for the items; false when none does. A
    /// representation not yet used by a product breaks rules whatever its
    /// type: the type that breaks only those is the one.
    fn first_valid_type(&mut self, rep: u64, first: &str, others: &[&str]) -> Result<bool> {
        if self.failing(rep, first)?.is_empty() {
            return Ok(true);
        }
        let kinds: Vec<&str> = std::iter::once(first)
            .chain(others.iter().copied().filter(|k| *k != first))
            .collect();
        let mut fails = Vec::with_capacity(kinds.len());
        for k in &kinds {
            fails.push(self.failing(rep, k)?);
        }
        let all_same = fails.iter().all(|f| *f == fails[0]);
        if all_same {
            return Ok(false);
        }
        let common: Vec<String> = fails[0]
            .iter()
            .filter(|r| fails.iter().all(|f| f.contains(r)))
            .cloned()
            .collect();
        for (k, f) in kinds.iter().zip(&fails) {
            if *f == common {
                self.m.set(rep, "RepresentationType", text(k))?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The `Body` subcontext, else the 3D model context.
    fn body_context(&mut self) -> Result<u64> {
        let mut model = None;
        for id in self
            .m
            .instances_of("IfcGeometricRepresentationContext", true)?
        {
            let ident = match self.m.get(id, "ContextIdentifier")? {
                Value::String(s) => s,
                _ => String::new(),
            };
            if self
                .m
                .is_kind_of(id, "IfcGeometricRepresentationSubContext")?
            {
                if ident.eq_ignore_ascii_case("Body") {
                    return Ok(id);
                }
            } else if model.is_none() {
                let ty = match self.m.get(id, "ContextType")? {
                    Value::String(s) => s,
                    _ => String::new(),
                };
                if ty.eq_ignore_ascii_case("Model") {
                    model = Some(id);
                }
            }
        }
        model.map_or_else(
            || arg("the model has no 3D model context: create a project first"),
            Ok,
        )
    }

    /// The only storey, else the only building, else the only site.
    fn default_container(&mut self) -> Result<u64> {
        for entity in ["IfcBuildingStorey", "IfcBuilding", "IfcSite"] {
            let found = self.m.instances_of(entity, true)?;
            match found.len() {
                0 => continue,
                1 => return Ok(found[0]),
                n => {
                    return arg(format!(
                        "the model has {n} instances of {entity}: give the container"
                    ));
                }
            }
        }
        arg("the model has no spatial structure: create a project first, or give the container")
    }

    fn product(
        &mut self,
        entity: &str,
        name: Option<&str>,
        mut values: Vec<(&'static str, Value)>,
        placement: &Placement,
        parent_placement: Option<u64>,
        items: &[u64],
    ) -> Result<ElementIds> {
        let lp = self.local_placement(placement, parent_placement)?;
        let shape = self.shape(items)?;
        values.push(("ObjectPlacement", r(lp)));
        values.push(("Representation", shape.map_or(Value::Null, r)));
        let id = self.rooted(entity, name, values)?;
        if !self.m.is_kind_of(id, "IfcProduct")? {
            self.m.delete(id)?;
            return arg(format!("{entity} is not a product"));
        }
        Ok(ElementIds {
            element: id,
            placement: lp,
            shape,
            relation: None,
            notes: Vec::new(),
        })
    }

    /// Creates a product contained in a spatial element (or part of it,
    /// for a spatial element such as a space).
    pub fn element(&mut self, spec: &ElementSpec) -> Result<ElementIds> {
        let container = match (spec.part_of, spec.container) {
            (Some(p), _) if self.m.contains(p) && self.m.is_kind_of(p, "IfcObject")? => p,
            (Some(p), _) => return arg(format!("#{p} is not an object to be a part of")),
            (None, Some(c)) if self.m.contains(c) => c,
            (None, Some(c)) => return arg(format!("container #{c} does not exist")),
            (None, None) => self.default_container()?,
        };
        let container_placement = self.placement_of(container)?;
        let mut values = vec![
            (
                "Description",
                spec.description.as_deref().map_or(Value::Null, text),
            ),
            (
                "ObjectType",
                spec.object_type.as_deref().map_or(Value::Null, text),
            ),
        ];
        // Some entities require a name (IfcBuildingElementProxy in IFC2X3):
        // without one, the entity's name without its prefix.
        let default_name = spec
            .entity
            .strip_prefix("Ifc")
            .unwrap_or(&spec.entity)
            .to_string();
        let mut notes = Vec::new();
        if let Some(t) = spec.predefined_type.as_deref() {
            if self.has(&spec.entity, "PredefinedType") {
                values.push(("PredefinedType", item(t)));
            } else {
                notes.push(format!(
                    "{} has no PredefinedType in this schema: {t} not written",
                    spec.entity
                ));
            }
        }
        let mut ids = self.product(
            &spec.entity,
            Some(spec.name.as_deref().unwrap_or(&default_name)),
            values,
            &spec.placement.clone().unwrap_or_default(),
            container_placement,
            &spec.items,
        )?;
        ids.notes = notes;
        let spatial = ["IfcSpatialElement", "IfcSpatialStructureElement"]
            .iter()
            .any(|e| self.exists(e) && self.m.is_kind_of(ids.element, e).unwrap_or(false));
        let aggregate = spatial || spec.part_of.is_some();
        ids.relation = Some(self.join(aggregate, container, ids.element)?);
        Ok(ids)
    }

    /// Creates an `IfcOpeningElement` voiding `host`.
    pub fn opening(&mut self, spec: &OpeningSpec) -> Result<ElementIds> {
        if !self.m.contains(spec.host) || !self.m.is_kind_of(spec.host, "IfcElement")? {
            return arg(format!("host #{} is not an element", spec.host));
        }
        let host_placement = self.placement_of(spec.host)?;
        let mut ids = self.product(
            "IfcOpeningElement",
            spec.name.as_deref(),
            vec![],
            &spec.placement.clone().unwrap_or_default(),
            host_placement,
            &spec.items,
        )?;
        ids.relation = Some(self.rooted(
            "IfcRelVoidsElement",
            None,
            vec![
                ("RelatingBuildingElement", r(spec.host)),
                ("RelatedOpeningElement", r(ids.element)),
            ],
        )?);
        Ok(ids)
    }

    /// Fills `opening` with `element` (a door or a window); returns the
    /// `IfcRelFillsElement`.
    pub fn fill(&mut self, opening: u64, element: u64) -> Result<u64> {
        if !self.m.contains(opening) || !self.m.is_kind_of(opening, "IfcOpeningElement")? {
            return arg(format!("#{opening} is not an opening"));
        }
        if !self.m.contains(element) || !self.m.is_kind_of(element, "IfcElement")? {
            return arg(format!("#{element} is not an element"));
        }
        self.rooted(
            "IfcRelFillsElement",
            None,
            vec![
                ("RelatingOpeningElement", r(opening)),
                ("RelatedBuildingElement", r(element)),
            ],
        )
    }

    /// Colours shape items; returns the `IfcStyledItem`s.
    pub fn color(&mut self, spec: &ColorSpec) -> Result<Vec<u64>> {
        finite(&spec.color, "color")?;
        if spec.color.iter().any(|c| !(0.0..=1.0).contains(c)) {
            return arg("colour components go from 0 to 1");
        }
        if !(0.0..=1.0).contains(&spec.transparency) {
            return arg("the transparency goes from 0 to 1");
        }
        for &i in &spec.items {
            if !self.m.contains(i) || !self.m.is_kind_of(i, "IfcRepresentationItem")? {
                return arg(format!("#{i} is not a representation item"));
            }
        }
        let [red, green, blue] = spec.color;
        let rgb = self.make(
            "IfcColourRgb",
            vec![
                ("Red", real(red)),
                ("Green", real(green)),
                ("Blue", real(blue)),
            ],
        )?;
        let shading =
            if self.has("IfcSurfaceStyleShading", "Transparency") || spec.transparency == 0.0 {
                self.make(
                    "IfcSurfaceStyleShading",
                    vec![
                        ("SurfaceColour", r(rgb)),
                        ("Transparency", real(spec.transparency)),
                    ],
                )?
            } else {
                self.make(
                    "IfcSurfaceStyleRendering",
                    vec![
                        ("SurfaceColour", r(rgb)),
                        ("Transparency", real(spec.transparency)),
                        ("ReflectanceMethod", item("NOTDEFINED")),
                    ],
                )?
            };
        let style = self.make(
            "IfcSurfaceStyle",
            vec![
                ("Name", spec.name.as_deref().map_or(Value::Null, text)),
                ("Side", item("BOTH")),
                ("Styles", refs(&[shading])),
            ],
        )?;
        // IFC2X3 styles go through an IfcPresentationStyleAssignment.
        let styles_ty = self
            .m
            .attributes("IfcStyledItem")?
            .into_iter()
            .find(|a| a.name.eq_ignore_ascii_case("Styles"))
            .map(|a| a.ty)
            .unwrap_or_default();
        let assigned = if styles_ty.contains("IfcPresentationStyleAssignment") {
            self.make(
                "IfcPresentationStyleAssignment",
                vec![("Styles", refs(&[style]))],
            )?
        } else {
            style
        };
        let mut out = Vec::new();
        for &i in &spec.items {
            out.push(self.make(
                "IfcStyledItem",
                vec![("Item", r(i)), ("Styles", refs(&[assigned]))],
            )?);
        }
        Ok(out)
    }

    /// A value given as JSON, as a property's `NominalValue`.
    fn property_value(&mut self, name: &str, v: &Json) -> Result<Value> {
        Ok(match v {
            Json::Null => Value::Null,
            Json::Bool(b) => typed("IfcBoolean", item(if *b { "T" } else { "F" })),
            Json::Number(n) if n.is_i64() => {
                typed("IfcInteger", Value::Integer(n.as_i64().unwrap_or(0)))
            }
            Json::Number(n) => typed("IfcReal", real(n.as_f64().unwrap_or(0.0))),
            Json::String(s) => typed("IfcLabel", text(s)),
            Json::Object(o) => {
                let (Some(Json::String(ty)), Some(inner)) = (o.get("type"), o.get("value")) else {
                    return arg(format!(
                        "property {name}: give {{\"type\": ..., \"value\": ...}}"
                    ));
                };
                let base = self.base_type(ty)?;
                let inner = match (base.as_str(), inner) {
                    ("INTEGER", Json::Number(n)) if n.is_i64() => {
                        Value::Integer(n.as_i64().unwrap_or(0))
                    }
                    ("REAL" | "NUMBER", Json::Number(n)) => real(n.as_f64().unwrap_or(0.0)),
                    ("BOOLEAN" | "LOGICAL", Json::Bool(b)) => item(if *b { "T" } else { "F" }),
                    ("STRING", Json::String(s)) => text(s),
                    _ => return arg(format!("property {name}: {inner} is not a value of {ty}")),
                };
                typed(ty, inner)
            }
            Json::Array(_) => return arg(format!("property {name}: lists are not supported")),
        })
    }

    /// The simple type a defined type is built on: `INTEGER`, `REAL`...
    fn base_type(&self, ty: &str) -> Result<String> {
        let mut name = ty.to_string();
        for _ in 0..16 {
            let info = self
                .m
                .type_info(&name)
                .map_err(|_| Error::Argument(format!("{ty} is not a type of the schema")))?;
            match info.kind {
                TypeKind::Defined(t) => {
                    // `STRING(255)`, `REAL`, `IfcLengthMeasure`...
                    let base: String = t
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect::<String>()
                        .to_ascii_uppercase();
                    if matches!(
                        base.as_str(),
                        "INTEGER" | "REAL" | "NUMBER" | "BOOLEAN" | "LOGICAL" | "STRING"
                    ) {
                        return Ok(base);
                    }
                    name = t
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                }
                _ => return arg(format!("{ty} is not a simple value type")),
            }
        }
        arg(format!("{ty} is not a simple value type"))
    }

    /// A property set for `objects`; returns the set and the relation.
    pub fn properties(&mut self, spec: &PropertiesSpec) -> Result<(u64, u64)> {
        if spec.objects.is_empty() {
            return arg("give the objects the properties are for");
        }
        for &o in &spec.objects {
            if !self.m.contains(o) || !self.m.is_kind_of(o, "IfcObjectDefinition")? {
                return arg(format!("#{o} is not an object definition"));
            }
        }
        let mut props = Vec::new();
        for (name, v) in &spec.properties {
            let value = self.property_value(name, v)?;
            props.push(self.make(
                "IfcPropertySingleValue",
                vec![("Name", text(name)), ("NominalValue", value)],
            )?);
        }
        if props.is_empty() {
            return arg("a property set needs at least one property");
        }
        self.property_set(&spec.objects, &spec.name, props)
    }

    fn property_set(&mut self, objects: &[u64], name: &str, props: Vec<u64>) -> Result<(u64, u64)> {
        let set = self.rooted(
            "IfcPropertySet",
            Some(name),
            vec![("HasProperties", refs(&props))],
        )?;
        let rel = self.rooted(
            "IfcRelDefinesByProperties",
            None,
            vec![
                ("RelatedObjects", refs(objects)),
                ("RelatingPropertyDefinition", r(set)),
            ],
        )?;
        Ok((set, rel))
    }

    /// Georeferences the project on a projected CRS of the EPSG Dataset:
    /// `IfcProjectedCRS` and `IfcMapConversion` (IFC4 and later), or the
    /// `ePset_ProjectedCRS` and `ePset_MapConversion` property sets of the
    /// project (IFC2X3); the site's reference latitude, longitude and
    /// elevation; the context's true north.
    pub fn georeference(&mut self, spec: &GeoreferenceSpec) -> Result<GeoreferenceIds> {
        finite(
            &[spec.latitude, spec.longitude, spec.height, spec.true_north],
            "georeference",
        )?;
        let c = lookup_crs(&spec.crs).ok_or_else(|| {
            Error::Argument(format!(
                "no EPSG coordinate reference system is named {:?}",
                spec.crs
            ))
        })?;
        let rad = spec.true_north.to_radians();
        let north = [-rad.sin(), rad.cos()];
        let site = ifcforge_crs::Site {
            lat: spec.latitude,
            lon: spec.longitude,
            height: spec.height,
            true_north: north,
        };
        let mc = ifcforge_crs::map_conversion(&c, &site, self.unit)
            .map_err(|e| Error::Argument(e.to_string()))?;
        let project = *self
            .m
            .instances_of("IfcProject", true)?
            .first()
            .ok_or_else(|| Error::Argument("the model has no project: create one first".into()))?;
        let context = match self.m.get(project, "RepresentationContexts")? {
            Value::List(l) => l
                .iter()
                .filter_map(reference)
                .find(|&c| {
                    !self
                        .m
                        .is_kind_of(c, "IfcGeometricRepresentationSubContext")
                        .unwrap_or(true)
                })
                .ok_or_else(|| {
                    Error::Argument("the project has no representation context".into())
                })?,
            _ => return arg("the project has no representation context"),
        };
        if rad != 0.0 {
            let d = self.direction(&north)?;
            self.m.set(context, "TrueNorth", r(d))?;
        }
        let horizontal = c.horizontal().unwrap_or(c);
        let datum = c.geodetic_datum().map(|d| format!("EPSG:{}", d.code));
        let vertical = (c.vertical != 0)
            .then(|| ifcforge_crs::crs(c.vertical).map(|v| format!("EPSG:{}", v.base)))
            .flatten();
        let mut ids = GeoreferenceIds {
            eastings: mc.eastings,
            northings: mc.northings,
            x_axis_abscissa: mc.x_axis_abscissa,
            x_axis_ordinate: mc.x_axis_ordinate,
            scale: mc.scale,
            ..Default::default()
        };
        if self.exists("IfcMapConversion") {
            for existing in self.m.instances_of("IfcCoordinateOperation", true)? {
                if self.m.get(existing, "SourceCRS")?.eq(&r(context)) {
                    return arg(format!(
                        "the project is already georeferenced (#{existing})"
                    ));
                }
            }
            let crs_unit = horizontal.length_unit().unwrap_or(1.0);
            let map_unit = self.length_unit(
                crs_unit,
                if crs_unit == 0.3048 {
                    "FOOT"
                } else {
                    "US SURVEY FOOT"
                },
            )?;
            ids.crs = self.make(
                "IfcProjectedCRS",
                vec![
                    ("Name", text(&c.id())),
                    ("Description", text(c.name)),
                    ("GeodeticDatum", datum.as_deref().map_or(Value::Null, text)),
                    (
                        "VerticalDatum",
                        vertical.as_deref().map_or(Value::Null, text),
                    ),
                    ("MapUnit", r(map_unit)),
                ],
            )?;
            ids.conversion = self.make(
                "IfcMapConversion",
                vec![
                    ("SourceCRS", r(context)),
                    ("TargetCRS", r(ids.crs)),
                    ("Eastings", real(mc.eastings)),
                    ("Northings", real(mc.northings)),
                    ("OrthogonalHeight", real(mc.orthogonal_height)),
                    ("XAxisAbscissa", real(mc.x_axis_abscissa)),
                    ("XAxisOrdinate", real(mc.x_axis_ordinate)),
                    (
                        "Scale",
                        if mc.scale == 1.0 {
                            Value::Null
                        } else {
                            real(mc.scale)
                        },
                    ),
                ],
            )?;
        } else {
            let label = |s: &str| typed("IfcLabel", text(s));
            let mut crs_props = vec![
                ("Name", label(&c.id())),
                ("Description", typed("IfcText", text(c.name))),
            ];
            if let Some(d) = &datum {
                crs_props.push(("GeodeticDatum", typed("IfcIdentifier", text(d))));
            }
            if let Some(v) = &vertical {
                crs_props.push(("VerticalDatum", typed("IfcIdentifier", text(v))));
            }
            let mut props = Vec::new();
            for (n, v) in crs_props {
                props.push(self.make(
                    "IfcPropertySingleValue",
                    vec![("Name", text(n)), ("NominalValue", v)],
                )?);
            }
            ids.crs = self
                .property_set(&[project], "ePset_ProjectedCRS", props)?
                .0;
            let conv = [
                ("Eastings", typed("IfcLengthMeasure", real(mc.eastings))),
                ("Northings", typed("IfcLengthMeasure", real(mc.northings))),
                (
                    "OrthogonalHeight",
                    typed("IfcLengthMeasure", real(mc.orthogonal_height)),
                ),
                ("XAxisAbscissa", typed("IfcReal", real(mc.x_axis_abscissa))),
                ("XAxisOrdinate", typed("IfcReal", real(mc.x_axis_ordinate))),
                ("Scale", typed("IfcReal", real(mc.scale))),
            ];
            let mut props = Vec::new();
            for (n, v) in conv {
                props.push(self.make(
                    "IfcPropertySingleValue",
                    vec![("Name", text(n)), ("NominalValue", v)],
                )?);
            }
            ids.conversion = self
                .property_set(&[project], "ePset_MapConversion", props)?
                .0;
        }
        if let Some(&s) = self.m.instances_of("IfcSite", true)?.first() {
            let compound = |d: f64| {
                Value::List(
                    ifcforge_crs::to_compound(d)
                        .iter()
                        .map(|&v| Value::Integer(v))
                        .collect(),
                )
            };
            self.m.set(s, "RefLatitude", compound(spec.latitude))?;
            self.m.set(s, "RefLongitude", compound(spec.longitude))?;
            self.m
                .set(s, "RefElevation", real(spec.height / self.unit))?;
        }
        Ok(ids)
    }
}

/// A CRS by code (`32632`), `EPSG:32632`, URN or name.
fn lookup_crs(name: &str) -> Option<ifcforge_crs::Crs> {
    let t = name.trim();
    if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
        return ifcforge_crs::lookup(&format!("EPSG:{t}"));
    }
    ifcforge_crs::lookup(t)
}

/// Whether every edge of the triangles is shared by exactly two, vertices
/// at the same position being one (as the buildingSMART rule GEM001
/// counts them: a mesh whose vertices are repeated for its normals may
/// still be closed, two closed parts touching along an edge are not).
fn is_closed(triangles: &[[u32; 3]], positions: &[f64]) -> bool {
    let mut same: HashMap<[u64; 3], u32> = HashMap::new();
    let canon: Vec<u32> = positions
        .chunks_exact(3)
        .enumerate()
        .map(|(i, c)| {
            let key = [c[0], c[1], c[2]].map(|v| (v + 0.0).to_bits());
            *same.entry(key).or_insert(i as u32)
        })
        .collect();
    let at = |i: u32| canon.get(i as usize).copied().unwrap_or(i);
    // Each oriented edge once, its opposite once: every edge shared by two
    // triangles of consistent orientation.
    let mut edges: HashMap<(u32, u32), u32> = HashMap::with_capacity(triangles.len() * 3);
    for t in triangles {
        for k in 0..3 {
            let (a, b) = (at(t[k]), at(t[(k + 1) % 3]));
            if a == b {
                return false;
            }
            *edges.entry((a, b)).or_default() += 1;
        }
    }
    edges
        .iter()
        .all(|(&(a, b), &c)| c == 1 && edges.get(&(b, a)) == Some(&1))
}

fn parse<T: for<'de> Deserialize<'de>>(op: &str, json: &str) -> Result<T> {
    let text = if json.trim().is_empty() { "{}" } else { json };
    serde_json::from_str(text).map_err(|e| Error::Argument(format!("{op}: {e}")))
}

fn element_json(ids: &ElementIds) -> Json {
    json!({
        "element": ids.element,
        "placement": ids.placement,
        "shape": ids.shape,
        "relation": ids.relation,
        "notes": ids.notes,
    })
}

/// Runs the authoring operation `op` with its arguments as JSON; returns
/// the ids it created as JSON. The operations: `setup`, `project`,
/// `spatial`, `extrusion`, `mesh`, `element`, `opening`, `fill`, `color`,
/// `properties`, `georeference` (see `docs/authoring.md`).
/// Every operation of [`run`].
pub const OPERATIONS: [&str; 34] = [
    "setup",
    "project",
    "spatial",
    "element",
    "opening",
    "fill",
    "color",
    "properties",
    "georeference",
    "extrusion",
    "revolution",
    "sweep",
    "pipe",
    "box",
    "cylinder",
    "cone",
    "sphere",
    "pyramid",
    "mesh",
    "brep",
    "polyline",
    "circle",
    "nurbsCurve",
    "compositeCurve",
    "nurbsSurface",
    "advancedBrep",
    "transform",
    "boolean",
    "halfSpace",
    "clip",
    "instance",
    "tessellate",
    "measure",
    "itemMesh",
];

pub fn run(model: &mut Model, author: &mut Author, op: &str, json: &str) -> Result<Json> {
    if op == "setup" {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Setup {
            #[serde(default)]
            seed: Option<String>,
            #[serde(default)]
            time: Option<i64>,
        }
        let s: Setup = parse(op, json)?;
        if let Some(seed) = s.seed {
            let hex: String = seed.chars().filter(|c| !c.is_whitespace()).collect();
            if hex.is_empty() || hex.len() > 32 {
                return arg("setup: the seed is 1 to 32 hexadecimal digits");
            }
            let v = u128::from_str_radix(&hex, 16).map_err(|_| {
                Error::Argument("setup: the seed is 1 to 32 hexadecimal digits".into())
            })?;
            author.seed(v);
        }
        if let Some(t) = s.time {
            author.set_time(t);
        }
        return Ok(json!({}));
    }
    let mut c = Ctx::new(model, author);
    Ok(match op {
        "project" => {
            let ids = c.project(&parse(op, json)?)?;
            json!({
                "project": ids.project,
                "units": ids.units,
                "context": ids.context,
                "body": ids.body,
                "site": ids.site,
                "building": ids.building,
                "storeys": ids.storeys,
                "ownerHistory": ids.owner_history,
            })
        }
        "spatial" => json!({ "element": c.spatial(&parse(op, json)?)? }),
        "extrusion" => json!({ "item": c.extrusion(&parse(op, json)?)? }),
        "mesh" => json!({ "item": c.mesh(&parse(op, json)?)? }),
        "element" => element_json(&c.element(&parse(op, json)?)?),
        "opening" => element_json(&c.opening(&parse(op, json)?)?),
        "fill" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Fill {
                opening: u64,
                element: u64,
            }
            let f: Fill = parse(op, json)?;
            json!({ "relation": c.fill(f.opening, f.element)? })
        }
        "color" => json!({ "styles": c.color(&parse(op, json)?)? }),
        "properties" => {
            let (set, relation) = c.properties(&parse(op, json)?)?;
            json!({ "set": set, "relation": relation })
        }
        "box" | "cylinder" | "cone" | "sphere" | "pyramid" => {
            json!({ "item": c.primitive(op, &parse(op, json)?)? })
        }
        "revolution" => json!({ "item": c.revolution(&parse(op, json)?)? }),
        "sweep" => json!({ "item": c.sweep(&parse(op, json)?)? }),
        "pipe" => json!({ "item": c.pipe(&parse(op, json)?)? }),
        "polyline" => json!({ "item": c.polyline_curve(&parse(op, json)?)? }),
        "circle" => json!({ "item": c.circle(&parse(op, json)?)? }),
        "compositeCurve" => json!({ "item": c.composite(&parse(op, json)?)? }),
        "nurbsCurve" => {
            let mut notes = Vec::new();
            let id = c.nurbs_curve(&parse(op, json)?, &mut notes)?;
            json!({ "item": id, "notes": notes })
        }
        "nurbsSurface" => {
            let mut notes = Vec::new();
            let id = c.nurbs_surface(&parse(op, json)?, &mut notes)?;
            json!({ "item": id, "notes": notes })
        }
        "brep" => json!({ "item": c.brep(&parse(op, json)?)? }),
        "advancedBrep" => {
            let mut notes = Vec::new();
            let id = c.advanced_brep(&parse(op, json)?, &mut notes)?;
            json!({ "item": id, "notes": notes })
        }
        "transform" => json!({ "item": c.transform(&parse(op, json)?)? }),
        "boolean" => json!({ "item": c.boolean(&parse(op, json)?)? }),
        "halfSpace" => json!({ "item": c.half_space(&parse(op, json)?)? }),
        "clip" => {
            let (item, half) = c.clip(&parse(op, json)?)?;
            json!({ "item": item, "halfSpace": half })
        }
        "instance" => {
            let (item, map) = c.instance(&parse(op, json)?)?;
            json!({ "item": item, "map": map })
        }
        "tessellate" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Tessellate {
                item: u64,
                #[serde(default)]
                brep: bool,
            }
            let t: Tessellate = parse(op, json)?;
            json!({ "item": c.tessellate(t.item, t.brep)? })
        }
        "measure" | "itemMesh" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct One {
                item: u64,
            }
            let t: One = parse(op, json)?;
            if op == "measure" {
                c.measure(t.item)?
            } else {
                shapes::mesh_json(&c.evaluate(t.item)?)
            }
        }
        "georeference" => {
            let g = c.georeference(&parse(op, json)?)?;
            json!({
                "crs": g.crs,
                "conversion": g.conversion,
                "eastings": g.eastings,
                "northings": g.northings,
                "xAxisAbscissa": g.x_axis_abscissa,
                "xAxisOrdinate": g.x_axis_ordinate,
                "scale": g.scale,
            })
        }
        _ => {
            return arg(format!(
                "unknown operation {op:?}: {}",
                OPERATIONS.join(", ")
            ));
        }
    })
}
