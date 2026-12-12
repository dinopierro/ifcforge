// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Built-in conversions between IFC generations that the schemas alone
//! cannot express: tessellated geometry and indexed curves of IFC4 for
//! IFC2x3, constituent sets as material lists, and dates (entities in
//! IFC2x3, ISO 8601 strings from IFC4).

use ifcforge_schema::TypeRef;
use ifcforge_step::{Record, Value};

use super::{ChangeKind, Migrator, fits, label, ultimate, up};

/// The entity a transform produces (for checking references to it).
pub(super) fn output(what: &str) -> Option<&'static str> {
    match what {
        "faceted-brep" => Some("IfcFacetedBrep"),
        "polyline" => Some("IfcPolyline"),
        "material-list" => Some("IfcMaterialList"),
        "material-properties" => Some("IfcMaterialProperties"),
        "profile-properties" => Some("IfcProfileProperties"),
        "classification-reference" => Some("IfcClassificationReference"),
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
        _ => {}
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
