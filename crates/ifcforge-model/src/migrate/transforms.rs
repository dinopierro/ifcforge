// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Built-in conversions between IFC generations that the schemas alone
//! cannot express: tessellated geometry and indexed curves of IFC4 for
//! IFC2x3, constituent sets as material lists, and dates (entities in
//! IFC2x3, ISO 8601 strings from IFC4).

use ifcforge_schema::TypeRef;
use ifcforge_step::{Record, Value};

use ifcforge_step::Population;

use super::{ChangeKind, Migrator, fits, label, select_allows, ultimate, up};

/// The entity a transform produces (for checking references to it).
pub(super) fn output(what: &str) -> Option<&'static str> {
    match what {
        "faceted-brep" => Some("IfcFacetedBrep"),
        "polyline" => Some("IfcPolyline"),
        "material-list" => Some("IfcMaterialList"),
        "material-properties" => Some("IfcMaterialProperties"),
        "profile-properties" => Some("IfcProfileProperties"),
        "classification-reference" => Some("IfcClassificationReference"),
        "surface-style-2x" => Some("IfcSurfaceStyle"),
        "constituent-set" => Some("IfcMaterialConstituentSet"),
        "pset-from-attributes" => Some("IfcPropertySet"),
        "port-nests" => Some("IfcRelNests"),
        "connects-ports-2x" => Some("IfcRelConnectsPorts"),
        "shading-transparency" => Some("IfcSurfaceStyleShading"),
        _ => None,
    }
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Real(x) => Some(*x),
        Value::Integer(i) => Some(*i as f64),
        Value::Typed(_, inner) => num(inner),
        _ => None,
    }
}

fn int(v: &Value) -> Option<i64> {
    match v {
        Value::Integer(i) => Some(*i),
        Value::Real(x) if x.fract() == 0.0 => Some(*x as i64),
        Value::Typed(_, inner) => int(inner),
        _ => None,
    }
}

fn list(v: Value) -> Vec<Value> {
    match v {
        Value::List(items) => items,
        Value::Typed(_, inner) => list(*inner),
        Value::Null => Vec::new(),
        other => vec![other],
    }
}

fn reff(v: &Value) -> Option<u64> {
    match v {
        Value::Ref(r) => Some(*r),
        _ => None,
    }
}

/// A record of target entity `entity` with the attributes given by name.
fn build(m: &Migrator<'_>, entity: &str, values: &[(&str, Value)]) -> Option<Record> {
    let e = m.d.entity_by_name(entity)?;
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
        let i = e
            .layout
            .iter()
            .position(|s| s.name.eq_ignore_ascii_case(name))?;
        params[i] = v.clone();
    }
    Some(Record {
        name: up(&e.name),
        params,
    })
}

/// The coordinates of an IfcCartesianPointList (2D or 3D).
fn coordinates(m: &Migrator<'_>, list_id: u64) -> Vec<Vec<f64>> {
    list(m.src.get(list_id, "CoordList").unwrap_or(Value::Null))
        .into_iter()
        .map(|p| list(p).iter().filter_map(num).collect())
        .collect()
}

/// Points created on demand, one per coordinate used.
struct Points {
    coords: Vec<Vec<f64>>,
    ids: Vec<Option<u64>>,
}

impl Points {
    fn new(coords: Vec<Vec<f64>>) -> Self {
        let n = coords.len();
        Points {
            coords,
            ids: vec![None; n],
        }
    }

    /// The point of 1-based index `k`.
    fn get(&mut self, m: &mut Migrator<'_>, k: i64) -> Option<u64> {
        let i = usize::try_from(k - 1).ok()?;
        if let Some(Some(id)) = self.ids.get(i) {
            return Some(*id);
        }
        let c = self.coords.get(i)?.clone();
        let id = point(m, &c)?;
        self.ids[i] = Some(id);
        Some(id)
    }
}

fn point(m: &mut Migrator<'_>, c: &[f64]) -> Option<u64> {
    m.make(
        "IfcCartesianPoint",
        &[(
            "Coordinates",
            Value::List(c.iter().map(|x| Value::Real(*x)).collect()),
        )],
    )
}

/// Runs transform `what` on instance `#id` (record `r` of the source).
pub(super) fn apply(m: &mut Migrator<'_>, id: u64, r: &Record, what: &str) -> Option<Record> {
    let name = m
        .src
        .schema()
        .entity_by_name(&r.name)
        .map_or_else(|| r.name.clone(), |e| e.name.clone());
    let out = match what {
        "faceted-brep" => faceted_brep(m, id, &name),
        "polyline" => polyline(m, id, &name),
        "material-list" => material_list(m, id, &name),
        "material-properties" => properties(m, r, &name, "IfcMaterialProperties", "Material", None),
        "profile-properties" => properties(
            m,
            r,
            &name,
            "IfcProfileProperties",
            "ProfileDefinition",
            Some("ProfileName"),
        ),
        "classification-reference" => classification_reference(m, id, &name),
        "surface-style-2x" => surface_style_2x(m, id, &name),
        "constituent-set" => constituent_set(m, id, &name),
        "pset-from-attributes" => pset_from_attributes(m, r, &name),
        "port-nests" => port_nests(m, id, &name),
        "connects-ports-2x" => connects_ports_2x(m, id, &name),
        "shading-transparency" => shading_transparency(m, id, &name),
        _ => None,
    };
    if out.is_none() {
        m.note(ChangeKind::EntityDropped, &name, None, None, Some(what));
    }
    out
}

/// IfcTriangulatedFaceSet and IfcPolygonalFaceSet as IfcFacetedBrep (closed)
/// or IfcShellBasedSurfaceModel (open): the same faces, as loops of points.
fn faceted_brep(m: &mut Migrator<'_>, id: u64, name: &str) -> Option<Record> {
    let src = m.src;
    let coords_id = reff(&src.get(id, "Coordinates").ok()?)?;
    let mut points = Points::new(coordinates(m, coords_id));
    let pn: Vec<i64> = list(src.get(id, "PnIndex").unwrap_or(Value::Null))
        .iter()
        .filter_map(int)
        .collect();
    let map = |k: i64| -> i64 {
        if pn.is_empty() {
            k
        } else {
            usize::try_from(k - 1)
                .ok()
                .and_then(|i| pn.get(i).copied())
                .unwrap_or(0)
        }
    };
    // Each face: an outer loop and inner loops, as 1-based indices.
    let mut faces: Vec<Vec<Vec<i64>>> = Vec::new();
    if name.eq_ignore_ascii_case("IfcTriangulatedFaceSet") {
        for t in list(src.get(id, "CoordIndex").unwrap_or(Value::Null)) {
            faces.push(vec![list(t).iter().filter_map(int).map(map).collect()]);
        }
    } else {
        for f in list(src.get(id, "Faces").unwrap_or(Value::Null)) {
            let Some(fid) = reff(&f) else { continue };
            let outer: Vec<i64> = list(src.get(fid, "CoordIndex").unwrap_or(Value::Null))
                .iter()
                .filter_map(int)
                .map(map)
                .collect();
            let mut loops = vec![outer];
            if let Ok(inner) = src.get(fid, "InnerCoordIndices") {
                for l in list(inner) {
                    loops.push(list(l).iter().filter_map(int).map(map).collect());
                }
            }
            faces.push(loops);
        }
    }
    let mut face_ids = Vec::with_capacity(faces.len());
    let mut skipped = 0u64;
    for loops in faces {
        let mut bounds = Vec::new();
        for (k, l) in loops.iter().enumerate() {
            let mut pts = Vec::new();
            for &i in l {
                if let Some(p) = points.get(m, i) {
                    if pts.last() != Some(&Value::Ref(p)) {
                        pts.push(Value::Ref(p));
                    }
                }
            }
            if pts.len() >= 3 && pts.first() == pts.last() {
                pts.pop();
            }
            if pts.len() < 3 {
                continue;
            }
            let lp = m.make("IfcPolyLoop", &[("Polygon", Value::List(pts))])?;
            let bound = if k == 0 {
                "IfcFaceOuterBound"
            } else {
                "IfcFaceBound"
            };
            bounds.push(Value::Ref(m.make(
                bound,
                &[
                    ("Bound", Value::Ref(lp)),
                    ("Orientation", Value::Enumeration("T".into())),
                ],
            )?));
        }
        if bounds.is_empty() {
            skipped += 1;
            continue;
        }
        face_ids.push(Value::Ref(
            m.make("IfcFace", &[("Bounds", Value::List(bounds))])?,
        ));
    }
    if face_ids.is_empty() {
        return None;
    }
    let closed = matches!(src.get(id, "Closed"), Ok(Value::Enumeration(ref e)) if e == "T");
    if !matches!(src.get(id, "Normals"), Ok(Value::Null) | Err(_)) {
        m.note(
            ChangeKind::AttributeDropped,
            name,
            Some("Normals"),
            None,
            None,
        );
    }
    if skipped > 0 {
        m.note(
            ChangeKind::Transformed,
            name,
            None,
            Some(&format!("{skipped} degenerate faces")),
            Some("skipped"),
        );
    }
    let (out, rec) = if closed {
        let shell = m.make("IfcClosedShell", &[("CfsFaces", Value::List(face_ids))])?;
        (
            "IfcFacetedBrep",
            build(m, "IfcFacetedBrep", &[("Outer", Value::Ref(shell))]),
        )
    } else {
        let shell = m.make("IfcOpenShell", &[("CfsFaces", Value::List(face_ids))])?;
        (
            "IfcShellBasedSurfaceModel",
            build(
                m,
                "IfcShellBasedSurfaceModel",
                &[("SbsmBoundary", Value::List(vec![Value::Ref(shell)]))],
            ),
        )
    };
    m.note(
        ChangeKind::EntityConverted,
        name,
        None,
        Some(name),
        Some(out),
    );
    rec
}

