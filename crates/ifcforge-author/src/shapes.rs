// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Geometry from primitives: CSG primitives, revolved and swept solids,
//! pipes, curves (polylines, circles and arcs, NURBS, composite curves),
//! NURBS surfaces, faceted and advanced breps, transformations, Booleans,
//! clipping, mapped instances, and the evaluation of any item (its mesh,
//! volume, area, bounds and centroid) by the geometry engine.
//!
//! Every operation creates representation items in the model, so what is
//! built stays exact and editable in IFC: a Boolean is an
//! `IfcBooleanResult` of its operands, a NURBS surface an
//! `IfcBSplineSurfaceWithKnots`. Where the schema lacks an entity (NURBS
//! in IFC2X3), the geometry is written as the nearest one the schema has
//! (polylines, faceted breps) and a note says so.

use std::collections::HashMap;

use ifcforge_geometry::{Coordinates, Engine, Mesh, Options};
use ifcforge_model::{TypeKind, Value};
use serde::Deserialize;
use serde_json::{Value as Json, json};

use crate::{Ctx, Error, Placement, ProfileSpec, Result, arg, finite, item, r, real, refs, typed};

/// A CSG primitive: `box` (size `[x, y, z]`, from the origin), `cylinder`
/// and `cone` (radius, height, base centred on the origin, along Z),
/// `sphere` (radius, centred), `pyramid` (size `[x, y]`, height).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PrimitiveSpec {
    pub size: Option<Vec<f64>>,
    pub radius: Option<f64>,
    pub height: Option<f64>,
    pub position: Option<Placement>,
}

/// An axis in a profile's plane.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Axis2Spec {
    #[serde(default)]
    pub location: [f64; 2],
    pub direction: [f64; 2],
}

/// A profile revolved about an axis of its plane.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RevolutionSpec {
    pub profile: ProfileSpec,
    pub axis: Axis2Spec,
    /// Degrees; a full turn when not given.
    #[serde(default)]
    pub angle: Option<f64>,
    #[serde(default)]
    pub position: Option<Placement>,
}

/// A profile swept along a 3D curve.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SweepSpec {
    pub profile: ProfileSpec,
    pub path: u64,
    /// A direction the profile's X axis keeps facing; chosen when not given.
    #[serde(default)]
    pub fixed_reference: Option<[f64; 3]>,
    #[serde(default)]
    pub position: Option<Placement>,
}

/// A disk swept along a curve: a pipe, hollow with `innerRadius`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PipeSpec {
    pub path: u64,
    pub radius: f64,
    #[serde(default)]
    pub inner_radius: Option<f64>,
}

/// Points in 2D or 3D, metres.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolylineSpec {
    pub points: Vec<Vec<f64>>,
    #[serde(default)]
    pub closed: bool,
}

/// A circle, or an arc from `start` to `end` (degrees, anticlockwise).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CircleSpec {
    pub radius: f64,
    /// `[x, y]` for a curve in a plane, `[x, y, z]` for one in space.
    #[serde(default)]
    pub center: Option<Vec<f64>>,
    /// The normal of a circle in space; `[0, 0, 1]` when not given.
    #[serde(default)]
    pub normal: Option<[f64; 3]>,
    #[serde(default)]
    pub start: Option<f64>,
    #[serde(default)]
    pub end: Option<f64>,
}

/// A NURBS curve: control points in 2D or 3D, the full knot vector
/// (`points + degree + 1` values; clamped and uniform when not given),
/// weights (a rational curve when given).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NurbsCurveSpec {
    pub degree: usize,
    pub points: Vec<Vec<f64>>,
    #[serde(default)]
    pub knots: Option<Vec<f64>>,
    #[serde(default)]
    pub weights: Option<Vec<f64>>,
}

/// Curves joined end to start.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CompositeSpec {
    pub segments: Vec<u64>,
}

/// A NURBS surface: rows of control points along U, each along V.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NurbsSurfaceSpec {
    /// `[u, v]`.
    pub degree: [usize; 2],
    pub points: Vec<Vec<[f64; 3]>>,
    #[serde(default)]
    pub knots_u: Option<Vec<f64>>,
    #[serde(default)]
    pub knots_v: Option<Vec<f64>>,
    #[serde(default)]
    pub weights: Option<Vec<Vec<f64>>>,
}

/// A planar face: its outer boundary and holes, metres.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FaceSpec {
    pub outer: Vec<[f64; 3]>,
    #[serde(default)]
    pub holes: Vec<Vec<[f64; 3]>>,
}

/// A faceted brep from planar faces.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BrepSpec {
    pub faces: Vec<FaceSpec>,
    /// Whether the faces enclose a volume; found from the edges when not given.
    #[serde(default)]
    pub closed: Option<bool>,
}

/// A closed solid bounded by surfaces (from `nurbsSurface`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AdvancedBrepSpec {
    pub faces: Vec<u64>,
}

/// A rotation of `angle` degrees about `axis` through `center`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RotateSpec {
    #[serde(default = "z_axis")]
    pub axis: [f64; 3],
    pub angle: f64,
    #[serde(default)]
    pub center: [f64; 3],
}

fn z_axis() -> [f64; 3] {
    [0.0, 0.0, 1.0]
}

/// A uniform scale about `center`, then a rotation, then a translation.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Motion {
    pub translate: Option<[f64; 3]>,
    pub rotate: Option<RotateSpec>,
    pub scale: Option<f64>,
    /// The centre of the scale; the rotation has its own.
    pub center: Option<[f64; 3]>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TransformSpec {
    pub item: u64,
    #[serde(flatten)]
    pub motion: Motion,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BooleanSpec {
    /// `difference`, `union` or `intersection`.
    pub op: String,
    pub first: u64,
    pub second: u64,
}

/// A plane through `location` with its `normal`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PlaneSpec {
    pub location: [f64; 3],
    pub normal: [f64; 3],
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ClipSpec {
    pub item: u64,
    pub location: [f64; 3],
    /// What is on this side of the plane is removed.
    pub normal: [f64; 3],
}

/// A mapped copy of items (`IfcMappedItem`), sharing their definition.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct InstanceSpec {
    pub items: Vec<u64>,
    /// An `IfcRepresentationMap` from an earlier `instance`.
    pub map: Option<u64>,
    #[serde(flatten)]
    pub motion: Motion,
}

/// Rotation, uniform scale and translation, in project units.
#[derive(Debug, Clone, Copy)]
struct Affine {
    rot: [[f64; 3]; 3],
    scale: f64,
    /// p' = rot * (scale * (p - c)) + c + t, with c and t folded in here.
    offset: [f64; 3],
}

impl Affine {
    fn point(&self, p: [f64; 3]) -> [f64; 3] {
        let q = mul(
            &self.rot,
            [p[0] * self.scale, p[1] * self.scale, p[2] * self.scale],
        );
        [
            q[0] + self.offset[0],
            q[1] + self.offset[1],
            q[2] + self.offset[2],
        ]
    }

    fn direction(&self, d: [f64; 3]) -> [f64; 3] {
        mul(&self.rot, d)
    }

    fn rotates(&self) -> bool {
        let id = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        (0..3).any(|i| (0..3).any(|j| (self.rot[i][j] - id[i][j]).abs() > 1e-15))
    }
}