/// Points along the arc through `a`, `b`, `c` (2D or 3D), `c` included,
/// `a` excluded; a straight line when they are aligned.
fn arc(a: &[f64], b: &[f64], c: &[f64], steps: usize) -> Vec<Vec<f64>> {
    let dim = a.len().min(b.len()).min(c.len());
    let p3 = |p: &[f64]| [p[0], p[1], if dim > 2 { p[2] } else { 0.0 }];
    let (pa, pb, pc) = (p3(a), p3(b), p3(c));
    let sub = |x: [f64; 3], y: [f64; 3]| [x[0] - y[0], x[1] - y[1], x[2] - y[2]];
    let cross = |x: [f64; 3], y: [f64; 3]| {
        [
            x[1] * y[2] - x[2] * y[1],
            x[2] * y[0] - x[0] * y[2],
            x[0] * y[1] - x[1] * y[0],
        ]
    };
    let dot = |x: [f64; 3], y: [f64; 3]| x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
    let back = |p: [f64; 3]| p[..dim].to_vec();
    let (u, v) = (sub(pa, pc), sub(pb, pc));
    let n = cross(u, v);
    let nn = dot(n, n);
    if nn < 1e-24 {
        return vec![back(pb), back(pc)];
    }
    let t = [
        dot(u, u) * v[0] - dot(v, v) * u[0],
        dot(u, u) * v[1] - dot(v, v) * u[1],
        dot(u, u) * v[2] - dot(v, v) * u[2],
    ];
    let k = cross(t, n);
    let center = [
        pc[0] + k[0] / (2.0 * nn),
        pc[1] + k[1] / (2.0 * nn),
        pc[2] + k[2] / (2.0 * nn),
    ];
    let ra = sub(pa, center);
    let r = dot(ra, ra).sqrt();
    let ex = [ra[0] / r, ra[1] / r, ra[2] / r];
    let nl = nn.sqrt();
    let nz = [n[0] / nl, n[1] / nl, n[2] / nl];
    let ey = cross(nz, ex);
    let angle = |p: [f64; 3]| {
        let d = sub(p, center);
        let x = dot(d, ex);
        let y = dot(d, ey);
        let a = y.atan2(x);
        if a < 0.0 {
            a + std::f64::consts::TAU
        } else {
            a
        }
    };
    let (ab, ac) = (angle(pb), angle(pc));
    // Through b: counter-clockwise about nz if b comes before c.
    let sweep = if ab <= ac {
        ac
    } else {
        ac - std::f64::consts::TAU
    };
    (1..=steps)
        .map(|i| {
            let th = sweep * i as f64 / steps as f64;
            let p = [
                center[0] + r * (th.cos() * ex[0] + th.sin() * ey[0]),
                center[1] + r * (th.cos() * ex[1] + th.sin() * ey[1]),
                center[2] + r * (th.cos() * ex[2] + th.sin() * ey[2]),
            ];
            back(p)
        })
        .collect()
}

/// IfcIndexedPolyCurve as IfcPolyline: straight segments exactly, arcs
/// approximated by 16 segments each.
fn polyline(m: &mut Migrator<'_>, id: u64, name: &str) -> Option<Record> {
    let src = m.src;
    let coords_id = reff(&src.get(id, "Points").ok()?)?;
    let coords = coordinates(m, coords_id);
    let at = |k: i64| -> Option<Vec<f64>> { coords.get(usize::try_from(k - 1).ok()?).cloned() };
    let mut path: Vec<Vec<f64>> = Vec::new();
    let segments = list(src.get(id, "Segments").unwrap_or(Value::Null));
    let mut arcs = 0u64;
    if segments.is_empty() {
        path = coords.clone();
    } else {
        for seg in segments {
            let (kind, idx) = match seg {
                Value::Typed(k, inner) => (
                    up(&k),
                    list(*inner).iter().filter_map(int).collect::<Vec<_>>(),
                ),
                _ => continue,
            };
            let pts: Vec<Vec<f64>> = idx.iter().filter_map(|&k| at(k)).collect();
            if kind == "IFCARCINDEX" && pts.len() == 3 {
                arcs += 1;
                if path.last() != Some(&pts[0]) {
                    path.push(pts[0].clone());
                }
                path.extend(arc(&pts[0], &pts[1], &pts[2], 16));
            } else {
                for p in pts {
                    if path.last() != Some(&p) {
                        path.push(p);
                    }
                }
            }
        }
    }
    if path.len() < 2 {
        return None;
    }
    let mut ids = Vec::with_capacity(path.len());
    for p in &path {
        ids.push(Value::Ref(point(m, p)?));
    }
    if arcs > 0 {
        m.note(
            ChangeKind::Transformed,
            name,
            None,
            Some(&format!("{arcs} arcs")),
            Some("IfcPolyline of 16 segments per arc"),
        );
    } else {
        m.note(
            ChangeKind::EntityConverted,
            name,
            None,
            Some(name),
            Some("IfcPolyline"),
        );
    }
    build(m, "IfcPolyline", &[("Points", Value::List(ids))])
}

/// IfcMaterialConstituentSet as IfcMaterialList: the materials, without the
/// names, categories and fractions of the constituents.
fn material_list(m: &mut Migrator<'_>, id: u64, name: &str) -> Option<Record> {
    let src = m.src;
    let mut materials = Vec::new();
    for c in list(src.get(id, "MaterialConstituents").unwrap_or(Value::Null)) {
        let Some(cid) = reff(&c) else { continue };
        if let Ok(Value::Ref(mat)) = src.get(cid, "Material") {
            materials.push(Value::Ref(mat));
        }
    }
    if materials.is_empty() {
        return None;
    }
    m.note(
        ChangeKind::Transformed,
        name,
        None,
        Some("constituents (names, categories, fractions)"),
        Some("IfcMaterialList of their materials"),
    );
    build(
        m,
        "IfcMaterialList",
        &[("Materials", Value::List(materials))],
    )
}

/// IfcMaterialList (deprecated from IFC4) as IfcMaterialConstituentSet: one
/// constituent per material.
fn constituent_set(m: &mut Migrator<'_>, id: u64, name: &str) -> Option<Record> {
    let mut constituents = Vec::new();
    for mat in list(m.src.get(id, "Materials").unwrap_or(Value::Null)) {
        let Some(mat) = reff(&mat) else { continue };
        if m.targets_of(mat).is_err() {
            continue;
        }
        if let Some(c) = m.make("IfcMaterialConstituent", &[("Material", Value::Ref(mat))]) {
            constituents.push(Value::Ref(c));
        }
    }
    if constituents.is_empty() {
        return None;
    }
    m.note(
        ChangeKind::Transformed,
        name,
        None,
        Some("a list of materials"),
        Some("IfcMaterialConstituentSet, one constituent each"),
    );
    build(
        m,
        "IfcMaterialConstituentSet",
        &[("MaterialConstituents", Value::List(constituents))],
    )
}

/// The ISO 8601 text of an IFC2x3 date or time instance, shaped for the
/// target type `dt` (IfcDate, IfcTime, IfcDateTime).
pub(super) fn date_string(m: &Migrator<'_>, id: u64, name: &str, dt: &TypeRef) -> Option<String> {
    let src = m.src;
    let int_of = |i: u64, a: &str| src.get(i, a).ok().as_ref().and_then(int);
    let date = |i: u64| -> Option<String> {
        Some(format!(
            "{:04}-{:02}-{:02}",
            int_of(i, "YearComponent")?,
            int_of(i, "MonthComponent")?,
            int_of(i, "DayComponent")?
        ))
    };
    let time = |i: u64| -> Option<String> {
        let h = int_of(i, "HourComponent")?;
        let mi = int_of(i, "MinuteComponent").unwrap_or(0);
        let s = src
            .get(i, "SecondComponent")
            .ok()
            .as_ref()
            .and_then(num)
            .unwrap_or(0.0);
        Some(format!("{h:02}:{mi:02}:{:02}", s.floor() as i64))
    };
    let want = label(dt).to_ascii_uppercase();
    match name {
        "IFCCALENDARDATE" => {
            let d = date(id)?;
            Some(if want == "IFCDATETIME" {
                format!("{d}T00:00:00")
            } else {
                d
            })
        }
        "IFCLOCALTIME" => time(id),
        "IFCDATEANDTIME" => {
            let d = date(reff(&src.get(id, "DateComponent").ok()?)?)?;
            let t = reff(&src.get(id, "TimeComponent").ok()?).and_then(time);
            Some(match (want.as_str(), t) {
                ("IFCDATE", _) => d,
                ("IFCTIME", Some(t)) => t,
                (_, Some(t)) => format!("{d}T{t}"),
                (_, None) => format!("{d}T00:00:00"),
            })
        }
        _ => None,
    }
}

/// An IFC2x3 date instance made from an ISO 8601 string, when the target
/// type `dt` takes one; returns its id.
pub(super) fn date_entity(
    m: &mut Migrator<'_>,
    text: &str,
    _st: Option<&TypeRef>,
    dt: &TypeRef,
) -> Option<u64> {
    let d = m.d;
    let accepts = |n: &str| d.entity_by_name(n).is_some_and(|e| fits(d, e.id, dt));
    if matches!(ultimate(d, dt), TypeRef::String { .. }) {
        return None;
    }
    let (date_part, time_part) = match text.split_once('T') {
        Some((a, b)) => (Some(a), Some(b)),
        None if text.contains(':') => (None, Some(text)),
        None => (Some(text), None),
    };
    let parse_date = |s: &str| -> Option<(i64, i64, i64)> {
        let mut it = s.split('-');
        Some((
            it.next()?.parse().ok()?,
            it.next()?.parse().ok()?,
            it.next()?.get(..2)?.parse().ok()?,
        ))
    };
    let parse_time = |s: &str| -> Option<(i64, i64, f64)> {
        let s = s.trim_end_matches('Z');
        let s = s.split(['+']).next()?;
        let mut it = s.split(':');
        Some((
            it.next()?.parse().ok()?,
            it.next().and_then(|x| x.parse().ok()).unwrap_or(0),
            it.next().and_then(|x| x.parse().ok()).unwrap_or(0.0),
        ))
    };
    let make_date = |m: &mut Migrator<'_>, s: &str| -> Option<u64> {
        let (y, mo, da) = parse_date(s)?;
        m.make(
            "IfcCalendarDate",
            &[
                ("DayComponent", Value::Integer(da)),
                ("MonthComponent", Value::Integer(mo)),
                ("YearComponent", Value::Integer(y)),
            ],
        )
    };
    let make_time = |m: &mut Migrator<'_>, s: &str| -> Option<u64> {
        let (h, mi, se) = parse_time(s)?;
        m.make(
            "IfcLocalTime",
            &[
                ("HourComponent", Value::Integer(h)),
                ("MinuteComponent", Value::Integer(mi)),
                ("SecondComponent", Value::Real(se)),
            ],
        )
    };
    if accepts("IfcDateAndTime")
        && date_part.is_some()
        && (time_part.is_some() || !accepts("IfcCalendarDate"))
    {
        let dd = make_date(m, date_part?)?;
        let tt = make_time(m, time_part.unwrap_or("00:00:00"))?;
        return m.make(
            "IfcDateAndTime",
            &[
                ("DateComponent", Value::Ref(dd)),
                ("TimeComponent", Value::Ref(tt)),
            ],
        );
    }
    if accepts("IfcCalendarDate") {
        if let Some(dp) = date_part {
            return make_date(m, dp);
        }
    }
    if accepts("IfcLocalTime") {
        if let Some(tp) = time_part {
            return make_time(m, tp);
        }
    }
    None
}

/// A single-value property for the value of a source attribute.
fn single_value(m: &mut Migrator<'_>, attr: &str, v: &Value, ty: &TypeRef) -> Option<u64> {
    let s = m.src.schema();
    let d = m.d;
    let typed = match (v, ty) {
        (Value::Enumeration(e), _) if e == "T" || e == "F" => {
            Value::Typed("IFCBOOLEAN".into(), Box::new(v.clone()))
        }
        (Value::Enumeration(e), _) => {
            Value::Typed("IFCLABEL".into(), Box::new(Value::String(e.clone())))
        }
        (Value::Typed(..), _) => v.clone(),
        (Value::Integer(_) | Value::Real(_) | Value::String(_), TypeRef::Defined { name, .. }) => {
            let t = d.type_by_name(name)?;
            let target = TypeRef::Defined {
                id: t.id,
                name: t.name.clone(),
            };
            let v = match (ultimate(d, &target), v) {
                (TypeRef::Real { .. }, Value::Integer(i)) => Value::Real(*i as f64),
                _ => v.clone(),
            };
            let _ = s;
            Value::Typed(up(&t.name), Box::new(v))
        }
        (Value::Real(_), _) => Value::Typed("IFCREAL".into(), Box::new(v.clone())),
        (Value::Integer(_), _) => Value::Typed("IFCINTEGER".into(), Box::new(v.clone())),
        (Value::String(_), _) => Value::Typed("IFCLABEL".into(), Box::new(v.clone())),
        _ => return None,
    };
    m.make(
        "IfcPropertySingleValue",
        &[
            ("Name", Value::String(attr.to_string())),
            ("NominalValue", typed),
        ],
    )
}

/// IFC2x3 material and profile property entities (an attribute per
/// property) as IFC4 property sets of the material or profile: one
/// single-value property per attribute that has a value.
fn properties(
    m: &mut Migrator<'_>,
    r: &Record,
    name: &str,
    target: &str,
    link: &str,
    name_attr: Option<&str>,
) -> Option<Record> {
    let s = m.src.schema();
    let d = m.d;
    let se = s.entity_by_name(name)?;
    let mut props = Vec::new();
    let mut linked = Value::Null;
    let mut title = Value::String(name.to_string());
    for (slot, v) in se.layout.iter().zip(&r.params) {
        if matches!(v, Value::Null | Value::Derived) {
            continue;
        }
        if slot.name.eq_ignore_ascii_case(link) {
            linked = v.clone();
            continue;
        }
        if name_attr.is_some_and(|a| slot.name.eq_ignore_ascii_case(a)) {
            title = v.clone();
            continue;
        }
        let refs: Vec<u64> = match v {
            Value::Ref(x) => vec![*x],
            Value::List(items) => items.iter().filter_map(reff).collect(),
            _ => Vec::new(),
        };
        if !refs.is_empty() {
            // Properties given as instances are kept when IFC4 has them.
            let property = d.entity_by_name("IfcProperty").map(|e| e.id);
            let mut kept = 0;
            for x in refs {
                let ok = m.targets_of(x).is_ok_and(|ts| {
                    ts.iter()
                        .any(|&t| property.is_some_and(|p| d.is_subtype_of(t, p)))
                });
                if ok {
                    props.push(Value::Ref(x));
                    kept += 1;
                }
            }
            if kept == 0 {
                m.note(
                    ChangeKind::AttributeDropped,
                    name,
                    Some(&slot.name),
                    None,
                    None,
                );
            }
            continue;
        }
        match single_value(m, &slot.name, v, &slot.ty) {
            Some(p) => props.push(Value::Ref(p)),
            None => m.note(
                ChangeKind::AttributeDropped,
                name,
                Some(&slot.name),
                None,
                None,
            ),
        }
    }
    if props.is_empty() || matches!(linked, Value::Null) {
        return None;
    }
    m.note(
        ChangeKind::EntityConverted,
        name,
        None,
        Some(name),
        Some(target),
    );
    build(
        m,
        target,
        &[
            ("Name", title),
            ("Properties", Value::List(props)),
            (link, linked),
        ],
    )
}

/// An IFC2x3 classification notation as an IFC4 classification reference
/// whose identification is the notation (its facets, separated by
/// spaces).
fn classification_reference(m: &mut Migrator<'_>, id: u64, name: &str) -> Option<Record> {
    let src = m.src;
    let mut facets = Vec::new();
    for f in list(src.get(id, "NotationFacets").unwrap_or(Value::Null)) {
        if let Some(fid) = reff(&f) {
            if let Ok(Value::String(v)) = src.get(fid, "NotationValue") {
                facets.push(v);
            }
        }
    }
    if facets.is_empty() {
        return None;
    }
    m.note(
        ChangeKind::EntityConverted,
        name,
        None,
        Some(name),
        Some("IfcClassificationReference"),
    );
    build(
        m,
        "IfcClassificationReference",
        &[("Identification", Value::String(facets.join(" ")))],
    )
}

/// The representation type of a shape representation whose tessellated
/// items become faceted breps (closed) or surface models (open).
pub(super) fn tessellation_type(m: &mut Migrator<'_>, id: u64) -> &'static str {
    let src = m.src;
    for item in list(src.get(id, "Items").unwrap_or(Value::Null)) {
        if let Some(x) = reff(&item) {
            // As in faceted_brep: closed only when said so.
            let face_set = src.entity_name(x).is_ok_and(|n| {
                n.eq_ignore_ascii_case("IfcTriangulatedFaceSet")
                    || n.eq_ignore_ascii_case("IfcPolygonalFaceSet")
            });
            let closed = matches!(src.get(x, "Closed"), Ok(Value::Enumeration(ref e)) if e == "T");
            if face_set && !closed {
                return "SurfaceModel";
            }
        }
    }
    "Brep"
}

/// Runs correction `what` on the converted attributes `params` of an
/// instance of target entity `entity` (table `adjust`).
pub(super) fn adjust(
    m: &mut Migrator<'_>,
    id: u64,
    what: &str,
    entity: &str,
    layout: &[ifcforge_schema::ir::Slot],
    params: &mut [Value],
) {
    match what {
        "true-north-2d" => true_north_2d(m, entity, layout, params),
        "virtual-element" => virtual_element(m, id, entity, layout, params),
        "boundaries-2d-composite" => boundaries_2d_composite(m, id, entity, layout, params),
        "compound-angles" => compound_angles(m, id, entity, layout, params),
        "unique-names" => unique_names(m, id, entity, layout, params),
        "property-moves" => property_moves(m, id, entity, layout, params),
        "standard-properties" => standard_properties(m, id, entity, layout, params),
        "attribute-moves" => attribute_moves(m, id, entity, layout, params),
        "address-pset" => address_pset(m, id, entity, layout, params),
        "material-elements" => material_elements(m, entity, layout, params),
        "ports-connected" => ports_connected(m, id, entity, layout, params),
        "own-placement" => own_placement(m, id, entity, layout, params),
        "single-decomposition" => single_decomposition(m, id, entity, layout, params),
        "csg-solids" => csg_solids(m, entity, layout, params),
        "directrix-range" => directrix_range(m, id, entity, layout, params),
        _ => {}
    }
}

/// The instances referencing `#id` through `attr` (`IfcEntity.Attr`).
fn users(m: &Migrator<'_>, id: u64, attr: &str) -> Vec<u64> {
    m.src.query().used_in(id, attr).unwrap_or_default()
}

/// An IfcSurfaceStyle of IFC2x2 (side and style elements) as one of IFC2X
/// (rendering properties), with the IfcSurfaceStyleUsage that applies it to
/// the shape representations whose items it styled; dropped when it styled
/// none.
fn surface_style_2x(m: &mut Migrator<'_>, id: u64, name: &str) -> Option<Record> {
    let mut colour = None;
    let mut transparency = 0.0;
    for s in list(m.src.get(id, "Styles").unwrap_or(Value::Null)) {
        let Some(s) = reff(&s) else { continue };
        let Some(c) = m.src.get(s, "SurfaceColour").ok().as_ref().and_then(reff) else {
            continue;
        };
        let rgb: Vec<f64> = ["Red", "Green", "Blue"]
            .iter()
            .filter_map(|a| m.src.get(c, a).ok().as_ref().and_then(num))
            .collect();
        if rgb.len() == 3 {
            colour = Some(rgb);
            if let Some(t) = m.src.get(s, "Transparency").ok().as_ref().and_then(num) {
                transparency = t;
            }
            break;
        }
    }
    // The shape representations of the items styled with it.
    let mut applied = Vec::new();
    for psa in users(m, id, "IfcPresentationStyleAssignment.Styles") {
        for si in users(m, psa, "IfcStyledItem.Styles") {
            let Some(item) = m.src.get(si, "Item").ok().as_ref().and_then(reff) else {
                continue;
            };
            for rep in users(m, item, "IfcShapeRepresentation.Items") {
                if !applied.contains(&rep) && m.targets_of(rep).is_ok() {
                    applied.push(rep);
                }
            }
        }
    }
    if applied.is_empty() {
        m.note(
            ChangeKind::EntityDropped,
            name,
            None,
            None,
            Some("styles no shape representation"),
        );
        return None;
    }
    let (rgb, kind) = match colour {
        Some(c) => (c, ChangeKind::ValueConverted),
        None => (vec![0.5, 0.5, 0.5], ChangeKind::DefaultApplied),
    };
    let props = m.make(
        "IfcSurfaceRenderingProperties",
        &[
            ("AmbientIntensity", Value::Real(1.0)),
            (
                "DiffuseColor",
                Value::List(rgb.into_iter().map(Value::Real).collect()),
            ),
            ("Transparency", Value::Real(transparency.clamp(0.0, 1.0))),
        ],
    )?;
    m.note(
        kind,
        name,
        Some("Styles"),
        Some("surface style elements"),
        Some("IfcSurfaceRenderingProperties"),
    );
    let side = match m.src.get(id, "Side") {
        Ok(Value::Enumeration(e)) => e,
        _ => "BOTH".into(),
    };
    m.make(
        "IfcSurfaceStyleUsage",
        &[
            (
                "AppliedTo",
                Value::List(applied.into_iter().map(Value::Ref).collect()),
            ),
            ("Style", Value::Ref(id)),
            ("Side", Value::Enumeration(side)),
        ],
    )?;
    let label = match m.src.get(id, "Name") {
        Ok(Value::String(s)) => s,
        _ => "Style".into(),
    };
    build(
        m,
        "IfcSurfaceStyle",
        &[
            ("Name", Value::String(label)),
            ("Properties", Value::List(vec![Value::Ref(props)])),
        ],
    )
}

/// An IfcRelConnectsPorts of IFC2x2 (two ports) as one of IFC2X (the two
/// distribution flow elements the ports belong to, and the flow direction
/// of the first port); dropped when the ports do not lead to two of them.
fn connects_ports_2x(m: &mut Migrator<'_>, id: u64, name: &str) -> Option<Record> {
    let flow = m.d.entity_by_name("IfcDistributionFlowElement")?.id;
    let element = |m: &mut Migrator<'_>, attr: &str| -> Option<u64> {
        let port = m.src.get(id, attr).ok().as_ref().and_then(reff)?;
        users(m, port, "IfcRelConnectsPortToElement.RelatingPort")
            .into_iter()
            .find_map(|rel| {
                m.src
                    .get(rel, "RelatedElement")
                    .ok()
                    .as_ref()
                    .and_then(reff)
            })
            .filter(|e| {
                m.targets_of(*e)
                    .is_ok_and(|ts| ts.iter().any(|&t| t == flow || m.d.is_subtype_of(t, flow)))
            })
    };
    let a = element(m, "RelatingPort");
    let b = element(m, "RelatedPort");
    let (Some(a), Some(b)) = (a, b) else {
        m.note(
            ChangeKind::EntityDropped,
            name,
            None,
            None,
            Some("ports of no distribution flow element"),
        );
        return None;
    };
    if a == b {
        m.note(
            ChangeKind::EntityDropped,
            name,
            None,
            None,
            Some("ports of one element"),
        );
        return None;
    }
    let direction = m
        .src
        .get(id, "RelatingPort")
        .ok()
        .as_ref()
        .and_then(reff)
        .and_then(|p| match m.src.get(p, "FlowDirection") {
            Ok(Value::Enumeration(e)) => Some(e),
            _ => None,
        })
        .unwrap_or_else(|| "NOTDEFINED".into());
    m.note(
        ChangeKind::ValueConverted,
        name,
        Some("RelatingPort"),
        Some("ports"),
        Some("the elements of the ports"),
    );
    let mut values: Vec<(&str, Value)> = Vec::new();
    for a in ["GlobalId", "OwnerHistory", "Name", "Description"] {
        if let Ok(v) = m.src.get(id, a) {
            values.push((a, v));
        }
    }
    values.push(("RelatingElement", Value::Ref(a)));
    values.push(("RelatedElement", Value::Ref(b)));
    values.push(("FlowDirection", Value::Enumeration(direction)));
    build(m, "IfcRelConnectsPorts", &values)
}