fn mul(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm(a: [f64; 3]) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

fn unit3(a: [f64; 3], what: &str) -> Result<[f64; 3]> {
    finite(&a, what)?;
    let n = norm(a);
    if n < 1e-12 {
        return arg(format!("{what} cannot be zero"));
    }
    Ok([a[0] / n, a[1] / n, a[2] / n])
}

/// A direction perpendicular to `n` (unit).
fn perpendicular(n: [f64; 3]) -> [f64; 3] {
    let other = if n[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let x = cross(other, n);
    let l = norm(x);
    let x = cross(n, [x[0] / l, x[1] / l, x[2] / l]);
    let l = norm(x);
    [x[0] / l, x[1] / l, x[2] / l]
}

/// The rotation of `angle` radians about the unit `axis` (Rodrigues).
fn rotation(axis: [f64; 3], angle: f64) -> [[f64; 3]; 3] {
    let (s, c) = angle.sin_cos();
    let [x, y, z] = axis;
    let t = 1.0 - c;
    [
        [t * x * x + c, t * x * y - s * z, t * x * z + s * y],
        [t * x * y + s * z, t * y * y + c, t * y * z - s * x],
        [t * x * z - s * y, t * y * z + s * x, t * z * z + c],
    ]
}

/// The knot vector of `n` control points: the one given (checked), else
/// clamped and uniform.
fn knot_vector(n: usize, degree: usize, given: Option<&[f64]>) -> Result<Vec<f64>> {
    if degree == 0 || degree > 25 {
        return arg("the degree is from 1 to 25");
    }
    if n < degree + 1 {
        return arg(format!(
            "a degree {degree} NURBS needs at least {} control points",
            degree + 1
        ));
    }
    let k = match given {
        Some(k) => {
            finite(k, "knots")?;
            if k.len() != n + degree + 1 {
                return arg(format!(
                    "{} knots for {n} control points of degree {degree}: expected {}",
                    k.len(),
                    n + degree + 1
                ));
            }
            if k.windows(2).any(|w| w[1] < w[0]) || k[degree] >= k[n] {
                return arg("knots must not decrease, and must span a range");
            }
            k.to_vec()
        }
        None => {
            let inner = n - degree - 1;
            let mut k = vec![0.0; degree + 1];
            for i in 1..=inner {
                k.push(i as f64 / (inner + 1) as f64);
            }
            k.extend(std::iter::repeat_n(1.0, degree + 1));
            k
        }
    };
    Ok(k)
}

/// Distinct knots and their multiplicities.
fn compress(k: &[f64]) -> (Vec<f64>, Vec<i64>) {
    let mut knots: Vec<f64> = Vec::new();
    let mut mult: Vec<i64> = Vec::new();
    for &v in k {
        if knots.last() == Some(&v) {
            *mult.last_mut().unwrap_or(&mut 0) += 1;
        } else {
            knots.push(v);
            mult.push(1);
        }
    }
    (knots, mult)
}

fn expand(knots: &[f64], mult: &[i64]) -> Vec<f64> {
    knots
        .iter()
        .zip(mult)
        .flat_map(|(k, m)| std::iter::repeat_n(*k, (*m).max(0) as usize))
        .collect()
}

/// The non-zero B-spline basis functions at `t`: the span and the
/// `degree + 1` values (The NURBS Book, A2.2).
fn basis(k: &[f64], degree: usize, n: usize, t: f64) -> (usize, Vec<f64>) {
    let mut span = degree;
    while span < n - 1 && t >= k[span + 1] {
        span += 1;
    }
    let mut out = vec![0.0; degree + 1];
    let mut left = vec![0.0; degree + 1];
    let mut right = vec![0.0; degree + 1];
    out[0] = 1.0;
    for j in 1..=degree {
        left[j] = t - k[span + 1 - j];
        right[j] = k[span + j] - t;
        let mut saved = 0.0;
        for r in 0..j {
            let d = right[r + 1] + left[j - r];
            let tmp = if d == 0.0 { 0.0 } else { out[r] / d };
            out[r] = saved + right[r + 1] * tmp;
            saved = left[j - r] * tmp;
        }
        out[j] = saved;
    }
    (span, out)
}

/// A NURBS surface for sampling (control points in any unit).
struct Patch {
    du: usize,
    dv: usize,
    ku: Vec<f64>,
    kv: Vec<f64>,
    p: Vec<Vec<[f64; 3]>>,
    w: Vec<Vec<f64>>,
}

impl Patch {
    fn range(&self) -> ([f64; 2], [f64; 2]) {
        let (nu, nv) = (self.p.len(), self.p[0].len());
        (
            [self.ku[self.du], self.ku[nu]],
            [self.kv[self.dv], self.kv[nv]],
        )
    }

    fn eval(&self, u: f64, v: f64) -> [f64; 3] {
        let (nu, nv) = (self.p.len(), self.p[0].len());
        let (su, bu) = basis(&self.ku, self.du, nu, u);
        let (sv, bv) = basis(&self.kv, self.dv, nv, v);
        let mut acc = [0.0; 4];
        for (a, nu_) in bu.iter().enumerate() {
            let i = su - self.du + a;
            for (b, nv_) in bv.iter().enumerate() {
                let j = sv - self.dv + b;
                let f = nu_ * nv_ * self.w[i][j];
                acc[0] += f * self.p[i][j][0];
                acc[1] += f * self.p[i][j][1];
                acc[2] += f * self.p[i][j][2];
                acc[3] += f;
            }
        }
        if acc[3] == 0.0 {
            return self.p[0][0];
        }
        [acc[0] / acc[3], acc[1] / acc[3], acc[2] / acc[3]]
    }

    /// A grid of points, `steps + 1` each way.
    fn grid(&self, steps: usize) -> Vec<Vec<[f64; 3]>> {
        let (ru, rv) = self.range();
        (0..=steps)
            .map(|i| {
                let u = ru[0] + (ru[1] - ru[0]) * i as f64 / steps as f64;
                (0..=steps)
                    .map(|j| {
                        let v = rv[0] + (rv[1] - rv[0]) * j as f64 / steps as f64;
                        self.eval(u, v)
                    })
                    .collect()
            })
            .collect()
    }
}

fn logical(b: bool) -> Value {
    item(if b { "T" } else { "F" })
}

fn reals(v: &[f64]) -> Value {
    Value::List(v.iter().map(|&x| real(x)).collect())
}

fn ints(v: &[i64]) -> Value {
    Value::List(v.iter().map(|&x| Value::Integer(x)).collect())
}

fn number(v: f64) -> Json {
    serde_json::Number::from_f64(v).map_or(Json::Null, Json::Number)
}

const LENGTHS: [&str; 3] = [
    "IFCLENGTHMEASURE",
    "IFCPOSITIVELENGTHMEASURE",
    "IFCNONNEGATIVELENGTHMEASURE",
];

/// Whether an attribute type (`IfcLengthMeasure`, `LIST [1:3] OF
/// IfcLengthMeasure`) holds lengths.
fn is_length(ty: &str) -> bool {
    let base = ty.rsplit(' ').next().unwrap_or(ty).to_ascii_uppercase();
    LENGTHS.contains(&base.as_str())
}

fn coords(v: &Value) -> Option<Vec<f64>> {
    match v {
        Value::List(l) => l
            .iter()
            .map(|x| match x {
                Value::Real(f) => Some(*f),
                Value::Integer(i) => Some(*i as f64),
                _ => None,
            })
            .collect(),
        _ => None,
    }
}

/// How a copied value is changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Mode {
    /// In the item's coordinates: points moved, directions turned, lengths
    /// scaled.
    Full,
    /// In a frame of its own (a profile, an extrusion direction): lengths
    /// and coordinates scaled only.
    Scale,
}

impl Ctx<'_> {
    fn angle_unit(&self) -> f64 {
        let reader = ifcforge_geometry::Reader::new(self.m);
        let a = ifcforge_geometry::Units::of_project(&reader).angle;
        if a.is_finite() && a > 0.0 { a } else { 1.0 }
    }

    /// Degrees in the project's plane angle unit.
    fn degrees(&self, d: f64) -> f64 {
        d.to_radians() / self.angle_unit()
    }

    /// Whether `id` is a kind of `entity`; false when the schema has no
    /// such entity.
    fn kind(&self, id: u64, entity: &str) -> Result<bool> {
        if !self.exists(entity) {
            return Ok(false);
        }
        Ok(self.m.is_kind_of(id, entity)?)
    }

    fn need_item(&mut self, id: u64, what: &str) -> Result<()> {
        if !self.m.contains(id) {
            return arg(format!("{what} #{id} does not exist"));
        }
        if !self.kind(id, "IfcRepresentationItem")? {
            return arg(format!("{what} #{id} is not a representation item"));
        }
        Ok(())
    }

    fn placement3(&mut self, p: &Option<Placement>) -> Result<u64> {
        self.axis2(&p.clone().unwrap_or_default())
    }

    /// Whether `id` is a value of the SELECT type `select` (true when the
    /// schema has no such type).
    fn fits(&mut self, id: u64, select: &str) -> Result<bool> {
        let Ok(info) = self.m.type_info(select) else {
            return Ok(true);
        };
        let TypeKind::Select(members) = info.kind else {
            return Ok(true);
        };
        for m in members {
            if self.exists(&m) && self.kind(id, &m)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// A CSG primitive.
    pub fn primitive(&mut self, kind: &str, s: &PrimitiveSpec) -> Result<u64> {
        let u = self.unit;
        let positive = |v: Option<f64>, what: &str| -> Result<f64> {
            match v {
                Some(x) if x.is_finite() && x > 0.0 => Ok(x),
                Some(_) => arg(format!("{kind}: {what} must be positive")),
                None => arg(format!("{kind}: give the {what}")),
            }
        };
        let size = |n: usize| -> Result<Vec<f64>> {
            match &s.size {
                Some(v) if v.len() == n && v.iter().all(|x| x.is_finite() && *x > 0.0) => {
                    Ok(v.clone())
                }
                _ => arg(format!("{kind}: size is {n} positive lengths")),
            }
        };
        let (entity, mut values): (&str, Vec<(&str, Value)>) = match kind {
            "box" => {
                let v = size(3)?;
                (
                    "IfcBlock",
                    vec![
                        ("XLength", real(v[0] / u)),
                        ("YLength", real(v[1] / u)),
                        ("ZLength", real(v[2] / u)),
                    ],
                )
            }
            "pyramid" => {
                let v = size(2)?;
                let h = positive(s.height, "height")?;
                (
                    "IfcRectangularPyramid",
                    vec![
                        ("XLength", real(v[0] / u)),
                        ("YLength", real(v[1] / u)),
                        ("Height", real(h / u)),
                    ],
                )
            }
            "cylinder" => {
                let (rad, h) = (positive(s.radius, "radius")?, positive(s.height, "height")?);
                (
                    "IfcRightCircularCylinder",
                    vec![("Radius", real(rad / u)), ("Height", real(h / u))],
                )
            }
            "cone" => {
                let (rad, h) = (positive(s.radius, "radius")?, positive(s.height, "height")?);
                (
                    "IfcRightCircularCone",
                    vec![("BottomRadius", real(rad / u)), ("Height", real(h / u))],
                )
            }
            "sphere" => {
                let rad = positive(s.radius, "radius")?;
                ("IfcSphere", vec![("Radius", real(rad / u))])
            }
            _ => return arg(format!("unknown primitive {kind:?}")),
        };
        let position = self.placement3(&s.position)?;
        values.push(("Position", r(position)));
        self.make(entity, values)
    }

    /// An `IfcRevolvedAreaSolid`.
    pub fn revolution(&mut self, s: &RevolutionSpec) -> Result<u64> {
        let angle = s.angle.unwrap_or(360.0);
        finite(&[angle], "angle")?;
        if angle <= 0.0 || angle > 360.0 {
            return arg("revolution: the angle is more than 0 and at most 360 degrees");
        }
        finite(&s.axis.location, "axis location")?;
        let [dx, dy] = s.axis.direction;
        if !(dx.is_finite() && dy.is_finite()) || dx.hypot(dy) < 1e-12 {
            return arg("revolution: the axis direction cannot be zero");
        }
        let profile = self.profile(&s.profile)?;
        let position = self.placement3(&s.position)?;
        let [lx, ly] = s.axis.location;
        let location = self.point3([lx, ly, 0.0])?;
        let direction = self.direction(&[dx, dy, 0.0])?;
        let axis = self.make(
            "IfcAxis1Placement",
            vec![("Location", r(location)), ("Axis", r(direction))],
        )?;
        let a = self.degrees(angle);
        self.make(
            "IfcRevolvedAreaSolid",
            vec![
                ("SweptArea", r(profile)),
                ("Position", r(position)),
                ("Axis", r(axis)),
                ("Angle", real(a)),
            ],
        )
    }

    /// A curve's parameter range as the schema writes it, for the curves
    /// whose range is plain (polylines, composite curves, trimmed curves).
    fn parameter_range(&mut self, curve: u64) -> Result<Option<(f64, f64)>> {
        if self.kind(curve, "IfcPolyline")? {
            if let Value::List(p) = self.m.get(curve, "Points")? {
                return Ok(Some((0.0, p.len().saturating_sub(1) as f64)));
            }
        }
        if self.kind(curve, "IfcCompositeCurve")? {
            if let Value::List(s) = self.m.get(curve, "Segments")? {
                return Ok(Some((0.0, s.len() as f64)));
            }
        }
        if self.kind(curve, "IfcTrimmedCurve")? {
            let param = |v: Value| -> Option<f64> {
                let Value::List(l) = v else { return None };
                l.iter().find_map(|x| match x {
                    Value::Typed(t, b) if t.eq_ignore_ascii_case("IfcParameterValue") => {
                        match **b {
                            Value::Real(f) => Some(f),
                            Value::Integer(i) => Some(i as f64),
                            _ => None,
                        }
                    }
                    _ => None,
                })
            };
            let a = param(self.m.get(curve, "Trim1")?);
            let b = param(self.m.get(curve, "Trim2")?);
            if let (Some(a), Some(b)) = (a, b) {
                return Ok(Some((a, b)));
            }
        }
        Ok(None)
    }

    fn need_curve(&mut self, id: u64, what: &str) -> Result<()> {
        if !self.m.contains(id) || !self.kind(id, "IfcCurve")? {
            return arg(format!("{what}: #{id} is not a curve"));
        }
        Ok(())
    }

    /// An `IfcSweptDiskSolid`.
    pub fn pipe(&mut self, s: &PipeSpec) -> Result<u64> {
        self.need_curve(s.path, "pipe")?;
        finite(&[s.radius], "radius")?;
        if s.radius <= 0.0 {
            return arg("pipe: the radius must be positive");
        }
        if let Some(i) = s.inner_radius {
            if !(i.is_finite() && i > 0.0 && i < s.radius) {
                return arg("pipe: the inner radius is between 0 and the radius");
            }
        }
        let u = self.unit;
        let mut values = vec![
            ("Directrix", r(s.path)),
            ("Radius", real(s.radius / u)),
            (
                "InnerRadius",
                s.inner_radius.map_or(Value::Null, |i| real(i / u)),
            ),
        ];
        // IFC2X3 requires the range of the curve.
        let required = self
            .explicit("IfcSweptDiskSolid")?
            .iter()
            .any(|(n, optional, _)| n.eq_ignore_ascii_case("StartParam") && !optional);
        if required {
            let Some((a, b)) = self.parameter_range(s.path)? else {
                return arg(
                    "pipe: in this schema the path must be a polyline, a composite or a trimmed curve",
                );
            };
            values.push(("StartParam", real(a)));
            values.push(("EndParam", real(b)));
        }
        self.make("IfcSweptDiskSolid", values)
    }

    /// An `IfcFixedReferenceSweptAreaSolid` (IFC4 and later).
    pub fn sweep(&mut self, s: &SweepSpec) -> Result<u64> {
        self.need_curve(s.path, "sweep")?;
        if !self.exists("IfcFixedReferenceSweptAreaSolid") {
            return arg(
                "sweep: this schema has no IfcFixedReferenceSweptAreaSolid (IFC4 and later); use pipe, or an extrusion",
            );
        }
        let reference = match s.fixed_reference {
            Some(d) => unit3(d, "fixedReference")?,
            None => {
                // Up, unless the path starts upright.
                let engine = Engine::new(&*self.m, Options::default());
                let tangent = engine
                    .reader()
                    .inst(s.path)
                    .and_then(|i| engine.curve(&i))
                    .map(|c| {
                        let (a, _) = c.range();
                        c.tangent(a)
                    });
                match tangent {
                    Ok(t) if t.z.abs() > 0.9 * (t.x * t.x + t.y * t.y + t.z * t.z).sqrt() => {
                        [1.0, 0.0, 0.0]
                    }
                    _ => [0.0, 0.0, 1.0],
                }
            }
        };
        let profile = self.profile(&s.profile)?;
        let position = self.placement3(&s.position)?;
        let fixed = self.direction(&reference)?;
        self.make(
            "IfcFixedReferenceSweptAreaSolid",
            vec![
                ("SweptArea", r(profile)),
                ("Position", r(position)),
                ("Directrix", r(s.path)),
                ("FixedReference", r(fixed)),
            ],
        )
    }

    fn points(&mut self, pts: &[Vec<f64>], what: &str) -> Result<(Vec<u64>, usize)> {
        let dim = pts.first().map_or(0, Vec::len);
        if !(dim == 2 || dim == 3) || pts.iter().any(|p| p.len() != dim) {
            return arg(format!("{what}: points are all [x, y] or all [x, y, z]"));
        }
        let mut ids = Vec::with_capacity(pts.len());
        for p in pts {
            ids.push(if dim == 2 {
                self.point2([p[0], p[1]])?
            } else {
                self.point3([p[0], p[1], p[2]])?
            });
        }
        Ok((ids, dim))
    }

    /// An `IfcPolyline`.
    pub fn polyline_curve(&mut self, s: &PolylineSpec) -> Result<u64> {
        if s.points.len() < 2 {
            return arg("polyline: at least two points");
        }
        let (mut ids, _) = self.points(&s.points, "polyline")?;
        if s.closed && s.points.first() != s.points.last() {
            ids.push(ids[0]);
        }
        self.make("IfcPolyline", vec![("Points", refs(&ids))])
    }

    /// An `IfcCircle`, or an arc of one (`IfcTrimmedCurve`).
    pub fn circle(&mut self, s: &CircleSpec) -> Result<u64> {
        finite(&[s.radius], "radius")?;
        if s.radius <= 0.0 {
            return arg("circle: the radius must be positive");
        }
        let center = s.center.clone().unwrap_or_else(|| vec![0.0, 0.0]);
        let position = match center.len() {
            2 => {
                if s.normal.is_some() {
                    return arg(
                        "circle: a normal is for a circle in space, with a centre [x, y, z]",
                    );
                }
                let p = self.point2([center[0], center[1]])?;
                self.make("IfcAxis2Placement2D", vec![("Location", r(p))])?
            }
            3 => {
                let n = unit3(s.normal.unwrap_or([0.0, 0.0, 1.0]), "normal")?;
                self.axis2(&Placement {
                    location: [center[0], center[1], center[2]],
                    axis: Some(n),
                    ref_direction: Some(perpendicular(n)),
                    ..Placement::default()
                })?
            }
            _ => return arg("circle: the centre is [x, y] or [x, y, z]"),
        };
        let u = self.unit;
        let circle = self.make(
            "IfcCircle",
            vec![("Position", r(position)), ("Radius", real(s.radius / u))],
        )?;
        match (s.start, s.end) {
            (None, None) => Ok(circle),
            (Some(a), Some(b)) => {
                finite(&[a, b], "arc angles")?;
                let (a, b) = (self.degrees(a), self.degrees(b));
                let trim = |v: f64| Value::List(vec![typed("IfcParameterValue", real(v))]);
                self.make(
                    "IfcTrimmedCurve",
                    vec![
                        ("BasisCurve", r(circle)),
                        ("Trim1", trim(a)),
                        ("Trim2", trim(b)),
                        ("SenseAgreement", logical(true)),
                        ("MasterRepresentation", item("PARAMETER")),
                    ],
                )
            }
            _ => arg("circle: an arc needs both start and end"),
        }
    }

    /// An `IfcBSplineCurveWithKnots` (rational with weights), or a
    /// polyline through it where the schema has none.
    pub fn nurbs_curve(&mut self, s: &NurbsCurveSpec, notes: &mut Vec<String>) -> Result<u64> {
        let n = s.points.len();
        let k = knot_vector(n, s.degree, s.knots.as_deref())?;
        for p in &s.points {
            finite(p, "points")?;
        }
        if let Some(w) = &s.weights {
            finite(w, "weights")?;
            if w.len() != n || w.iter().any(|x| *x <= 0.0) {
                return arg("nurbsCurve: one positive weight per control point");
            }
        }
        let rational = s
            .weights
            .as_ref()
            .is_some_and(|w| w.iter().any(|x| (*x - 1.0).abs() > 0.0));
        let entity = if rational {
            "IfcRationalBSplineCurveWithKnots"
        } else {
            "IfcBSplineCurveWithKnots"
        };
        if !self.exists(entity) {
            // Sampled into a polyline.
            let dim = s.points.first().map_or(0, Vec::len);
            if !(dim == 2 || dim == 3) || s.points.iter().any(|p| p.len() != dim) {
                return arg("nurbsCurve: points are all [x, y] or all [x, y, z]");
            }
            let w = s.weights.clone().unwrap_or_else(|| vec![1.0; n]);
            let patch = Patch {
                du: s.degree,
                dv: 0,
                ku: k.clone(),
                kv: vec![0.0, 1.0],
                p: s.points
                    .iter()
                    .map(|p| vec![[p[0], p[1], if dim == 3 { p[2] } else { 0.0 }]])
                    .collect(),
                w: w.iter().map(|x| vec![*x]).collect(),
            };
            let steps = ((n - s.degree) * 16).clamp(16, 4096);
            let (a, b) = (k[s.degree], k[n]);
            let pts: Vec<Vec<f64>> = (0..=steps)
                .map(|i| {
                    let p = patch.eval(a + (b - a) * i as f64 / steps as f64, 0.0);
                    p[..dim].to_vec()
                })
                .collect();
            notes.push(format!(
                "{entity} is not in this schema: the curve is written as a polyline of {} points",
                pts.len()
            ));
            return self.polyline_curve(&PolylineSpec {
                points: pts,
                closed: false,
            });
        }
        let (ids, _) = self.points(&s.points, "nurbsCurve")?;
        let (knots, mult) = compress(&k);
        let closed = s.points.first() == s.points.last();
        let mut values = vec![
            ("Degree", Value::Integer(s.degree as i64)),
            ("ControlPointsList", refs(&ids)),
            ("CurveForm", item("UNSPECIFIED")),
            ("ClosedCurve", logical(closed)),
            ("SelfIntersect", item("U")),
            ("KnotMultiplicities", ints(&mult)),
            ("Knots", reals(&knots)),
            ("KnotSpec", item("UNSPECIFIED")),
        ];
        if rational {
            values.push((
                "WeightsData",
                reals(s.weights.as_deref().unwrap_or_default()),
            ));
        }
        self.make(entity, values)
    }

    /// An `IfcCompositeCurve` of curves joined end to start.
    pub fn composite(&mut self, s: &CompositeSpec) -> Result<u64> {
        if s.segments.is_empty() {
            return arg("compositeCurve: give its segments");
        }
        let mut segments = Vec::new();
        for &c in &s.segments {
            self.need_curve(c, "compositeCurve")?;
            segments.push(self.make(
                "IfcCompositeCurveSegment",
                vec![
                    ("Transition", item("CONTINUOUS")),
                    ("SameSense", logical(true)),
                    ("ParentCurve", r(c)),
                ],
            )?);
        }
        self.make(
            "IfcCompositeCurve",
            vec![
                ("Segments", refs(&segments)),
                ("SelfIntersect", logical(false)),
            ],
        )
    }

    fn patch_of(s: &NurbsSurfaceSpec) -> Result<Patch> {
        let nu = s.points.len();
        let nv = s.points.first().map_or(0, Vec::len);
        if nu < 2 || nv < 2 || s.points.iter().any(|row| row.len() != nv) {
            return arg("nurbsSurface: points are rows of equal length, at least 2 by 2");
        }
        for row in &s.points {
            for p in row {
                finite(p, "points")?;
            }
        }
        let ku = knot_vector(nu, s.degree[0], s.knots_u.as_deref())?;
        let kv = knot_vector(nv, s.degree[1], s.knots_v.as_deref())?;
        let w = match &s.weights {
            Some(w) => {
                if w.len() != nu || w.iter().any(|row| row.len() != nv) {
                    return arg("nurbsSurface: one weight per control point, in the same rows");
                }
                for row in w {
                    finite(row, "weights")?;
                    if row.iter().any(|x| *x <= 0.0) {
                        return arg("nurbsSurface: weights must be positive");
                    }
                }
                w.clone()
            }
            None => vec![vec![1.0; nv]; nu],
        };
        Ok(Patch {
            du: s.degree[0],
            dv: s.degree[1],
            ku,
            kv,
            p: s.points.clone(),
            w,
        })
    }

    /// An `IfcBSplineSurfaceWithKnots` (rational with weights), or a
    /// faceted surface where the schema has none.
    pub fn nurbs_surface(&mut self, s: &NurbsSurfaceSpec, notes: &mut Vec<String>) -> Result<u64> {
        let patch = Self::patch_of(s)?;
        let rational = patch.w.iter().flatten().any(|x| (*x - 1.0).abs() > 0.0);
        let entity = if rational {
            "IfcRationalBSplineSurfaceWithKnots"
        } else {
            "IfcBSplineSurfaceWithKnots"
        };
        if !self.exists(entity) {
            let (positions, indices) = grid_mesh(&patch, 24);
            notes.push(format!(
                "{entity} is not in this schema: the surface is written as {} triangles",
                indices.len() / 3
            ));
            return self.mesh(&crate::MeshSpec {
                positions,
                indices,
                closed: Some(false),
                brep: false,
            });
        }
        let mut rows = Vec::new();
        for row in &s.points {
            let mut ids = Vec::new();
            for p in row {
                ids.push(self.point3(*p)?);
            }
            rows.push(refs(&ids));
        }
        let (uk, um) = compress(&patch.ku);
        let (vk, vm) = compress(&patch.kv);
        let nu = s.points.len();
        let u_closed = s.points[0] == s.points[nu - 1];
        let v_closed = s.points.iter().all(|row| row.first() == row.last());
        let mut values = vec![
            ("UDegree", Value::Integer(s.degree[0] as i64)),
            ("VDegree", Value::Integer(s.degree[1] as i64)),
            ("ControlPointsList", Value::List(rows)),
            ("SurfaceForm", item("UNSPECIFIED")),
            ("UClosed", logical(u_closed)),
            ("VClosed", logical(v_closed)),
            ("SelfIntersect", item("U")),
            ("UMultiplicities", ints(&um)),
            ("VMultiplicities", ints(&vm)),
            ("UKnots", reals(&uk)),
            ("VKnots", reals(&vk)),
            ("KnotSpec", item("UNSPECIFIED")),
        ];
        if rational {
            values.push((
                "WeightsData",
                Value::List(patch.w.iter().map(|row| reals(row)).collect()),
            ));
        }
        self.make(entity, values)
    }

    /// A faceted brep from planar faces with holes (`IfcFacetedBrep`), or
    /// an open surface model.
    pub fn brep(&mut self, s: &BrepSpec) -> Result<u64> {
        if s.faces.is_empty() {
            return arg("brep: give its faces");
        }
        // Shared vertices, so that faces meeting at an edge share it.
        let mut points: HashMap<[u64; 3], u64> = HashMap::new();
        let mut edges: HashMap<(u64, u64), i32> = HashMap::new();
        let mut faces = Vec::new();
        for (fi, f) in s.faces.iter().enumerate() {
            let mut loops = vec![f.outer.clone()];
            loops.extend(f.holes.iter().cloned());
            let mut bounds = Vec::new();
            let normal = newell(&f.outer);
            if norm(normal) < 1e-12 {
                return arg(format!("brep: face {fi} has no area"));
            }
            for (li, lp) in loops.iter().enumerate() {
                let mut lp = lp.clone();
                if lp.len() > 1 && lp.first() == lp.last() {
                    lp.pop();
                }
                if lp.len() < 3 {
                    return arg(format!(
                        "brep: face {fi} has a boundary of fewer than three points"
                    ));
                }
                // Holes run the other way round.
                let n = newell(&lp);
                let same = n[0] * normal[0] + n[1] * normal[1] + n[2] * normal[2] > 0.0;
                if (li > 0) == same {
                    lp.reverse();
                }
                let mut ids = Vec::with_capacity(lp.len());
                for p in &lp {
                    finite(p, "faces")?;
                    let key = p.map(f64::to_bits);
                    let id = match points.get(&key) {
                        Some(&id) => id,
                        None => {
                            let id = self.point3(*p)?;
                            points.insert(key, id);
                            id
                        }
                    };
                    ids.push(id);
                }
                for i in 0..ids.len() {
                    let (a, b) = (ids[i], ids[(i + 1) % ids.len()]);
                    *edges.entry((a.min(b), a.max(b))).or_default() += 1;
                }
                let poly = self.make("IfcPolyLoop", vec![("Polygon", refs(&ids))])?;
                let entity = if li == 0 {
                    "IfcFaceOuterBound"
                } else {
                    "IfcFaceBound"
                };
                bounds.push(self.make(
                    entity,
                    vec![("Bound", r(poly)), ("Orientation", logical(true))],
                )?);
            }
            faces.push(self.make("IfcFace", vec![("Bounds", refs(&bounds))])?);
        }
        let closed = s.closed.unwrap_or_else(|| edges.values().all(|&n| n == 2));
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

    /// The patch of an `IfcBSplineSurfaceWithKnots` of the model, in
    /// project units, with its control point ids.
    fn read_patch(&mut self, id: u64) -> Result<(Patch, Vec<Vec<u64>>)> {
        if !self.kind(id, "IfcBSplineSurfaceWithKnots")? {
            return arg(format!(
                "advancedBrep: #{id} is not a B-spline surface with knots"
            ));
        }
        let int = |v: Value| match v {
            Value::Integer(i) => Ok(i as usize),
            _ => arg(format!("#{id}: a degree is not an integer")),
        };
        let du = int(self.m.get(id, "UDegree")?)?;
        let dv = int(self.m.get(id, "VDegree")?)?;
        let list_f = |v: Value| {
            coords(&v).ok_or_else(|| Error::Argument(format!("#{id}: knots are not numbers")))
        };
        let list_i = |v: Value| -> Result<Vec<i64>> {
            match v {
                Value::List(l) => l
                    .iter()
                    .map(|x| match x {
                        Value::Integer(i) => Ok(*i),
                        _ => arg(format!("#{id}: a multiplicity is not an integer")),
                    })
                    .collect(),
                _ => arg(format!("#{id}: multiplicities are not a list")),
            }
        };
        let ku = expand(
            &list_f(self.m.get(id, "UKnots")?)?,
            &list_i(self.m.get(id, "UMultiplicities")?)?,
        );
        let kv = expand(
            &list_f(self.m.get(id, "VKnots")?)?,
            &list_i(self.m.get(id, "VMultiplicities")?)?,
        );
        let Value::List(rows) = self.m.get(id, "ControlPointsList")? else {
            return arg(format!("#{id}: no control points"));
        };
        let mut ids = Vec::new();
        let mut pts = Vec::new();
        for row in rows {
            let Value::List(row) = row else {
                return arg(format!("#{id}: control points are not rows"));
            };
            let mut ri = Vec::new();
            let mut rp = Vec::new();
            for p in row {
                let Value::Ref(pid) = p else {
                    return arg(format!("#{id}: a control point is not a reference"));
                };
                let c = coords(&self.m.get(pid, "Coordinates")?).unwrap_or_default();
                if c.len() != 3 {
                    return arg(format!("#{id}: control point #{pid} is not in 3D"));
                }
                ri.push(pid);
                rp.push([c[0], c[1], c[2]]);
            }
            ids.push(ri);
            pts.push(rp);
        }
        let (nu, nv) = (pts.len(), pts.first().map_or(0, Vec::len));
        let w = if self.kind(id, "IfcRationalBSplineSurfaceWithKnots")? {
            match self.m.get(id, "WeightsData")? {
                Value::List(rows) => rows
                    .iter()
                    .map(|row| coords(row).unwrap_or_default())
                    .collect(),
                _ => vec![vec![1.0; nv]; nu],
            }
        } else {
            vec![vec![1.0; nv]; nu]
        };
        if nu < 2
            || nv < 2
            || ku.len() != nu + du + 1
            || kv.len() != nv + dv + 1
            || w.len() != nu
            || w.iter().any(|row| row.len() != nv)
        {
            return arg(format!(
                "#{id}: its knots, weights and control points do not agree"
            ));
        }
        Ok((
            Patch {
                du,
                dv,
                ku,
                kv,
                p: pts,
                w,
            },
            ids,
        ))
    }

    /// A closed `IfcAdvancedBrep` bounded by B-spline surfaces whose edges
    /// meet: each boundary curve shared by two surfaces becomes one edge,
    /// and the faces are oriented outward. Where the schema has no
    /// advanced brep, the surfaces' meshes are joined into a faceted one.
    pub fn advanced_brep(&mut self, s: &AdvancedBrepSpec, notes: &mut Vec<String>) -> Result<u64> {
        if s.faces.is_empty() {
            return arg("advancedBrep: give its faces (surfaces from nurbsSurface)");
        }
        for &f in &s.faces {
            self.need_item(f, "advancedBrep: face")?;
        }
        if !self.exists("IfcAdvancedBrep") {
            let mut mesh = Mesh::default();
            for &f in &s.faces {
                mesh.append(&self.evaluate(f)?);
            }
            mesh.compact();
            mesh.close_within(1e-6);
            mesh.compact();
            if mesh.is_empty() || mesh.open_edge_count() > 0 {
                return arg("advancedBrep: the surfaces do not enclose a volume");
            }
            mesh.orient_outward();
            notes.push(format!(
                "IfcAdvancedBrep is not in this schema: the solid is written as a faceted brep of {} triangles",
                mesh.triangles.len()
            ));
            let (positions, indices) = mesh_arrays(&mesh);
            return self.mesh(&crate::MeshSpec {
                positions,
                indices,
                closed: Some(true),
                brep: true,
            });
        }
        let mut patches = Vec::new();
        for &f in &s.faces {
            let (p, ids) = self.read_patch(f)?;
            if p.ku[..=p.du].iter().any(|k| *k != p.ku[0])
                || p.kv[..=p.dv].iter().any(|k| *k != p.kv[0])
                || p.ku[p.ku.len() - p.du - 1..]
                    .iter()
                    .any(|k| *k != p.ku[p.ku.len() - 1])
                || p.kv[p.kv.len() - p.dv - 1..]
                    .iter()
                    .any(|k| *k != p.kv[p.kv.len() - 1])
            {
                return arg(format!(
                    "advancedBrep: the knots of #{f} are not clamped, so its edges are not its boundary control points"
                ));
            }
            patches.push((f, p, ids));
        }
        // The four sides of each face, anticlockwise in its parameters:
        // (control point ids, weights, true when along U).
        type Side = (Vec<u64>, Vec<f64>, bool);
        let key_of = |m: &ifcforge_model::Model, ids: &[u64], w: &[f64]| -> Vec<[i64; 4]> {
            ids.iter()
                .zip(w)
                .map(|(&id, &wt)| {
                    let c = m
                        .get(id, "Coordinates")
                        .ok()
                        .and_then(|v| coords(&v))
                        .unwrap_or_default();
                    let q = |x: f64| (x * 1e7).round() as i64;
                    [
                        q(*c.first().unwrap_or(&0.0)),
                        q(*c.get(1).unwrap_or(&0.0)),
                        q(*c.get(2).unwrap_or(&0.0)),
                        q(wt),
                    ]
                })
                .collect()
        };
        struct Use {
            face: usize,
            forward: bool,
        }
        let mut edges: HashMap<Vec<[i64; 4]>, (Side, Vec<Use>)> = HashMap::new();
        let mut loops: Vec<Vec<(Vec<[i64; 4]>, bool)>> = Vec::new();
        for (fi, (_, p, ids)) in patches.iter().enumerate() {
            let (nu, nv) = (ids.len(), ids[0].len());
            let col = |j: usize| -> (Vec<u64>, Vec<f64>) {
                (
                    (0..nu).map(|i| ids[i][j]).collect(),
                    (0..nu).map(|i| p.w[i][j]).collect(),
                )
            };
            let row = |i: usize| -> (Vec<u64>, Vec<f64>) { (ids[i].clone(), p.w[i].clone()) };
            let rev = |(a, b): (Vec<u64>, Vec<f64>)| -> (Vec<u64>, Vec<f64>) {
                (a.into_iter().rev().collect(), b.into_iter().rev().collect())
            };
            let sides = [
                (col(0), true),
                (row(nu - 1), false),
                (rev(col(nv - 1)), true),
                (rev(row(0)), false),
            ];
            let mut lp = Vec::new();
            for ((sid, sw), along_u) in sides {
                let seq = key_of(self.m, &sid, &sw);
                if seq.iter().all(|k| k[..3] == seq[0][..3]) {
                    continue; // collapsed to a point (a pole)
                }
                let back: Vec<[i64; 4]> = seq.iter().rev().copied().collect();
                let forward = seq <= back;
                let key = if forward { seq } else { back };
                let entry = edges.entry(key.clone()).or_insert_with(|| {
                    let (ids, w) = if forward {
                        (sid.clone(), sw.clone())
                    } else {
                        (
                            sid.iter().rev().copied().collect(),
                            sw.iter().rev().copied().collect(),
                        )
                    };
                    ((ids, w, along_u), Vec::new())
                });
                entry.1.push(Use { face: fi, forward });
                lp.push((key, forward));
            }
            if lp.len() < 2 {
                return arg(format!(
                    "advancedBrep: #{} has fewer than two edges",
                    patches[fi].0
                ));
            }
            loops.push(lp);
        }
        let open = edges.values().filter(|(_, u)| u.len() != 2).count();
        if open > 0 {
            return arg(format!(
                "advancedBrep: the surfaces do not enclose a volume: {open} edges are not shared by exactly two surfaces"
            ));
        }
        // Consistent orientation: a shared edge is run both ways.
        let mut flip: Vec<Option<bool>> = vec![None; patches.len()];
        flip[0] = Some(false);
        let mut queue = vec![0usize];
        while let Some(f) = queue.pop() {
            let ff = flip[f].unwrap_or(false);
            for (key, fwd) in &loops[f] {
                for u in &edges[key].1 {
                    if u.face == f {
                        continue;
                    }
                    let want = (*fwd ^ ff) == u.forward; // other face must run it the other way
                    match flip[u.face] {
                        None => {
                            flip[u.face] = Some(want);
                            queue.push(u.face);
                        }
                        Some(x) if x != want => {
                            return arg(
                                "advancedBrep: the surfaces cannot be oriented consistently",
                            );
                        }
                        _ => {}
                    }
                }
            }
        }
        if flip.iter().any(Option::is_none) {
            return arg("advancedBrep: the surfaces are not all connected");
        }
        let mut flip: Vec<bool> = flip.into_iter().map(|f| f.unwrap_or(false)).collect();
        // Outward: the signed volume of the sampled faces.
        let mut volume = 0.0;
        for (fi, (_, p, _)) in patches.iter().enumerate() {
            let g = p.grid(8);
            let mut v = 0.0;
            for i in 0..8 {
                for j in 0..8 {
                    let (a, b, c, d) = (g[i][j], g[i + 1][j], g[i + 1][j + 1], g[i][j + 1]);
                    v += tet(a, b, c) + tet(a, c, d);
                }
            }
            volume += if flip[fi] { -v } else { v };
        }
        if volume < 0.0 {
            for f in &mut flip {
                *f = !*f;
            }
        }
        // Vertices and edges.
        // Vertices by position: the surfaces have control points of their own.
        let mut vertices: HashMap<[i64; 3], u64> = HashMap::new();
        let mut made: HashMap<Vec<[i64; 4]>, u64> = HashMap::new();
        let mut keys: Vec<Vec<[i64; 4]>> = edges.keys().cloned().collect();
        keys.sort();
        for key in keys {
            let ((ids, w, along_u), uses) = &edges[&key];
            let (_, p, _) = &patches[uses[0].face];
            let (degree, k) = if *along_u {
                (p.du, &p.ku)
            } else {
                (p.dv, &p.kv)
            };
            let (knots, mult) = compress(k);
            let rational = w.iter().any(|x| (*x - 1.0).abs() > 0.0);
            let mut values = vec![
                ("Degree", Value::Integer(degree as i64)),
                ("ControlPointsList", refs(ids)),
                ("CurveForm", item("UNSPECIFIED")),
                ("ClosedCurve", logical(ids.first() == ids.last())),
                ("SelfIntersect", item("U")),
                ("KnotMultiplicities", ints(&mult)),
                ("Knots", reals(&knots)),
                ("KnotSpec", item("UNSPECIFIED")),
            ];
            let entity = if rational {
                values.push(("WeightsData", reals(w)));
                "IfcRationalBSplineCurveWithKnots"
            } else {
                "IfcBSplineCurveWithKnots"
            };
            let curve = self.make(entity, values)?;
            let mut vertex = |c: &mut Self, p: u64, k: [i64; 4]| -> Result<u64> {
                let k = [k[0], k[1], k[2]];
                if let Some(&v) = vertices.get(&k) {
                    return Ok(v);
                }
                let v = c.make("IfcVertexPoint", vec![("VertexGeometry", r(p))])?;
                vertices.insert(k, v);
                Ok(v)
            };
            let start = vertex(self, ids[0], key[0])?;
            let end = vertex(self, ids[ids.len() - 1], key[key.len() - 1])?;
            let edge = self.make(
                "IfcEdgeCurve",
                vec![
                    ("EdgeStart", r(start)),
                    ("EdgeEnd", r(end)),
                    ("EdgeGeometry", r(curve)),
                    ("SameSense", logical(true)),
                ],
            )?;
            made.insert(key, edge);
        }
        let mut faces = Vec::new();
        for (fi, lp) in loops.iter().enumerate() {
            let mut oriented = Vec::new();
            for (key, fwd) in lp {
                oriented.push(self.make(
                    "IfcOrientedEdge",
                    vec![
                        ("EdgeElement", r(made[key])),
                        ("Orientation", logical(*fwd)),
                    ],
                )?);
            }
            let edge_loop = self.make("IfcEdgeLoop", vec![("EdgeList", refs(&oriented))])?;
            let bound = self.make(
                "IfcFaceOuterBound",
                vec![("Bound", r(edge_loop)), ("Orientation", logical(!flip[fi]))],
            )?;
            faces.push(self.make(
                "IfcAdvancedFace",
                vec![
                    ("Bounds", refs(&[bound])),
                    ("FaceSurface", r(patches[fi].0)),
                    ("SameSense", logical(!flip[fi])),
                ],
            )?);
        }
        let shell = self.make("IfcClosedShell", vec![("CfsFaces", refs(&faces))])?;
        self.make("IfcAdvancedBrep", vec![("Outer", r(shell))])
    }

    fn affine(&self, m: &Motion) -> Result<Affine> {
        let u = self.unit;
        let s = m.scale.unwrap_or(1.0);
        if !(s.is_finite() && s > 0.0) {
            return arg("the scale must be positive");
        }
        let sc = m.center.unwrap_or([0.0; 3]);
        finite(&sc, "center")?;
        let (rot, rc) = match &m.rotate {
            Some(r) => {
                finite(&[r.angle], "angle")?;
                finite(&r.center, "rotation center")?;
                (
                    rotation(unit3(r.axis, "rotation axis")?, r.angle.to_radians()),
                    r.center,
                )
            }
            None => (
                [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                [0.0; 3],
            ),
        };
        let t = m.translate.unwrap_or([0.0; 3]);
        finite(&t, "translate")?;
        // p1 = s (p - sc) + sc; p2 = R (p1 - rc) + rc; p3 = p2 + t, in
        // project units: p3 = R s p + R (sc - s sc - rc) + rc + t.
        let k = [
            (sc[0] - s * sc[0] - rc[0]) / u,
            (sc[1] - s * sc[1] - rc[1]) / u,
            (sc[2] - s * sc[2] - rc[2]) / u,
        ];
        let q = mul(&rot, k);
        Ok(Affine {
            rot,
            scale: s,
            offset: [
                q[0] + (rc[0] + t[0]) / u,
                q[1] + (rc[1] + t[1]) / u,
                q[2] + (rc[2] + t[2]) / u,
            ],
        })
    }

    /// A transformed copy of an item: points moved, directions turned,
    /// lengths scaled; the original is left as it is.
    pub fn transform(&mut self, s: &TransformSpec) -> Result<u64> {
        self.need_item(s.item, "transform: item")?;
        let a = self.affine(&s.motion)?;
        let mut memo = HashMap::new();
        self.copy_moved(s.item, Mode::Full, &a, &mut memo, 0)
    }

    fn copy_moved(
        &mut self,
        id: u64,
        mode: Mode,
        a: &Affine,
        memo: &mut HashMap<(u64, Mode), u64>,
        depth: u32,
    ) -> Result<u64> {
        if let Some(&n) = memo.get(&(id, mode)) {
            return Ok(n);
        }
        if depth > 256 {
            return arg("transform: the item is nested too deeply");
        }
        let entity = self.m.entity_name(id)?;
        if entity.contains('+') {
            return arg(format!("transform: #{id} is a complex instance ({entity})"));
        }
        // Shared definitions are kept.
        if self.kind(id, "IfcRepresentationMap")?
            || self.kind(id, "IfcRepresentationContext")?
            || self.kind(id, "IfcPresentationStyle")?
        {
            return Ok(id);
        }
        let full = mode == Mode::Full;
        let new = if self.kind(id, "IfcCartesianPoint")? {
            let c = coords(&self.m.get(id, "Coordinates")?).unwrap_or_default();
            let c: Vec<f64> = if c.len() == 3 && full {
                a.point([c[0], c[1], c[2]]).to_vec()
            } else {
                c.iter().map(|v| v * a.scale).collect()
            };
            self.m.create(&entity, &[("Coordinates", reals(&c))])?
        } else if self.kind(id, "IfcDirection")? {
            let d = coords(&self.m.get(id, "DirectionRatios")?).unwrap_or_default();
            if !(d.len() == 3 && full && a.rotates()) {
                return Ok(id);
            }
            let q = a.direction([d[0], d[1], d[2]]);
            self.m.create(&entity, &[("DirectionRatios", reals(&q))])?
        } else if self.kind(id, "IfcCartesianPointList")? {
            let Value::List(rows) = self.m.get(id, "CoordList")? else {
                return arg(format!("transform: #{id} has no coordinates"));
            };
            let rows: Vec<Value> = rows
                .iter()
                .map(|row| {
                    let c = coords(row).unwrap_or_default();
                    let c: Vec<f64> = if c.len() == 3 && full {
                        a.point([c[0], c[1], c[2]]).to_vec()
                    } else {
                        c.iter().map(|v| v * a.scale).collect()
                    };
                    reals(&c)
                })
                .collect();
            let mut values = vec![("CoordList", Value::List(rows))];
            if self.has(&entity, "TagList") {
                let tags = self.m.get(id, "TagList")?;
                if tags != Value::Null {
                    values.push(("TagList", tags));
                }
            }
            self.m.create(&entity, &values)?
        } else {
            self.copy_generic(id, &entity, mode, a, memo, depth)?
        };
        memo.insert((id, mode), new);
        Ok(new)
    }

    fn copy_generic(
        &mut self,
        id: u64,
        entity: &str,
        mode: Mode,
        a: &Affine,
        memo: &mut HashMap<(u64, Mode), u64>,
        depth: u32,
    ) -> Result<u64> {
        let full = mode == Mode::Full;
        // Solids with a position of their own: only it is in the item's
        // coordinates, the rest in its frame.
        let framed =
            full && (self.kind(id, "IfcSweptAreaSolid")? || self.kind(id, "IfcCsgPrimitive3D")?);
        let placement3 = full && self.kind(id, "IfcAxis2Placement3D")?;
        let placement1 = full && self.kind(id, "IfcAxis1Placement")?;
        let operator = self.kind(id, "IfcCartesianTransformationOperator")?;
        let mapped = self.kind(id, "IfcMappedItem")?;
        let attrs = self.explicit(entity)?.clone();
        let mut values: Vec<(String, Value)> = Vec::new();
        for (name, _, ty) in &attrs {
            let v = self.m.get(id, name)?;
            if matches!(v, Value::Derived) {
                continue;
            }
            let child = if framed && !name.eq_ignore_ascii_case("Position") {
                Mode::Scale
            } else {
                mode
            };
            let v = if mapped && name.eq_ignore_ascii_case("MappingSource") {
                v
            } else if operator && name.eq_ignore_ascii_case("Scale") {
                let s = match v {
                    Value::Real(x) => x,
                    _ => 1.0,
                };
                real(s * a.scale)
            } else {
                self.moved_value(v, ty, child, a, memo, depth)?
            };
            values.push((name.clone(), v));
        }
        // A turned placement needs its axes, which default to Z and X.
        if (placement3 || placement1) && a.rotates() {
            let defaults: &[(&str, [f64; 3])] = if placement3 {
                &[("Axis", [0.0, 0.0, 1.0]), ("RefDirection", [1.0, 0.0, 0.0])]
            } else {
                &[("Axis", [0.0, 0.0, 1.0])]
            };
            for (name, d) in defaults {
                if let Some(slot) = values
                    .iter_mut()
                    .find(|(n, _)| n.eq_ignore_ascii_case(name))
                {
                    if slot.1 == Value::Null {
                        let q = a.direction(*d);
                        let dir =
                            self.make("IfcDirection", vec![("DirectionRatios", reals(&q))])?;
                        slot.1 = r(dir);
                    }
                }
            }
        }
        if operator && a.rotates() {
            for (name, d) in [
                ("Axis1", [1.0, 0.0, 0.0]),
                ("Axis2", [0.0, 1.0, 0.0]),
                ("Axis3", [0.0, 0.0, 1.0]),
            ] {
                if let Some(slot) = values
                    .iter_mut()
                    .find(|(n, _)| n.eq_ignore_ascii_case(name))
                {
                    if slot.1 == Value::Null {
                        let q = a.direction(d);
                        let dir =
                            self.make("IfcDirection", vec![("DirectionRatios", reals(&q))])?;
                        slot.1 = r(dir);
                    }
                }
            }
        }
        let kept: Vec<(&str, Value)> = values
            .into_iter()
            .filter(|(_, v)| *v != Value::Null)
            .map(|(n, v)| {
                (
                    attrs
                        .iter()
                        .find(|(a, _, _)| *a == n)
                        .map_or("", |(a, _, _)| a.as_str()),
                    v,
                )
            })
            .collect();
        Ok(self.m.create(entity, &kept)?)
    }

    fn moved_value(
        &mut self,
        v: Value,
        ty: &str,
        mode: Mode,
        a: &Affine,
        memo: &mut HashMap<(u64, Mode), u64>,
        depth: u32,
    ) -> Result<Value> {
        Ok(match v {
            Value::Ref(id) => Value::Ref(self.copy_moved(id, mode, a, memo, depth + 1)?),
            Value::Real(x) if is_length(ty) => Value::Real(x * a.scale),
            Value::Integer(x) if is_length(ty) => Value::Real(x as f64 * a.scale),
            Value::Typed(t, b) if LENGTHS.contains(&t.to_ascii_uppercase().as_str()) => {
                let inner = match *b {
                    Value::Real(x) => Value::Real(x * a.scale),
                    Value::Integer(x) => Value::Real(x as f64 * a.scale),
                    other => other,
                };
                Value::Typed(t, Box::new(inner))
            }
            Value::List(l) => {
                let mut out = Vec::with_capacity(l.len());
                for x in l {
                    out.push(self.moved_value(x, ty, mode, a, memo, depth)?);
                }
                Value::List(out)
            }
            other => other,
        })
    }

    /// An `IfcHalfSpaceSolid` bounded by a plane: the side the normal
    /// points to.
    pub fn half_space(&mut self, s: &PlaneSpec) -> Result<u64> {
        let n = unit3(s.normal, "normal")?;
        let position = self.axis2(&Placement {
            location: s.location,
            axis: Some(n),
            ref_direction: Some(perpendicular(n)),
            ..Placement::default()
        })?;
        let plane = self.make("IfcPlane", vec![("Position", r(position))])?;
        // AgreementFlag false: the material is on the normal's side.
        self.make(
            "IfcHalfSpaceSolid",
            vec![("BaseSurface", r(plane)), ("AgreementFlag", logical(false))],
        )
    }

    /// `first op second`: an `IfcBooleanResult`, or an
    /// `IfcBooleanClippingResult` for a solid less a half space.
    pub fn boolean(&mut self, s: &BooleanSpec) -> Result<u64> {
        let op = match s.op.to_ascii_lowercase().as_str() {
            "difference" => "DIFFERENCE",
            "union" => "UNION",
            "intersection" => "INTERSECTION",
            _ => return arg("boolean: op is difference, union or intersection"),
        };
        for (id, what) in [(s.first, "first"), (s.second, "second")] {
            self.need_item(id, &format!("boolean: {what} operand"))?;
            if !self.fits(id, "IfcBooleanOperand")? {
                let e = self.m.entity_name(id)?;
                return arg(format!(
                    "boolean: the {what} operand #{id} ({e}) cannot be a Boolean operand in this schema; tessellate it with brep: true first"
                ));
            }
        }
        if self.kind(s.first, "IfcHalfSpaceSolid")? {
            return arg("boolean: a half space is unbounded: it can only be the second operand");
        }
        // A solid less a half space is a clipping where the schema's rules
        // take that first operand.
        let values = || {
            vec![
                ("Operator", item(op)),
                ("FirstOperand", r(s.first)),
                ("SecondOperand", r(s.second)),
            ]
        };
        if op == "DIFFERENCE"
            && self.exists("IfcBooleanClippingResult")
            && self.kind(s.second, "IfcHalfSpaceSolid")?
        {
            let id = self.make("IfcBooleanClippingResult", values())?;
            if self.m.validate_instance(id)?.is_valid() {
                return Ok(id);
            }
            self.m.delete(id)?;
        }
        self.make("IfcBooleanResult", values())
    }

    /// Cuts away what is on the normal's side of a plane.
    pub fn clip(&mut self, s: &ClipSpec) -> Result<(u64, u64)> {
        let half = self.half_space(&PlaneSpec {
            location: s.location,
            normal: s.normal,
        })?;
        let result = self.boolean(&BooleanSpec {
            op: "difference".into(),
            first: s.item,
            second: half,
        })?;
        Ok((result, half))
    }

    /// An `IfcMappedItem` of items (a new representation map) or of a map.
    pub fn instance(&mut self, s: &InstanceSpec) -> Result<(u64, u64)> {
        let map = match s.map {
            Some(m) => {
                if !self.m.contains(m) || !self.kind(m, "IfcRepresentationMap")? {
                    return arg(format!("instance: #{m} is not a representation map"));
                }
                m
            }
            None => {
                if s.items.is_empty() {
                    return arg("instance: give items, or the map of an earlier instance");
                }
                let rep = self.representation(&s.items)?;
                let origin = self.axis2(&Placement::default())?;
                self.make(
                    "IfcRepresentationMap",
                    vec![
                        ("MappingOrigin", r(origin)),
                        ("MappedRepresentation", r(rep)),
                    ],
                )?
            }
        };
        let a = self.affine(&s.motion)?;
        let u = self.unit;
        let o = [a.offset[0] * u, a.offset[1] * u, a.offset[2] * u];
        let origin = self.point3(o)?;
        let mut axes = Vec::new();
        for d in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
            axes.push(self.direction(&a.direction(d))?);
        }
        let op = self.make(
            "IfcCartesianTransformationOperator3D",
            vec![
                ("Axis1", r(axes[0])),
                ("Axis2", r(axes[1])),
                ("LocalOrigin", r(origin)),
                ("Scale", real(a.scale)),
                ("Axis3", r(axes[2])),
            ],
        )?;
        let mapped = self.make(
            "IfcMappedItem",
            vec![("MappingSource", r(map)), ("MappingTarget", r(op))],
        )?;
        Ok((mapped, map))
    }

    /// The mesh of an item by the geometry engine, in metres, in the
    /// item's coordinates.
    pub fn evaluate(&mut self, id: u64) -> Result<Mesh> {
        self.need_item(id, "item")?;
        let engine = Engine::new(
            &*self.m,
            Options {
                coordinates: Coordinates::Project,
                ..Options::default()
            },
        );
        let fail =
            |e: ifcforge_geometry::GeomError| Error::Argument(format!("#{id}: {}", e.message));
        let inst = engine.reader().inst(id).map_err(fail)?;
        let pieces = engine.item(&inst).map_err(fail)?;
        let mut mesh = Mesh::default();
        for p in pieces {
            mesh.append(&p.mesh);
        }
        mesh.compact();
        mesh.close_within(1e-6);
        mesh.compact();
        Ok(mesh)
    }

    /// The volume, area, bounds and centroid of an item.
    pub fn measure(&mut self, id: u64) -> Result<Json> {
        let mesh = self.evaluate(id)?;
        Ok(measures(&mesh))
    }

    /// An item's mesh written as a new item: an `IfcTriangulatedFaceSet`
    /// where the schema has it, an `IfcFacetedBrep` with `brep`.
    pub fn tessellate(&mut self, id: u64, brep: bool) -> Result<u64> {
        let mesh = self.evaluate(id)?;
        if mesh.is_empty() {
            return arg(format!("tessellate: #{id} has no surface"));
        }
        let closed = mesh.open_edge_count() == 0;
        let (positions, indices) = mesh_arrays(&mesh);
        self.mesh(&crate::MeshSpec {
            positions,
            indices,
            closed: Some(closed),
            brep,
        })
    }
}

fn tet(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> f64 {
    let x = cross(b, c);
    (a[0] * x[0] + a[1] * x[1] + a[2] * x[2]) / 6.0
}

/// The normal of a polygon, its length twice the area (Newell).
fn newell(p: &[[f64; 3]]) -> [f64; 3] {
    let mut n = [0.0; 3];
    for i in 0..p.len() {
        let (a, b) = (p[i], p[(i + 1) % p.len()]);
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    n
}

/// A grid of triangles over a surface, metres.
fn grid_mesh(p: &Patch, steps: usize) -> (Vec<f64>, Vec<u32>) {
    let g = p.grid(steps);
    let positions: Vec<f64> = g.iter().flatten().flat_map(|q| q.iter().copied()).collect();
    let n = (steps + 1) as u32;
    let mut indices = Vec::new();
    for i in 0..steps as u32 {
        for j in 0..steps as u32 {
            let (a, b, c, d) = (
                i * n + j,
                (i + 1) * n + j,
                (i + 1) * n + j + 1,
                i * n + j + 1,
            );
            indices.extend([a, b, c, a, c, d]);
        }
    }
    (positions, indices)
}

pub(crate) fn mesh_arrays(m: &Mesh) -> (Vec<f64>, Vec<u32>) {
    (
        m.positions.iter().flat_map(|p| [p.x, p.y, p.z]).collect(),
        m.triangles.iter().flatten().copied().collect(),
    )
}

/// Volume (when closed), area, bounds and centroid of a mesh.
pub(crate) fn measures(m: &Mesh) -> Json {
    let closed = !m.is_empty() && m.open_edge_count() == 0;
    let b = m.bounds();
    let (mut v6, mut c) = (0.0, [0.0; 3]);
    for t in &m.triangles {
        let [a, b, d] = t.map(|i| {
            let p = m.positions[i as usize];
            [p.x, p.y, p.z]
        });
        let x = cross(b, d);
        let vol = a[0] * x[0] + a[1] * x[1] + a[2] * x[2];
        v6 += vol;
        for k in 0..3 {
            c[k] += vol * (a[k] + b[k] + d[k]) / 4.0;
        }
    }
    let centroid = if closed && v6.abs() > 1e-15 {
        json!([number(c[0] / v6), number(c[1] / v6), number(c[2] / v6)])
    } else {
        Json::Null
    };
    json!({
        "closed": closed,
        "volume": if closed { number(m.volume()) } else { Json::Null },
        "area": number(m.area()),
        "bounds": if m.is_empty() {
            Json::Null
        } else {
            json!({
                "min": [number(b.min.x), number(b.min.y), number(b.min.z)],
                "max": [number(b.max.x), number(b.max.y), number(b.max.z)],
            })
        },
        "centroid": centroid,
        "triangles": m.triangles.len(),
    })
}

/// A mesh as JSON: positions, indices and the measures.
pub(crate) fn mesh_json(m: &Mesh) -> Json {
    let (positions, indices) = mesh_arrays(m);
    let mut j = measures(m);
    if let Json::Object(o) = &mut j {
        o.insert(
            "positions".into(),
            json!(positions.into_iter().map(number).collect::<Vec<_>>()),
        );
        o.insert("indices".into(), json!(indices));
    }
    j
}