/// The boundaries of an IfcCurveBoundedPlane as 2D composite curves (IFC2X
/// requires them): another bounded curve becomes the one segment of a new
/// Ifc2DCompositeCurve.
fn boundaries_2d_composite(
    m: &mut Migrator<'_>,
    id: u64,
    entity: &str,
    layout: &[ifcforge_schema::ir::Slot],
    params: &mut [Value],
) {
    let (Some(composite), Some(bounded)) = (
        m.d.entity_by_name("Ifc2DCompositeCurve").map(|e| e.id),
        m.d.entity_by_name("IfcBoundedCurve").map(|e| e.id),
    ) else {
        return;
    };
    let below = |m: &mut Migrator<'_>, c: u64, e| {
        m.targets_of(c)
            .is_ok_and(|ts| ts.iter().any(|&t| t == e || m.d.is_subtype_of(t, e)))
    };
    let as_composite = |m: &mut Migrator<'_>, c: u64| -> Option<u64> {
        if below(m, c, composite) {
            return Some(c);
        }
        if !below(m, c, bounded) {
            return None;
        }
        let seg = m.make(
            "IfcCompositeCurveSegment",
            &[
                ("Transition", Value::Enumeration("CONTINUOUS".into())),
                ("SameSense", Value::Enumeration("T".into())),
                ("ParentCurve", Value::Ref(c)),
            ],
        )?;
        let new = m.make(
            "Ifc2DCompositeCurve",
            &[
                ("Segments", Value::List(vec![Value::Ref(seg)])),
                ("SelfIntersect", Value::Enumeration("F".into())),
            ],
        )?;
        m.note(
            ChangeKind::ValueConverted,
            entity,
            Some("OuterBoundary"),
            Some("a curve"),
            Some("Ifc2DCompositeCurve"),
        );
        Some(new)
    };
    for (k, slot) in layout.iter().enumerate() {
        let attr = slot.name.as_str();
        if attr.eq_ignore_ascii_case("OuterBoundary") {
            if let Some(c) = m.src.get(id, attr).ok().as_ref().and_then(reff) {
                if let Some(v) = as_composite(m, c) {
                    params[k] = Value::Ref(v);
                }
            }
        } else if attr.eq_ignore_ascii_case("InnerBoundaries") {
            let mut out = Vec::new();
            for c in list(m.src.get(id, attr).unwrap_or(Value::Null)) {
                if let Some(v) = reff(&c).and_then(|c| as_composite(m, c)) {
                    out.push(Value::Ref(v));
                }
            }
            params[k] = Value::List(out);
        }
    }
}

/// The latitude and longitude of a site as IFC2X writes them: degrees,
/// minutes and seconds, each positive (a negative angle as 360 minus it),
/// without millionths of a second.
fn compound_angles(
    m: &mut Migrator<'_>,
    id: u64,
    entity: &str,
    layout: &[ifcforge_schema::ir::Slot],
    params: &mut [Value],
) {
    for (k, slot) in layout.iter().enumerate() {
        let attr = slot.name.as_str();
        if !attr.eq_ignore_ascii_case("RefLatitude") && !attr.eq_ignore_ascii_case("RefLongitude") {
            continue;
        }
        let parts: Vec<i64> = list(m.src.get(id, attr).unwrap_or(Value::Null))
            .iter()
            .filter_map(int)
            .collect();
        if parts.len() < 3 {
            continue;
        }
        if parts.len() == 3 && parts.iter().all(|p| *p >= 0) && parts[0] < 360 {
            continue;
        }
        let scale = [1.0, 60.0, 3600.0, 3.6e9];
        let mut deg: f64 = parts.iter().zip(scale).map(|(p, s)| *p as f64 / s).sum();
        deg = deg.rem_euclid(360.0);
        let mut secs = (deg * 3600.0).round() as i64;
        if secs >= 360 * 3600 {
            secs -= 360 * 3600;
        }
        let (d, mi, s) = (secs / 3600, secs / 60 % 60, secs % 60);
        m.note(
            ChangeKind::ValueConverted,
            entity,
            Some(attr),
            Some(&format!("{parts:?}")),
            Some(&format!("[{d}, {mi}, {s}]")),
        );
        params[k] = Value::List(vec![
            Value::Integer(d),
            Value::Integer(mi),
            Value::Integer(s),
        ]);
    }
}

/// A space boundary with no building element (a virtual boundary of
/// IFC2x3) gets an IfcVirtualElement, which IFC4 requires, contained in
/// the space it bounds.
fn virtual_element(
    m: &mut Migrator<'_>,
    id: u64,
    entity: &str,
    layout: &[ifcforge_schema::ir::Slot],
    params: &mut [Value],
) {
    let at = |n: &str| layout.iter().position(|s| s.name.eq_ignore_ascii_case(n));
    let (Some(k), Some(sp)) = (at("RelatedBuildingElement"), at("RelatingSpace")) else {
        return;
    };
    if !matches!(params[k], Value::Null) {
        return;
    }
    let Some(space) = reff(&params[sp]) else {
        return;
    };
    let Some(v) = m.new_instance(
        "IfcVirtualElement",
        id,
        0x7669_7274_7561_6c00,
        &[("Name", Value::String("Virtual boundary".into()))],
    ) else {
        return;
    };
    m.new_instance(
        "IfcRelContainedInSpatialStructure",
        id,
        0x636f_6e74_6169_6e00,
        &[
            ("RelatedElements", Value::List(vec![Value::Ref(v)])),
            ("RelatingStructure", Value::Ref(space)),
        ],
    );
    m.note(
        ChangeKind::DefaultApplied,
        entity,
        Some("RelatedBuildingElement"),
        None,
        Some("a new IfcVirtualElement, contained in the space"),
    );
    params[k] = Value::Ref(v);
}

/// The true north of a representation context is a 2D direction from IFC4
/// on (rule North2D): a 3D one becomes its projection on the XY plane.
fn true_north_2d(
    m: &mut Migrator<'_>,
    entity: &str,
    layout: &[ifcforge_schema::ir::Slot],
    params: &mut [Value],
) {
    let Some(k) = layout
        .iter()
        .position(|s| s.name.eq_ignore_ascii_case("TrueNorth"))
    else {
        return;
    };
    let Some(dir) = reff(&params[k]) else {
        return;
    };
    let ratios: Vec<f64> = list(m.src.get(dir, "DirectionRatios").unwrap_or(Value::Null))
        .iter()
        .filter_map(num)
        .collect();
    if ratios.len() != 3 {
        return;
    }
    let (x, y, z) = (ratios[0], ratios[1], ratios[2]);
    let new = if x.hypot(y) > 1e-12 {
        m.make(
            "IfcDirection",
            &[(
                "DirectionRatios",
                Value::List(vec![Value::Real(x), Value::Real(y)]),
            )],
        )
    } else {
        None
    };
    let kind = if z.abs() > 1e-9 * x.hypot(y).max(1.0) {
        ChangeKind::Transformed
    } else {
        ChangeKind::ValueConverted
    };
    m.note(
        kind,
        entity,
        Some("TrueNorth"),
        Some("a 3D direction"),
        Some(if new.is_some() {
            "its 2D projection"
        } else {
            "none (vertical)"
        }),
    );
    params[k] = new.map_or(Value::Null, Value::Ref);
}

/// The name of `#id` when it is an IfcPropertySet.
fn pset_name(m: &Migrator<'_>, id: u64) -> Option<String> {
    let inst = m.src.instance(id).ok()?;
    let ifcforge_step::InstanceBody::Simple(r) = &inst.body else {
        return None;
    };
    if !r.name.eq_ignore_ascii_case("IfcPropertySet") {
        return None;
    }
    match m.src.get(id, "Name") {
        Ok(Value::String(s)) => Some(s),
        _ => None,
    }
}

/// The property sets to rename so that no object or type has two of one
/// name (IFC4 rule UniquePropertySetNames; IFC2x3 allows it and Revit
/// writes it): the later ones of a name, by id, become `Name (2)`...
fn pset_renames(m: &mut Migrator<'_>) -> std::collections::HashMap<u64, String> {
    let mut out: std::collections::HashMap<u64, String> = std::collections::HashMap::new();
    let q = m.src.query();
    let mut groups: Vec<Vec<u64>> = Vec::new();
    for o in m.src.instances_of("IfcObject", true).unwrap_or_default() {
        let mut psets: Vec<u64> = q
            .used_in(o, "IfcRelDefinesByProperties.RelatedObjects")
            .unwrap_or_default()
            .into_iter()
            .filter_map(|rel| {
                m.src
                    .get(rel, "RelatingPropertyDefinition")
                    .ok()
                    .as_ref()
                    .and_then(reff)
            })
            .collect();
        if psets.len() > 1 {
            psets.sort_unstable();
            psets.dedup();
            groups.push(psets);
        }
        // Processed by groups of objects, to keep memory small.
        if groups.len() >= 4096 {
            rename_groups(m, &mut groups, &mut out);
        }
    }
    for t in m
        .src
        .instances_of("IfcTypeObject", true)
        .unwrap_or_default()
    {
        let mut psets: Vec<u64> = list(m.src.get(t, "HasPropertySets").unwrap_or(Value::Null))
            .iter()
            .filter_map(reff)
            .collect();
        if psets.len() > 1 {
            psets.sort_unstable();
            psets.dedup();
            groups.push(psets);
        }
    }
    rename_groups(m, &mut groups, &mut out);
    out
}

fn rename_groups(
    m: &Migrator<'_>,
    groups: &mut Vec<Vec<u64>>,
    out: &mut std::collections::HashMap<u64, String>,
) {
    for psets in groups.drain(..) {
        let mut seen: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
        for p in psets {
            let Some(name) = pset_name(m, p) else {
                continue;
            };
            let now = out.get(&p).cloned().unwrap_or_else(|| name.clone());
            let n = seen.entry(now.clone()).or_insert(0);
            *n += 1;
            if *n == 1 || out.contains_key(&p) {
                continue;
            }
            let mut k = *n;
            let mut new = format!("{name} ({k})");
            while seen.contains_key(&new) {
                k += 1;
                new = format!("{name} ({k})");
            }
            seen.insert(new.clone(), 1);
            out.insert(p, new);
        }
    }
}

/// A property set as IFC4 requires it: renamed when an object or a type
/// has another of its name, and without a second property of one name
/// (rule UniquePropertyNames: the first one is kept).
fn unique_names(
    m: &mut Migrator<'_>,
    id: u64,
    entity: &str,
    layout: &[ifcforge_schema::ir::Slot],
    params: &mut [Value],
) {
    if m.pset_renames.is_none() {
        let r = pset_renames(m);
        m.pset_renames = Some(r);
    }
    let at = |n: &str| layout.iter().position(|s| s.name.eq_ignore_ascii_case(n));
    if let (Some(k), Some(new)) = (
        at("Name"),
        m.pset_renames.as_ref().and_then(|r| r.get(&id)).cloned(),
    ) {
        m.note(
            ChangeKind::ValueConverted,
            entity,
            Some("Name"),
            Some("a name another property set of the object has"),
            Some("the name numbered"),
        );
        params[k] = Value::String(new);
    }
    let Some(k) = at("HasProperties") else { return };
    let Value::List(items) = &params[k] else {
        return;
    };
    let mut names = std::collections::HashSet::new();
    let mut kept = Vec::with_capacity(items.len());
    let mut dropped = 0;
    for v in items {
        let name = reff(v).and_then(|p| match m.src.get(p, "Name") {
            Ok(Value::String(s)) => Some(s),
            _ => None,
        });
        if let Some(n) = name {
            if !names.insert(n) {
                dropped += 1;
                continue;
            }
        }
        kept.push(v.clone());
    }
    if dropped > 0 {
        params[k] = Value::List(kept);
        m.note(
            ChangeKind::ValueDropped,
            entity,
            Some("HasProperties"),
            Some(&format!(
                "{dropped} property(ies) of a name already in the set"
            )),
            Some("the first of each name"),
        );
    }
}

/// A number from a name, for the ids of the instances made from it.
fn salt_of(name: &str) -> u128 {
    name.bytes().fold(0x6d6f_7665_6400_0000_u128, |h, b| {
        (h ^ u128::from(b)).wrapping_mul(0x0100_0000_0000_0000_0000_013b)
    })
}

/// The properties of a standard property set that moved to another one in
/// the target (table `property`): they go into a new property set of that
/// name, related to the same objects; the set is renamed when all of its
/// properties moved.
fn property_moves(
    m: &mut Migrator<'_>,
    id: u64,
    entity: &str,
    layout: &[ifcforge_schema::ir::Slot],
    params: &mut [Value],
) {
    let at = |n: &str| layout.iter().position(|s| s.name.eq_ignore_ascii_case(n));
    let (Some(nk), Some(hk)) = (at("Name"), at("HasProperties")) else {
        return;
    };
    let Ok(Value::String(pset)) = m.src.get(id, "Name") else {
        return;
    };
    let moves: Vec<(String, String)> = m
        .table
        .moves
        .iter()
        .filter(|(p, _, _)| p.eq_ignore_ascii_case(&pset))
        .map(|(_, prop, to)| (prop.clone(), to.clone()))
        .collect();
    if moves.is_empty() {
        return;
    }
    let Value::List(items) = &params[hk] else {
        return;
    };
    let mut stay = Vec::new();
    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    for v in items {
        let name = reff(v).and_then(|p| match m.src.get(p, "Name") {
            Ok(Value::String(s)) => Some(s),
            _ => None,
        });
        let to = name.and_then(|n| {
            moves
                .iter()
                .find(|(prop, _)| prop.eq_ignore_ascii_case(&n))
                .map(|(_, to)| to.clone())
        });
        match to {
            Some(to) => match groups.iter_mut().find(|(g, _)| *g == to) {
                Some((_, list)) => list.push(v.clone()),
                None => groups.push((to, vec![v.clone()])),
            },
            None => stay.push(v.clone()),
        }
    }
    if groups.is_empty() {
        return;
    }
    if stay.is_empty() && groups.len() == 1 {
        let to = groups.remove(0).0;
        m.note(
            ChangeKind::ValueMapped,
            entity,
            Some("Name"),
            Some(&pset),
            Some(&to),
        );
        params[nk] = Value::String(to);
        return;
    }
    params[hk] = Value::List(stay);
    let rels = users(
        m,
        id,
        "IfcRelDefinesByProperties.RelatingPropertyDefinition",
    );
    for (to, props) in groups {
        let salt = salt_of(&to);
        let Some(new) = m.new_instance(
            "IfcPropertySet",
            id,
            salt,
            &[
                ("Name", Value::String(to.clone())),
                ("HasProperties", Value::List(props)),
            ],
        ) else {
            continue;
        };
        for &rel in &rels {
            let objects: Vec<Value> = list(m.src.get(rel, "RelatedObjects").unwrap_or(Value::Null))
                .into_iter()
                .filter(|o| reff(o).is_some_and(|o| m.targets_of(o).is_ok()))
                .collect();
            if objects.is_empty() {
                continue;
            }
            m.new_instance(
                "IfcRelDefinesByProperties",
                rel,
                salt ^ 0x7265_6c00,
                &[
                    ("RelatedObjects", Value::List(objects)),
                    ("RelatingPropertyDefinition", Value::Ref(new)),
                ],
            );
        }
        m.note(
            ChangeKind::ValueConverted,
            entity,
            Some("HasProperties"),
            Some(&format!("properties of {pset}")),
            Some(&format!("a new {to}")),
        );
    }
}

/// A property set, the properties moved into it and the slots emptied.
type Moved = (String, Vec<(String, Value)>, Vec<usize>);

/// Deprecated attributes whose values become properties (table
/// `attribute-into`). On an instance of the entity: the values leave the
/// attributes and go into the property set of that name the instance
/// already has (when it comes later in the file and belongs to it alone),
/// or into a new one. On a property set: the properties waiting for it are
/// added (those it lacks).
fn attribute_moves(
    m: &mut Migrator<'_>,
    id: u64,
    entity: &str,
    layout: &[ifcforge_schema::ir::Slot],
    params: &mut [Value],
) {
    let at = |n: &str| layout.iter().position(|s| s.name.eq_ignore_ascii_case(n));
    if entity.eq_ignore_ascii_case("IfcPropertySet") {
        let Some(extra) = m.pending_props.remove(&id) else {
            return;
        };
        let Some(k) = at("HasProperties") else { return };
        let mut items = match &params[k] {
            Value::List(v) => v.clone(),
            _ => Vec::new(),
        };
        let have: Vec<String> = items
            .iter()
            .filter_map(|v| match reff(v).map(|p| m.src.get(p, "Name")) {
                Some(Ok(Value::String(s))) => Some(s),
                _ => None,
            })
            .collect();
        for (prop, v) in extra {
            if have.iter().any(|h| h.eq_ignore_ascii_case(&prop)) {
                continue;
            }
            if let Some(p) = single_property(m, &prop, v) {
                items.push(Value::Ref(p));
            }
        }
        params[k] = Value::List(items);
        return;
    }
    let rules: Vec<(String, String, String, String)> = m
        .table
        .into_psets
        .iter()
        .filter(|(e, ..)| e.eq_ignore_ascii_case(entity))
        .map(|(_, a, p, prop, ty)| (a.clone(), p.clone(), prop.clone(), ty.clone()))
        .collect();
    // (property set, [(property, value)]), and the slots emptied.
    let mut groups: Vec<Moved> = Vec::new();
    for (attr, pset, prop, ty) in rules {
        let Some(k) = at(&attr) else { continue };
        if matches!(params[k], Value::Null) {
            continue;
        }
        let v = Value::Typed(ty, Box::new(params[k].clone()));
        match groups.iter_mut().find(|(p, ..)| *p == pset) {
            Some((_, props, slots)) => {
                props.push((prop, v));
                slots.push(k);
            }
            None => groups.push((pset, vec![(prop, v)], vec![k])),
        }
    }
    if groups.is_empty() {
        return;
    }
    let rels = users(m, id, "IfcRelDefinesByProperties.RelatedObjects");
    let here = Population::position(m.src, id);
    for (pset, props, slots) in groups {
        // A property set of that name of this instance alone, written later.
        let existing = rels.iter().find_map(|&rel| {
            let p = m.src.get(rel, "RelatingPropertyDefinition").ok().as_ref().and_then(reff)?;
            let named = matches!(m.src.get(p, "Name"), Ok(Value::String(n)) if n.eq_ignore_ascii_case(&pset));
            let alone = list(m.src.get(rel, "RelatedObjects").unwrap_or(Value::Null)).len() == 1;
            let later = Population::position(m.src, p) > here;
            named.then_some((p, alone && later))
        });
        match existing {
            Some((p, true)) => {
                m.pending_props.entry(p).or_default().extend(props);
            }
            // Shared, or already written: the attributes stay.
            Some((_, false)) => continue,
            None => {
                let mut refs = Vec::new();
                for (prop, v) in props {
                    if let Some(p) = single_property(m, &prop, v) {
                        refs.push(Value::Ref(p));
                    }
                }
                let salt = salt_of(&pset);
                let Some(new) = m.new_instance(
                    "IfcPropertySet",
                    id,
                    salt,
                    &[
                        ("Name", Value::String(pset.clone())),
                        ("HasProperties", Value::List(refs)),
                    ],
                ) else {
                    continue;
                };
                m.new_instance(
                    "IfcRelDefinesByProperties",
                    id,
                    salt ^ 0x7265_6c00,
                    &[
                        ("RelatedObjects", Value::List(vec![Value::Ref(id)])),
                        ("RelatingPropertyDefinition", Value::Ref(new)),
                    ],
                );
            }
        }
        for k in slots {
            m.note(
                ChangeKind::ValueConverted,
                entity,
                Some(&layout[k].name),
                Some("a deprecated attribute"),
                Some(&format!("a property of {pset}")),
            );
            params[k] = Value::Null;
        }
    }
}

/// A new IfcPropertySingleValue.
fn single_property(m: &mut Migrator<'_>, name: &str, v: Value) -> Option<u64> {
    m.make(
        "IfcPropertySingleValue",
        &[
            ("Name", Value::String(name.to_string())),
            ("NominalValue", v),
        ],
    )
}

/// The values of `r` a property set made from its attributes keeps:
/// (attribute, typed value), and the attributes whose values it cannot
/// keep (enumerations, references, lists).
fn attribute_values(m: &Migrator<'_>, r: &Record) -> (Vec<(String, Value)>, Vec<String>) {
    let (mut kept, mut lost) = (Vec::new(), Vec::new());
    let Some(e) = m.s.entity_by_name(&r.name) else {
        return (kept, lost);
    };
    const ROOT: [&str; 4] = ["GlobalId", "OwnerHistory", "Name", "Description"];
    for (slot, v) in e.layout.iter().zip(&r.params) {
        if ROOT.iter().any(|n| n.eq_ignore_ascii_case(&slot.name)) {
            continue;
        }
        let ty = match &slot.ty {
            ifcforge_schema::TypeRef::Defined { name, .. } => up(name),
            _ => String::new(),
        };
        match v {
            Value::Null | Value::Derived => {}
            Value::Real(_) | Value::Integer(_) | Value::String(_) if !ty.is_empty() => {
                kept.push((slot.name.clone(), Value::Typed(ty, Box::new(v.clone()))));
            }
            _ => lost.push(slot.name.clone()),
        }
    }
    (kept, lost)
}

/// Instances that conversions would leave with nothing, removed before the
/// conversion with what depends on them: entities made into property sets
/// with no value to keep, and addresses that only buildings and sites have
/// (moved into their property sets).
pub(super) fn find_empty(m: &mut Migrator<'_>) {
    let psets: Vec<String> = m
        .table
        .transforms
        .iter()
        .filter(|(_, w)| w.as_str() == "pset-from-attributes")
        .map(|(e, _)| e.clone())
        .collect();
    for e in psets {
        for id in m.src.instances_of(&e, false).unwrap_or_default() {
            let Ok(inst) = m.src.instance(id) else {
                continue;
            };
            let ifcforge_step::InstanceBody::Simple(r) = &inst.body else {
                continue;
            };
            if attribute_values(m, r).0.is_empty() {
                m.orphans.insert(id);
            }
        }
    }
    let holders: Vec<String> = m
        .table
        .adjust
        .iter()
        .filter(|(_, w)| w.iter().any(|w| w == "address-pset"))
        .map(|(e, _)| e.clone())
        .collect();
    if holders.is_empty() {
        return;
    }
    let q = m.src.query();
    for a in m
        .src
        .instances_of("IfcPostalAddress", false)
        .unwrap_or_default()
    {
        let users = q.used_in(a, "").unwrap_or_default();
        let only = !users.is_empty()
            && users.iter().all(|&u| {
                m.entity_name_of(u)
                    .is_some_and(|n| holders.iter().any(|h| h.eq_ignore_ascii_case(&n)))
            });
        if only {
            m.orphans.insert(a);
        }
    }
}

/// An entity deprecated in favour of a standard property set of the same
/// name with `Pset_` (IfcDoorLiningProperties as Pset_DoorLiningProperties):
/// its values become properties; enumerations and references are dropped.
fn pset_from_attributes(m: &mut Migrator<'_>, r: &Record, name: &str) -> Option<Record> {
    let (kept, lost) = attribute_values(m, r);
    if kept.is_empty() {
        return None;
    }
    let mut props = Vec::new();
    for (prop, v) in kept {
        if let Some(p) = single_property(m, &prop, v) {
            props.push(Value::Ref(p));
        }
    }
    for a in &lost {
        m.note(
            ChangeKind::ValueDropped,
            name,
            Some(a),
            Some("a value no standard property holds"),
            None,
        );
    }
    let pset = format!("Pset_{}", name.get(3..).unwrap_or(name));
    m.note(
        ChangeKind::Transformed,
        name,
        None,
        Some("a deprecated entity"),
        Some(&pset),
    );
    let at = |n: &str| {
        m.s.entity_by_name(&r.name)
            .and_then(|e| e.layout.iter().position(|s| s.name.eq_ignore_ascii_case(n)))
            .and_then(|k| r.params.get(k).cloned())
            .unwrap_or(Value::Null)
    };
    let (gid, owner, label) = (at("GlobalId"), at("OwnerHistory"), at("Name"));
    build(
        m,
        "IfcPropertySet",
        &[
            ("GlobalId", gid),
            ("OwnerHistory", owner),
            ("Name", Value::String(pset.clone())),
            ("Description", label),
            ("HasProperties", Value::List(props)),
        ],
    )
}

/// IfcRelConnectsPortToElement (deprecated in IFC4.3) as the IfcRelNests
/// of the element and its port.
fn port_nests(m: &mut Migrator<'_>, id: u64, name: &str) -> Option<Record> {
    let src = m.src;
    let port = src.get(id, "RelatingPort").ok().as_ref().and_then(reff)?;
    let element = src.get(id, "RelatedElement").ok().as_ref().and_then(reff)?;
    if m.targets_of(port).is_err() || m.targets_of(element).is_err() {
        return None;
    }
    m.note(
        ChangeKind::Transformed,
        name,
        None,
        Some("a port connected to its element"),
        Some("IfcRelNests"),
    );
    let get = |a: &str| src.get(id, a).unwrap_or(Value::Null);
    build(
        m,
        "IfcRelNests",
        &[
            ("GlobalId", get("GlobalId")),
            ("OwnerHistory", get("OwnerHistory")),
            ("Name", get("Name")),
            ("Description", get("Description")),
            ("RelatingObject", Value::Ref(element)),
            ("RelatedObjects", Value::List(vec![Value::Ref(port)])),
        ],
    )
}

/// The postal address of a building or a site (deprecated in IFC4.3) as
/// its property set Pset_Address.
fn address_pset(
    m: &mut Migrator<'_>,
    id: u64,
    entity: &str,
    layout: &[ifcforge_schema::ir::Slot],
    params: &mut [Value],
) {
    let Some(k) = layout.iter().position(|s| {
        s.name.eq_ignore_ascii_case("BuildingAddress") || s.name.eq_ignore_ascii_case("SiteAddress")
    }) else {
        return;
    };
    let Some(a) = m.src.get(id, &layout[k].name).ok().as_ref().and_then(reff) else {
        return;
    };
    if !m
        .entity_name_of(a)
        .is_some_and(|n| n.eq_ignore_ascii_case("IfcPostalAddress"))
    {
        return;
    }
    let text = |v: Value| match v {
        Value::String(s) if !s.trim().is_empty() => Some(s),
        _ => None,
    };
    let mut props = Vec::new();
    for (attr, prop, ty) in [
        ("Description", "Description", "IFCTEXT"),
        ("UserDefinedPurpose", "UserDefinedPurpose", "IFCLABEL"),
        ("InternalLocation", "InternalLocation", "IFCLABEL"),
        ("PostalBox", "PostalBox", "IFCLABEL"),
        ("Town", "Town", "IFCLABEL"),
        ("Region", "Region", "IFCLABEL"),
        ("PostalCode", "PostalCode", "IFCLABEL"),
        ("Country", "Country", "IFCLABEL"),
    ] {
        if let Some(s) = text(m.src.get(a, attr).unwrap_or(Value::Null)) {
            let v = Value::Typed(ty.into(), Box::new(Value::String(s)));
            if let Some(p) = single_property(m, prop, v) {
                props.push(Value::Ref(p));
            }
        }
    }
    let lines: Vec<Value> = list(m.src.get(a, "AddressLines").unwrap_or(Value::Null))
        .into_iter()
        .filter_map(text)
        .map(|s| Value::Typed("IFCLABEL".into(), Box::new(Value::String(s))))
        .collect();
    if !lines.is_empty() {
        if let Some(p) = m.make(
            "IfcPropertyListValue",
            &[
                ("Name", Value::String("AddressLines".into())),
                ("ListValues", Value::List(lines)),
            ],
        ) {
            props.push(Value::Ref(p));
        }
    }
    params[k] = Value::Null;
    if props.is_empty() {
        m.note(
            ChangeKind::ValueDropped,
            entity,
            Some(&layout[k].name),
            Some("an empty address (deprecated)"),
            None,
        );
        return;
    }
    let salt = salt_of("Pset_Address");
    let Some(new) = m.new_instance(
        "IfcPropertySet",
        id,
        salt,
        &[
            ("Name", Value::String("Pset_Address".into())),
            ("HasProperties", Value::List(props)),
        ],
    ) else {
        return;
    };
    m.new_instance(
        "IfcRelDefinesByProperties",
        id,
        salt ^ 0x7265_6c00,
        &[
            ("RelatedObjects", Value::List(vec![Value::Ref(id)])),
            ("RelatingPropertyDefinition", Value::Ref(new)),
        ],
    );
    m.note(
        ChangeKind::ValueConverted,
        entity,
        Some(&layout[k].name),
        Some("a postal address (deprecated)"),
        Some("Pset_Address"),
    );
}

/// IFC2x associates materials with elements only: the other objects are
/// left out (the relationship goes when none is left).
fn material_elements(
    m: &mut Migrator<'_>,
    entity: &str,
    layout: &[ifcforge_schema::ir::Slot],
    params: &mut [Value],
) {
    let Some(k) = layout
        .iter()
        .position(|s| s.name.eq_ignore_ascii_case("RelatedObjects"))
    else {
        return;
    };
    let Value::List(items) = &params[k] else {
        return;
    };
    let Some(element) = m.d.entity_by_name("IfcElement").map(|e| e.id) else {
        return;
    };
    let mut kept = Vec::with_capacity(items.len());
    let mut dropped = 0;
    for v in items {
        let ok = reff(v).is_some_and(|o| {
            m.targets_of(o).is_ok_and(|t| {
                t.iter()
                    .any(|&e| e == element || m.d.is_subtype_of(e, element))
            })
        });
        if ok {
            kept.push(v.clone());
        } else {
            dropped += 1;
        }
    }
    if dropped > 0 {
        m.note(
            ChangeKind::ValueDropped,
            entity,
            Some("RelatedObjects"),
            Some(&format!("{dropped} object(s) other than elements")),
            None,
        );
        params[k] = Value::List(kept);
    }
}

/// The decompositions of one object by relationships of one entity, when
/// it has several: relating object → relationships, by id.
fn decompositions(m: &Migrator<'_>) -> std::collections::HashMap<u64, Vec<u64>> {
    let mut by: std::collections::HashMap<(u64, String), Vec<u64>> =
        std::collections::HashMap::new();
    for r in m
        .src
        .instances_of("IfcRelDecomposes", true)
        .unwrap_or_default()
    {
        let Some(o) = m.src.get(r, "RelatingObject").ok().as_ref().and_then(reff) else {
            continue;
        };
        let e = m.entity_name_of(r).unwrap_or_default();
        by.entry((o, e)).or_default().push(r);
    }
    let mut out = std::collections::HashMap::new();
    for ((_, _), mut rels) in by {
        if rels.len() > 1 {
            rels.sort_unstable();
            for &r in &rels {
                out.insert(r, rels.clone());
            }
        }
    }
    out
}

/// IFC2x allows one decomposition per object: the relationships of one
/// entity that decompose an object are merged into the first.
fn single_decomposition(
    m: &mut Migrator<'_>,
    id: u64,
    entity: &str,
    layout: &[ifcforge_schema::ir::Slot],
    params: &mut [Value],
) {
    if m.decompositions.is_none() {
        let d = decompositions(m);
        m.decompositions = Some(d);
    }
    let Some(rels) = m.decompositions.as_ref().and_then(|d| d.get(&id)).cloned() else {
        return;
    };
    let Some(k) = layout
        .iter()
        .position(|s| s.name.eq_ignore_ascii_case("RelatedObjects"))
    else {
        return;
    };
    if rels[0] != id {
        // Merged into the first: emptied, the relationship goes.
        params[k] = Value::List(Vec::new());
        return;
    }
    let mut items = match &params[k] {
        Value::List(v) => v.clone(),
        _ => Vec::new(),
    };
    let mut seen: std::collections::HashSet<u64> = items.iter().filter_map(reff).collect();
    for &r in &rels[1..] {
        for v in list(m.src.get(r, "RelatedObjects").unwrap_or(Value::Null)) {
            let Some(o) = reff(&v) else { continue };
            if seen.insert(o) && m.targets_of(o).is_ok() {
                items.push(Value::Ref(o));
            }
        }
    }
    params[k] = Value::List(items);
    m.note(
        ChangeKind::ValueConverted,
        entity,
        Some("RelatedObjects"),
        Some(&format!("{} decompositions of one object", rels.len())),
        Some("one"),
    );
}

/// What changes in the properties of standard property sets (tables
/// `property-name`, `property-type`): the new name, the old and new
/// value types.
pub(crate) type StandardChange = (Option<String>, Option<(String, String)>);
type Standard = std::collections::HashMap<u64, StandardChange>;

fn standard(m: &Migrator<'_>) -> Standard {
    let mut out = Standard::new();
    let t = m.table;
    if t.retypes.is_empty() && t.prop_renames.is_empty() {
        return out;
    }
    for pset in m
        .src
        .instances_of("IfcPropertySet", true)
        .unwrap_or_default()
    {
        let Ok(Value::String(name)) = m.src.get(pset, "Name") else {
            continue;
        };
        let renames: Vec<(String, String)> = t
            .prop_renames
            .iter()
            .filter(|(p, _, _)| p.eq_ignore_ascii_case(&name))
            .map(|(_, a, b)| (a.clone(), b.clone()))
            .collect();
        let retypes: Vec<(String, (String, String))> = t
            .retypes
            .iter()
            .filter(|(p, _, _, _)| p.eq_ignore_ascii_case(&name))
            .map(|(_, a, o, n)| (a.clone(), (o.clone(), n.clone())))
            .collect();
        if retypes.is_empty() && renames.is_empty() {
            continue;
        }
        let props: Vec<(u64, String)> =
            list(m.src.get(pset, "HasProperties").unwrap_or(Value::Null))
                .iter()
                .filter_map(reff)
                .filter_map(|p| match m.src.get(p, "Name") {
                    Ok(Value::String(n)) => Some((p, n)),
                    _ => None,
                })
                .collect();
        for (p, n) in &props {
            // Not renamed onto a name the set has already.
            let rename = renames
                .iter()
                .find(|(a, _)| a.eq_ignore_ascii_case(n))
                .map(|(_, b)| b.clone())
                .filter(|new| !props.iter().any(|(_, o)| o.eq_ignore_ascii_case(new)));
            let retype = retypes
                .iter()
                .find(|(a, _)| a.eq_ignore_ascii_case(n))
                .map(|(_, b)| b.clone());
            if rename.is_some() || retype.is_some() {
                out.insert(*p, (rename, retype));
            }
        }
    }
    out
}

/// `standard-properties`: a property of a standard property set renamed
/// (table `property-name`) takes its new name; one whose value type
/// changed (table `property-type`) has a value of the old type take the
/// new type when the value meets the type's rules (an IfcInteger count becomes an
/// IfcCountMeasure; a zero IfcLengthMeasure stays, IfcPositiveLengthMeasure
/// not allowing it).
fn standard_properties(
    m: &mut Migrator<'_>,
    id: u64,
    entity: &str,
    layout: &[ifcforge_schema::ir::Slot],
    params: &mut [Value],
) {
    if m.standard.is_none() {
        let r = standard(m);
        m.standard = Some(r);
    }
    let Some((rename, retype)) = m.standard.as_ref().and_then(|r| r.get(&id)).cloned() else {
        return;
    };
    let at = |n: &str| layout.iter().position(|s| s.name.eq_ignore_ascii_case(n));
    if let (Some(new), Some(k)) = (rename, at("Name")) {
        if let Value::String(old) = &params[k] {
            let old = old.clone();
            params[k] = Value::String(new.clone());
            m.note(
                ChangeKind::ValueMapped,
                entity,
                Some("Name"),
                Some(&old),
                Some(&new),
            );
        }
    }
    let (Some((from, ty)), Some(k)) = (retype, at("NominalValue")) else {
        return;
    };
    let Value::Typed(old, inner) = &params[k] else {
        return;
    };
    let d = m.d;
    let Some(t) = d.type_by_name(&ty) else {
        return;
    };
    // Only a value of the type the standard used before: another one is
    // what the author chose.
    if !old.eq_ignore_ascii_case(&from) || !select_allows(d, &layout[k].ty, t.id) {
        return;
    }
    let target = TypeRef::Defined {
        id: t.id,
        name: t.name.clone(),
    };
    let (value, val) = match (ultimate(d, &target), &**inner) {
        (TypeRef::Integer | TypeRef::Number, Value::Integer(i)) => {
            (Value::Integer(*i), ifcforge_eval::Val::Integer(*i))
        }
        (TypeRef::Real { .. }, Value::Integer(i)) => {
            (Value::Real(*i as f64), ifcforge_eval::Val::Real(*i as f64))
        }
        (TypeRef::Real { .. } | TypeRef::Number, Value::Real(x)) => {
            (Value::Real(*x), ifcforge_eval::Val::Real(*x))
        }
        (TypeRef::Integer, Value::Real(x)) if x.fract() == 0.0 && x.abs() < 9.0e15 => (
            Value::Integer(*x as i64),
            ifcforge_eval::Val::Integer(*x as i64),
        ),
        (TypeRef::String { width }, Value::String(text)) => {
            let n = text.chars().count() as i64;
            if let Some(w) = width
                && let ifcforge_schema::ir::Bound::Fixed(max) = w.width
                && n > max
            {
                return;
            }
            (
                Value::String(text.clone()),
                ifcforge_eval::Val::string(text),
            )
        }
        _ => return,
    };
    if !m.meets_type_rules(t.id, &val) {
        return;
    }
    let (old, new) = (old.clone(), t.name.clone());
    params[k] = Value::Typed(up(&new), Box::new(value));
    m.note(
        ChangeKind::ValueMapped,
        entity,
        Some("NominalValue"),
        Some(&old),
        Some(&new),
    );
}

/// `ports-connected`: the ports an element nests (IFC4) are connected to it
/// by an IfcRelConnectsPortToElement each (IFC2x3, whose ports must be so
/// connected and whose nests group objects of one type); the other nested
/// objects stay, the relationship being dropped when none does.
fn ports_connected(
    m: &mut Migrator<'_>,
    id: u64,
    entity: &str,
    layout: &[ifcforge_schema::ir::Slot],
    params: &mut [Value],
) {
    let at = |n: &str| layout.iter().position(|s| s.name.eq_ignore_ascii_case(n));
    let (Some(rk), Some(ok)) = (at("RelatingObject"), at("RelatedObjects")) else {
        return;
    };
    let d = m.d;
    let (Some(element), Some(port)) = (
        d.entity_by_name("IfcElement").map(|e| e.id),
        d.entity_by_name("IfcPort").map(|e| e.id),
    ) else {
        return;
    };
    let is = |m: &mut Migrator<'_>, v: &Value, e: u32| {
        reff(v).is_some_and(|o| {
            m.targets_of(o)
                .is_ok_and(|t| t.iter().any(|&x| x == e || d.is_subtype_of(x, e)))
        })
    };
    let relating = params[rk].clone();
    if !is(m, &relating, element) {
        return;
    }
    let Value::List(items) = params[ok].clone() else {
        return;
    };
    let (ports, others): (Vec<Value>, Vec<Value>) =
        items.into_iter().partition(|v| is(&mut *m, v, port));
    if ports.is_empty() {
        return;
    }
    for p in &ports {
        let Some(pid) = reff(p) else { continue };
        m.new_instance(
            "IfcRelConnectsPortToElement",
            id,
            salt_of(&format!("port #{pid}")),
            &[
                ("RelatingPort", p.clone()),
                ("RelatedElement", relating.clone()),
            ],
        );
    }
    m.note(
        ChangeKind::Transformed,
        entity,
        Some("RelatedObjects"),
        Some(&format!("{} nested port(s)", ports.len())),
        Some("IfcRelConnectsPortToElement"),
    );
    params[ok] = Value::List(others);
}

/// The placements several products use (IFC4 allows it), each with the
/// first of them (which keeps it), worked out once.
pub(crate) fn shared_placements(m: &Migrator<'_>) -> std::collections::HashMap<u64, u64> {
    let mut first: std::collections::HashMap<u64, (u64, bool)> = std::collections::HashMap::new();
    for prod in m.src.instances_of("IfcProduct", true).unwrap_or_default() {
        let Some(p) = m
            .src
            .get(prod, "ObjectPlacement")
            .ok()
            .as_ref()
            .and_then(reff)
        else {
            continue;
        };
        first
            .entry(p)
            .and_modify(|(f, shared)| {
                *shared = true;
                *f = (*f).min(prod);
            })
            .or_insert((prod, false));
    }
    first
        .into_iter()
        .filter(|(_, (_, shared))| *shared)
        .map(|(p, (f, _))| (p, f))
        .collect()
}

/// `own-placement`: a product placed by a placement other products use too
/// (IFC4 allows it) gets a copy of its own, converted as the placement is
/// (IFC2x3: a placement places one product), all but the first of them.
fn own_placement(
    m: &mut Migrator<'_>,
    id: u64,
    entity: &str,
    layout: &[ifcforge_schema::ir::Slot],
    params: &mut [Value],
) {
    let Some(k) = layout
        .iter()
        .position(|s| s.name.eq_ignore_ascii_case("ObjectPlacement"))
    else {
        return;
    };
    let Some(p) = reff(&params[k]) else {
        return;
    };
    let first = m.shared_placements().get(&p).copied();
    if first.is_none_or(|f| f == id) {
        return;
    }
    // Converted as the placement is (a local or a grid placement, or any
    // other), so the copy is what the original becomes.
    if let Some(copy) = m.copy_converted(p) {
        params[k] = Value::Ref(copy);
        m.note(
            ChangeKind::Transformed,
            entity,
            Some("ObjectPlacement"),
            Some("a placement of several products"),
            Some("a copy of its own"),
        );
    }
}

/// The text of a string value.
fn text(v: &Value) -> Option<&str> {
    match v {
        Value::String(s) => Some(s),
        _ => None,
    }
}

/// The CSG primitives and Boolean results that are items of a `CSG`
/// representation holding anything but Boolean results: IFC2x3 takes only
/// Boolean results there, so they become IfcCsgSolid items of a
/// `SolidModel` representation (`csg-solids`).
pub(crate) fn csg_items(m: &Migrator<'_>) -> std::collections::HashSet<u64> {
    let src = m.src;
    let mut out = std::collections::HashSet::new();
    for rep in src
        .instances_of("IfcShapeRepresentation", true)
        .unwrap_or_default()
    {
        let csg = src
            .get(rep, "RepresentationType")
            .ok()
            .as_ref()
            .and_then(|v| text(v).map(|t| t == "CSG"))
            .unwrap_or(false);
        if !csg {
            continue;
        }
        let items: Vec<u64> = list(src.get(rep, "Items").unwrap_or(Value::Null))
            .iter()
            .filter_map(reff)
            .collect();
        let boolean = |i: u64| src.is_kind_of(i, "IfcBooleanResult").unwrap_or(false);
        if items.iter().all(|&i| boolean(i)) {
            continue;
        }
        for i in items {
            if boolean(i) || src.is_kind_of(i, "IfcCsgPrimitive3D").unwrap_or(false) {
                out.insert(i);
            }
        }
    }
    out
}

/// `csg-solids`: see [`csg_items`]. On a representation, its items are
/// wrapped and its type becomes `SolidModel`; on any other instance (a
/// styled item), a reference to a wrapped item goes to its wrapper.
fn csg_solids(
    m: &mut Migrator<'_>,
    entity: &str,
    layout: &[ifcforge_schema::ir::Slot],
    params: &mut [Value],
) {
    let wrap = m.csg_items();
    let mut changed = false;
    let mut swap = |m: &mut Migrator<'_>, v: &mut Value| {
        if let Some(i) = reff(v)
            && wrap.contains(&i)
            && let Some(w) = m.csg_wrapper(i)
        {
            *v = Value::Ref(w);
            changed = true;
        }
    };
    for (k, slot) in layout.iter().enumerate() {
        if slot.derived {
            continue;
        }
        match &mut params[k] {
            Value::List(items) => {
                for v in items.iter_mut() {
                    swap(m, v);
                }
            }
            v => swap(m, v),
        }
    }
    if !changed {
        return;
    }
    if let Some(t) = layout
        .iter()
        .position(|s| s.name.eq_ignore_ascii_case("RepresentationType"))
        && text(&params[t]) == Some("CSG")
    {
        params[t] = Value::String("SolidModel".into());
        m.note(
            ChangeKind::Transformed,
            entity,
            Some("Items"),
            Some("CSG primitives"),
            Some("IfcCsgSolid items of a SolidModel representation"),
        );
    }
}

/// The range of file parameters of the whole of curve `#c`, when it is
/// bounded and known: a polyline (0 to its segments), a curve trimmed by
/// parameters, and a composite curve of those (the sum of its segments).
fn file_range(m: &Migrator<'_>, c: u64, depth: u32) -> Option<(f64, f64)> {
    let src = m.src;
    if depth > 16 {
        return None;
    }
    if src.is_kind_of(c, "IfcPolyline").ok()? {
        let n = list(src.get(c, "Points").ok()?).len();
        return (n >= 2).then(|| (0.0, (n - 1) as f64));
    }
    if src.is_kind_of(c, "IfcTrimmedCurve").ok()? {
        let trim = |a: &str| -> Option<f64> {
            list(src.get(c, a).ok()?).iter().find_map(|v| match v {
                Value::Typed(_, inner) => num(inner),
                _ => None,
            })
        };
        let (a, b) = (trim("Trim1")?, trim("Trim2")?);
        return Some((0.0, (b - a).abs()));
    }
    if src.is_kind_of(c, "IfcCompositeCurve").ok()? {
        let mut total = 0.0;
        for s in list(src.get(c, "Segments").ok()?) {
            let parent = reff(&src.get(reff(&s)?, "ParentCurve").ok()?)?;
            let (a, b) = file_range(m, parent, depth + 1)?;
            total += (b - a).abs();
        }
        return (total > 0.0).then_some((0.0, total));
    }
    None
}

/// `directrix-range`: a swept disk solid with no StartParam or EndParam
/// (optional since IFC4, the whole directrix) gets the range of its
/// directrix where the target requires them.
fn directrix_range(
    m: &mut Migrator<'_>,
    id: u64,
    entity: &str,
    layout: &[ifcforge_schema::ir::Slot],
    params: &mut [Value],
) {
    let at = |n: &str| layout.iter().position(|s| s.name.eq_ignore_ascii_case(n));
    let (Some(sk), Some(ek)) = (at("StartParam"), at("EndParam")) else {
        return;
    };
    let need = |k: usize, params: &[Value]| !layout[k].optional && matches!(params[k], Value::Null);
    let (ns, ne) = (need(sk, params), need(ek, params));
    if !ns && !ne {
        return;
    }
    let Some(range) = m
        .src
        .get(id, "Directrix")
        .ok()
        .as_ref()
        .and_then(reff)
        .and_then(|c| file_range(m, c, 0))
    else {
        return;
    };
    for (k, v, name, n) in [
        (sk, range.0, "StartParam", ns),
        (ek, range.1, "EndParam", ne),
    ] {
        if n {
            params[k] = Value::Real(v);
            m.note(
                ChangeKind::DefaultApplied,
                entity,
                Some(name),
                None,
                Some("the whole directrix"),
            );
        }
    }
}

/// `shading-transparency`: IfcSurfaceStyleShading has a Transparency since
/// IFC4; where the target has none, a transparent shading becomes an
/// IfcSurfaceStyleRendering, which has one (the other shadings stay).
fn shading_transparency(m: &mut Migrator<'_>, id: u64, name: &str) -> Option<Record> {
    let colour = m.src.get(id, "SurfaceColour").ok()?;
    let t = m
        .src
        .get(id, "Transparency")
        .ok()
        .as_ref()
        .and_then(|v| match v {
            Value::Typed(_, inner) => num(inner),
            v => num(v),
        })
        .filter(|t| *t > 0.0);
    let Some(t) = t else {
        return build(m, name, &[("SurfaceColour", colour)]);
    };
    m.note(
        ChangeKind::Transformed,
        name,
        Some("Transparency"),
        Some("a transparent shading"),
        Some("IfcSurfaceStyleRendering"),
    );
    build(
        m,
        "IfcSurfaceStyleRendering",
        &[
            ("SurfaceColour", colour),
            ("Transparency", Value::Real(t)),
            ("ReflectanceMethod", Value::Enumeration("NOTDEFINED".into())),
        ],
    )
}
