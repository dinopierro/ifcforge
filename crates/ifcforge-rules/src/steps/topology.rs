// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Topology and points (`thens/reference.py`, `thens/geometry.py` and
//! `utils/geometry.py` of the rules): edge usage, connected faces, planar
//! faces, duplicate and colinear points. Points are compared by their
//! coordinates as the file writes them, in the units of the file, with the
//! precision of the representation contexts the instance is used in.

use std::collections::{HashMap, HashSet};

use super::{Defs, StepResult, fail, need, none, one, pass};
use crate::pattern::Args;
use crate::runner::Ctx;
use crate::val::Val;

pub(super) fn thens(d: &mut Defs) {
    d.full_stack(
        &[
            "There must be no self-intersections",
            "There must be no self-intersections for attribute {attr}",
        ],
        crate::geometry::self_intersections,
    );
    d.each(
        &["Every {something} must be referenced exactly {num:d} time(s) by the loops of the face"],
        edge_usage,
    );
    d.each(
        &["Its first and last point must be identical by reference"],
        |ctx, inst, _| {
            let inst = super::unpack(need(inst)?);
            let points = point_instances(ctx, &inst)?;
            let (Some(first), Some(last)) = (points.first(), points.last()) else {
                return Err("list index out of range".into());
            };
            if first.py_eq(last) {
                none()
            } else {
                one(fail(
                    inst.clone(),
                    None,
                    Some(
                        ctx.ifc
                            .display(&Val::list(vec![first.clone(), last.clone()])),
                    ),
                ))
            }
        },
    );
    d.each(
        &["It must have no duplicate points {clause} first and last point"],
        duplicate_points,
    );
    d.each(
        &["It must have no consecutive points that are coincident after taking the Precision factor into account"],
        |ctx, inst, _| {
            let inst = need(inst)?;
            let precision = precision(ctx, inst, false);
            let points = points(ctx, inst)?;
            let mut out = Vec::new();
            for w in points.windows(2) {
                if dist(&w[1], &w[0])? < precision {
                    out.push(fail(inst.clone(), None, Some(format!("({:?}, {:?})", w[1], w[0]))));
                }
            }
            Ok(out)
        },
    );
    d.each(
        &["It must have no arc segments that use colinear points after taking the Precision factor into account"],
        colinear_arcs,
    );
    d.each(
        &["all edges must form a single connected component"],
        |ctx, inst, _| {
            let inst = need(inst)?;
            let mut graph = Graph::default();
            for (a, b) in edges(ctx, inst, false)? {
                graph.join(&a, &b);
            }
            for (a, b) in loop_connectivity(ctx, inst)? {
                graph.join(&a, &b);
            }
            let n = graph.components();
            if n == 1 {
                none()
            } else {
                one(fail(inst.clone(), None, Some(n.to_string())))
            }
        },
    );
    d.each(
        &["the boundaries of the face must conform to the implicit plane fitted through the boundary points"],
        planar_face,
    );
}

/// The coordinates of a value (a list of numbers).
fn coords(ctx: &Ctx<'_, '_>, v: &Val) -> Result<Vec<f64>, String> {
    let c = match v {
        Val::Inst(_) => ctx.ifc.attr(v, "Coordinates"),
        other => other.clone(),
    };
    c.as_list()
        .ok_or("the point has no coordinates")?
        .iter()
        .map(|x| {
            x.as_f64()
                .ok_or_else(|| "a coordinate is not a number".to_string())
        })
        .collect()
}

/// `math.dist`.
fn dist(a: &[f64], b: &[f64]) -> Result<f64, String> {
    if a.len() != b.len() {
        return Err("both points must have the same number of dimensions".into());
    }
    Ok(a.iter()
        .zip(b)
        .map(|(x, y)| (x - y) * (x - y))
        .sum::<f64>()
        .sqrt())
}

/// A coordinate list as a key: the edges and vertices of the rules are
/// tuples of coordinates, equal when every number is.
fn key(c: &[f64]) -> Vec<u64> {
    c.iter()
        .map(|x| if *x == 0.0 { 0 } else { x.to_bits() })
        .collect()
}

/// `list[i - 1]` with the indices of the file (from 1); Python reads 0 as
/// the last element.
fn at<T: Clone>(items: &[T], i: i64) -> Result<T, String> {
    let n = items.len() as i64;
    let j = if i - 1 < 0 { n + i - 1 } else { i - 1 };
    if j < 0 || j >= n {
        return Err("list index out of range".into());
    }
    Ok(items[j as usize].clone())
}

/// `ifc.recurrently_get_entity_attr(inst, 'IfcRepresentation',
/// 'ContextOfItems')` and `get_precision_from_contexts`: the largest
/// precision of the contexts of the representations the instance is
/// (directly or indirectly) used in, 1e-5 if none gives one; in metres
/// when asked.
pub(crate) fn precision(ctx: &Ctx<'_, '_>, inst: &Val, in_metres: bool) -> f64 {
    let contexts: Vec<Val> = if ctx.ifc.is_a(inst, "IfcRepresentation") {
        vec![ctx.ifc.attr(inst, "ContextOfItems")]
    } else if let Some(id) = inst.as_inst() {
        ctx.ifc
            .contexts_of(id)
            .iter()
            .map(|c| Val::Inst(*c))
            .collect()
    } else {
        Vec::new()
    };
    let scale = if in_metres {
        ctx.ifc.length_unit()
    } else {
        1.0
    };
    contexts
        .iter()
        .filter_map(|c| ctx.ifc.get(c, "Precision").and_then(|p| p.as_f64()))
        .map(|p| p * scale)
        .reduce(f64::max)
        .unwrap_or(1e-5)
}

/// `geometry.get_points(inst, return_type='points')`.
fn point_instances(ctx: &Ctx<'_, '_>, inst: &Val) -> Result<Vec<Val>, String> {
    let attr = if ctx.ifc.is_a(inst, "IfcPolyline") {
        "Points"
    } else if ctx.ifc.is_a(inst, "IfcPolyLoop") {
        "Polygon"
    } else {
        return Err(format!(
            "get_points() not implemented on {}",
            ctx.ifc.type_of(inst).unwrap_or_default()
        ));
    };
    Ok(ctx.ifc.attr(inst, attr).as_list().unwrap_or(&[]).to_vec())
}

/// `geometry.get_points(inst)`: the coordinates of the points of a curve.
fn points(ctx: &Ctx<'_, '_>, inst: &Val) -> Result<Vec<Vec<f64>>, String> {
    let ty = ctx.ifc.type_of(inst).unwrap_or_default();
    if ty.starts_with("IfcCartesianPointList") {
        return list_of(ctx, &ctx.ifc.attr(inst, "CoordList"));
    }
    if ctx.ifc.is_a(inst, "IfcPolyline") || ctx.ifc.is_a(inst, "IfcPolyLoop") {
        return point_instances(ctx, inst)?
            .iter()
            .map(|p| coords(ctx, p))
            .collect();
    }
    if ctx.ifc.is_a(inst, "IfcIndexedPolyCurve") {
        let segments = ctx.ifc.attr(inst, "Segments");
        let list = ctx.ifc.attr(inst, "Points");
        if !segments.truthy() {
            return points(ctx, &list);
        }
        let ps = list_of(ctx, &ctx.ifc.attr(&list, "CoordList"))?;
        let segs: Vec<Vec<i64>> = segments
            .as_list()
            .unwrap_or(&[])
            .iter()
            .map(|s| {
                let inner = match s {
                    Val::Typed(_, v) => (**v).clone(),
                    other => other.clone(),
                };
                inner
                    .as_list()
                    .unwrap_or(&[])
                    .iter()
                    .filter_map(|i| i.as_f64().map(|x| x as i64))
                    .collect()
            })
            .collect();
        let mut joined = Vec::new();
        for w in segs.windows(2) {
            if w[0].last() == w[1].first() {
                joined.extend_from_slice(&w[0][..w[0].len().saturating_sub(1)]);
            }
        }
        if let Some(last) = segs.last() {
            joined.extend_from_slice(last);
        }
        return Ok(joined
            .into_iter()
            .filter(|&i| i >= 1 && ((i - 1) as usize) < ps.len())
            .map(|i| ps[(i - 1) as usize].clone())
            .collect());
    }
    Err(format!("get_points() not implemented on {ty}"))
}

fn list_of(ctx: &Ctx<'_, '_>, v: &Val) -> Result<Vec<Vec<f64>>, String> {
    v.as_list()
        .unwrap_or(&[])
        .iter()
        .map(|p| coords(ctx, p))
        .collect()
}

pub(super) fn forms_curve(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let closed = match a.text("closed_or_open") {
        "a closed" => true,
        "an open" => false,
        other => return Err(format!("unknown curve '{other}'")),
    };
    let curve = if a.text("attr") == "It" {
        inst.clone()
    } else {
        ctx.ifc.attr(inst, a.text("attr"))
    };
    let precision = precision(ctx, &curve, false);
    let ps = points(ctx, &curve)?;
    let (Some(first), Some(last)) = (ps.first(), ps.last()) else {
        return Err("list index out of range".into());
    };
    if (dist(first, last)? < precision) == closed {
        one(pass(curve))
    } else {
        none()
    }
}

fn duplicate_points(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let including = match a.text("clause") {
        "including" => true,
        "excluding" => false,
        other => return Err(format!("unknown clause '{other}'")),
    };
    let precision = precision(ctx, inst, false);
    let ps = points(ctx, inst)?;
    let mut out = Vec::new();
    for i in 0..ps.len() {
        for j in i + 1..ps.len() {
            if (including || (i, j) != (0, ps.len() - 1)) && dist(&ps[i], &ps[j])? < precision {
                out.push(fail(
                    inst.clone(),
                    None,
                    Some(format!("({:?}, {:?})", ps[i], ps[j])),
                ));
            }
        }
    }
    Ok(out)
}

fn colinear_arcs(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, _: &Args) -> StepResult {
    let inst = need(inst)?;
    let precision = precision(ctx, inst, false);
    let list = ctx.ifc.attr(inst, "Points");
    let ps = list_of(ctx, &ctx.ifc.attr(&list, "CoordList"))?;
    let mut out = Vec::new();
    for seg in ctx.ifc.attr(inst, "Segments").as_list().unwrap_or(&[]) {
        let Val::Typed(name, idx) = seg else {
            continue;
        };
        if !name.eq_ignore_ascii_case("IfcArcIndex") {
            continue;
        }
        let idx: Vec<i64> = idx
            .as_list()
            .unwrap_or(&[])
            .iter()
            .filter_map(|i| i.as_f64().map(|x| x as i64))
            .collect();
        if idx.len() != 3 || !idx.iter().all(|&i| i >= 1 && ((i - 1) as usize) < ps.len()) {
            continue;
        }
        let (a, b, c) = (
            &ps[(idx[0] - 1) as usize],
            &ps[(idx[1] - 1) as usize],
            &ps[(idx[2] - 1) as usize],
        );
        // `Line.from_points(a, c)` of the rules: through `a`, along the
        // direction of the position vector of `c`.
        let len = c.iter().map(|x| x * x).sum::<f64>().sqrt();
        if len == 0.0 {
            return Err("float division by zero".into());
        }
        let dir: Vec<f64> = c.iter().map(|x| x / len).collect();
        let v: Vec<f64> = b.iter().zip(a).map(|(p, q)| p - q).collect();
        let dot: f64 = v.iter().zip(&dir).map(|(x, y)| x * y).sum();
        let d = v
            .iter()
            .zip(&dir)
            .map(|(x, y)| (x - dot * y).powi(2))
            .sum::<f64>()
            .sqrt();
        if d < precision {
            out.push(fail(inst.clone(), None, Some(ctx.ifc.display(seg))));
        }
    }
    Ok(out)
}

/// An edge: its two ends, in order when oriented, else sorted.
type Edge = (Vec<u64>, Vec<u64>);

fn edge(a: &[f64], b: &[f64], oriented: bool) -> Edge {
    let (a, b) = (key(a), key(b));
    if oriented || a <= b { (a, b) } else { (b, a) }
}

/// `file.traverse(inst)`: the instance and every instance it refers to.
fn traverse(ctx: &Ctx<'_, '_>, inst: &Val) -> Vec<Val> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut stack = vec![inst.clone()];
    while let Some(v) = stack.pop() {
        let Some(id) = v.as_inst() else {
            continue;
        };
        if !seen.insert(id) {
            continue;
        }
        let entity = ctx.ifc.entity_name(id);
        if let Some(e) = ctx.ifc.model.schema().entity_by_name(&entity) {
            for s in e.layout.iter().filter(|s| !s.derived) {
                for x in ctx.ifc.attr(&v, &s.name).flatten() {
                    if x.as_inst().is_some() {
                        stack.push(x.clone());
                    }
                }
            }
        }
        out.push(v);
    }
    out
}

/// `geometry.get_edges`: the edges of the loops of a face set, once per
/// use.
fn edges(ctx: &Ctx<'_, '_>, inst: &Val, oriented: bool) -> Result<Vec<Edge>, String> {
    let mut out = Vec::new();
    if ctx.ifc.is_a(inst, "IfcConnectedFaceSet") {
        let bounds: Vec<Val> = traverse(ctx, inst)
            .into_iter()
            .filter(|v| ctx.ifc.is_a(v, "IfcFaceBound"))
            .collect();
        for b in &bounds {
            let ori = ctx.ifc.attr(b, "Orientation").truthy();
            let lp = ctx.ifc.attr(b, "Bound");
            if ctx.ifc.is_a(&lp, "IfcPolyLoop") {
                let mut cs = ctx
                    .ifc
                    .attr(&lp, "Polygon")
                    .as_list()
                    .unwrap_or(&[])
                    .iter()
                    .map(|p| coords(ctx, p))
                    .collect::<Result<Vec<_>, _>>()?;
                if !ori {
                    cs.reverse();
                }
                for i in 0..cs.len() {
                    out.push(edge(&cs[i], &cs[(i + 1) % cs.len()], oriented));
                }
            }
        }
        for b in &bounds {
            let lp = ctx.ifc.attr(b, "Bound");
            if !ctx.ifc.is_a(&lp, "IfcEdgeLoop") {
                continue;
            }
            let bori = ctx.ifc.attr(b, "Orientation").truthy();
            for ed in ctx.ifc.attr(&lp, "EdgeList").as_list().unwrap_or(&[]) {
                let el = ctx.ifc.attr(ed, "EdgeElement");
                let vertex = |name: &str| {
                    coords(
                        ctx,
                        &ctx.ifc.attr(&ctx.ifc.attr(&el, name), "VertexGeometry"),
                    )
                };
                let (mut s, mut e) = (vertex("EdgeStart")?, vertex("EdgeEnd")?);
                if !ctx.ifc.attr(ed, "Orientation").truthy() {
                    std::mem::swap(&mut s, &mut e);
                }
                if !bori {
                    std::mem::swap(&mut s, &mut e);
                }
                out.push(edge(&s, &e, oriented));
            }
        }
    } else if ctx.ifc.is_a(inst, "IfcTriangulatedFaceSet") {
        let cs = list_of(
            ctx,
            &ctx.ifc
                .attr(&ctx.ifc.attr(inst, "Coordinates"), "CoordList"),
        )?;
        for tri in ctx.ifc.attr(inst, "CoordIndex").as_list().unwrap_or(&[]) {
            let idx: Vec<i64> = tri
                .as_list()
                .unwrap_or(&[])
                .iter()
                .filter_map(|i| i.as_f64().map(|x| x as i64))
                .collect();
            for x in 0..3 {
                let (i, j) = (
                    *idx.get(x).ok_or("tuple index out of range")?,
                    *idx.get((x + 1) % 3).ok_or("tuple index out of range")?,
                );
                out.push(edge(&at(&cs, i)?, &at(&cs, j)?, oriented));
            }
        }
    } else if ctx.ifc.is_a(inst, "IfcPolygonalFaceSet") {
        let cs = list_of(
            ctx,
            &ctx.ifc
                .attr(&ctx.ifc.attr(inst, "Coordinates"), "CoordList"),
        )?;
        for f in ctx.ifc.attr(inst, "Faces").as_list().unwrap_or(&[]) {
            let mut loops = vec![ctx.ifc.attr(f, "CoordIndex")];
            if ctx.ifc.is_a(f, "IfcIndexedPolygonalFaceWithVoids") {
                loops.extend(
                    ctx.ifc
                        .attr(f, "InnerCoordIndices")
                        .as_list()
                        .unwrap_or(&[])
                        .iter()
                        .cloned(),
                );
            }
            for lp in loops {
                let fc = lp
                    .as_list()
                    .unwrap_or(&[])
                    .iter()
                    .map(|i| at(&cs, i.as_f64().unwrap_or(0.0) as i64))
                    .collect::<Result<Vec<_>, _>>()?;
                for i in 0..fc.len() {
                    out.push(edge(&fc[i], &fc[(i + 1) % fc.len()], oriented));
                }
            }
        }
    } else {
        return Err(format!(
            "get_edges({})",
            ctx.ifc.type_of(inst).unwrap_or_default()
        ));
    }
    Ok(out)
}

/// `geometry.get_loop_connectivity`: the loops of a face are joined
/// through the face.
fn loop_connectivity(ctx: &Ctx<'_, '_>, inst: &Val) -> Result<Vec<Edge>, String> {
    let mut faces: Vec<Vec<Vec<u64>>> = Vec::new();
    if ctx.ifc.is_a(inst, "IfcConnectedFaceSet") {
        for face in ctx.ifc.attr(inst, "CfsFaces").as_list().unwrap_or(&[]) {
            let mut verts = Vec::new();
            let bounds = ctx.ifc.attr(face, "Bounds");
            for b in bounds.as_list().unwrap_or(&[]) {
                let lp = ctx.ifc.attr(b, "Bound");
                if ctx.ifc.is_a(&lp, "IfcPolyLoop") {
                    let first = ctx
                        .ifc
                        .attr(&lp, "Polygon")
                        .as_list()
                        .and_then(|l| l.first().cloned())
                        .ok_or("list index out of range")?;
                    verts.push(key(&coords(ctx, &first)?));
                }
            }
            for b in bounds.as_list().unwrap_or(&[]) {
                let lp = ctx.ifc.attr(b, "Bound");
                if ctx.ifc.is_a(&lp, "IfcEdgeLoop") {
                    for ed in ctx.ifc.attr(&lp, "EdgeList").as_list().unwrap_or(&[]) {
                        let el = ctx.ifc.attr(ed, "EdgeElement");
                        let v = ctx
                            .ifc
                            .attr(&ctx.ifc.attr(&el, "EdgeStart"), "VertexGeometry");
                        verts.push(key(&coords(ctx, &v)?));
                    }
                }
            }
            faces.push(verts);
        }
    } else if ctx.ifc.is_a(inst, "IfcPolygonalFaceSet") {
        // The rules add the first point of the outer loop and the whole
        // inner loops (a list of points, not a point): such vertices join
        // nothing else.
        let cs = list_of(
            ctx,
            &ctx.ifc
                .attr(&ctx.ifc.attr(inst, "Coordinates"), "CoordList"),
        )?;
        for f in ctx.ifc.attr(inst, "Faces").as_list().unwrap_or(&[]) {
            let mut verts = Vec::new();
            let first = ctx
                .ifc
                .attr(f, "CoordIndex")
                .as_list()
                .and_then(|l| l.first().cloned())
                .ok_or("list index out of range")?;
            verts.push(key(&at(&cs, first.as_f64().unwrap_or(0.0) as i64)?));
            if ctx.ifc.is_a(f, "IfcIndexedPolygonalFaceWithVoids") {
                for inner in ctx
                    .ifc
                    .attr(f, "InnerCoordIndices")
                    .as_list()
                    .unwrap_or(&[])
                {
                    let mut k = vec![u64::MAX];
                    for i in inner.as_list().unwrap_or(&[]) {
                        k.extend(key(&at(&cs, i.as_f64().unwrap_or(0.0) as i64)?));
                    }
                    verts.push(k);
                }
            }
            faces.push(verts);
        }
    }
    let mut out = Vec::new();
    for v in faces {
        for i in 0..v.len() {
            for j in i + 1..v.len() {
                out.push(edge_keys(v[i].clone(), v[j].clone()));
            }
        }
    }
    Ok(out)
}

fn edge_keys(a: Vec<u64>, b: Vec<u64>) -> Edge {
    if a <= b { (a, b) } else { (b, a) }
}

fn edge_usage(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let oriented = match a.text("something") {
        "edge" => false,
        "oriented edge" => true,
        other => return Err(format!("unknown edge kind '{other}'")),
    };
    let num = a.int("num").unwrap_or(0) as usize;
    let mut count: HashMap<Edge, usize> = HashMap::new();
    let mut order = Vec::new();
    for e in edges(ctx, inst, oriented)? {
        let c = count.entry(e.clone()).or_insert(0);
        if *c == 0 {
            order.push(e);
        }
        *c += 1;
    }
    Ok(order
        .into_iter()
        .filter(|e| count[e] != num)
        .map(|e| fail(inst.clone(), None, Some(count[&e].to_string())))
        .collect())
}

/// Union-find over vertices.
#[derive(Default)]
struct Graph {
    ids: HashMap<Vec<u64>, usize>,
    parent: Vec<usize>,
}

impl Graph {
    fn node(&mut self, k: &[u64]) -> usize {
        if let Some(&i) = self.ids.get(k) {
            return i;
        }
        let i = self.parent.len();
        self.parent.push(i);
        self.ids.insert(k.to_vec(), i);
        i
    }

    fn root(&mut self, mut i: usize) -> usize {
        while self.parent[i] != i {
            self.parent[i] = self.parent[self.parent[i]];
            i = self.parent[i];
        }
        i
    }

    fn join(&mut self, a: &[u64], b: &[u64]) {
        let (x, y) = (self.node(a), self.node(b));
        let (rx, ry) = (self.root(x), self.root(y));
        if rx != ry {
            self.parent[rx] = ry;
        }
    }

    fn components(&mut self) -> usize {
        (0..self.parent.len())
            .filter(|&i| self.root(i) == i)
            .count()
    }
}

fn planar_face(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, _: &Args) -> StepResult {
    let inst = need(inst)?;
    let precision = precision(ctx, inst, false);
    let bounds: Vec<Val> = ctx
        .ifc
        .attr(inst, "Bounds")
        .as_list()
        .unwrap_or(&[])
        .to_vec();
    let (outer, inner): (Vec<Val>, Vec<Val>) = bounds
        .into_iter()
        .partition(|b| ctx.ifc.is_a(b, "IfcFaceOuterBound"));
    if outer.len() != 1 {
        return none();
    }
    let lp = ctx.ifc.attr(&outer[0], "Bound");
    if !ctx.ifc.is_a(&lp, "IfcPolyLoop") {
        return none();
    }
    let polygon = |lp: &Val| -> Result<Vec<[f64; 3]>, String> {
        ctx.ifc
            .attr(lp, "Polygon")
            .as_list()
            .unwrap_or(&[])
            .iter()
            .map(|p| {
                let c = coords(ctx, p)?;
                if c.len() != 3 {
                    return Err("not enough values to unpack".into());
                }
                Ok([c[0], c[1], c[2]])
            })
            .collect()
    };
    let points = polygon(&lp)?;
    if points.len() == 3 && inner.is_empty() {
        return none();
    }
    let Some(plane) = plane_through(&points) else {
        return none();
    };
    let mut out = Vec::new();
    if points
        .iter()
        .map(|p| plane.distance(p))
        .fold(f64::MIN, f64::max)
        > precision
    {
        out.push(fail(inst.clone(), None, None));
    }
    for b in &inner {
        let ps = polygon(&ctx.ifc.attr(b, "Bound"))?;
        if ps.is_empty() {
            return Err("max() arg is an empty sequence".into());
        }
        if ps
            .iter()
            .map(|p| plane.distance(p))
            .fold(f64::MIN, f64::max)
            > precision
        {
            out.push(fail(inst.clone(), None, None));
        }
    }
    Ok(out)
}

struct Plane {
    n: [f64; 3],
    /// The mean of the points.
    c: [f64; 3],
}

impl Plane {
    fn distance(&self, p: &[f64; 3]) -> f64 {
        (0..3)
            .map(|k| self.n[k] * (p[k] - self.c[k]))
            .sum::<f64>()
            .abs()
    }
}

/// Newell's normal through the mean of the points. The rules compute it
/// with 128-bit floats; working relative to the first point keeps doubles
/// close enough for the precision of a model.
fn plane_through(points: &[[f64; 3]]) -> Option<Plane> {
    let n = points.len();
    if n == 0 {
        return None;
    }
    // Relative to the first point, so that large coordinates keep their
    // precision (the plane is the same).
    let o = points[0];
    let rel: Vec<[f64; 3]> = points
        .iter()
        .map(|p| [p[0] - o[0], p[1] - o[1], p[2] - o[2]])
        .collect();
    let mut normal = [0.0f64; 3];
    for i in 0..n {
        let (a, b) = (rel[i], rel[(i + 1) % n]);
        normal[0] += (a[1] - b[1]) * (a[2] + b[2]);
        normal[1] += (a[2] - b[2]) * (a[0] + b[0]);
        normal[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    let mag = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
    if mag == 0.0 {
        return None;
    }
    let nn = [normal[0] / mag, normal[1] / mag, normal[2] / mag];
    let c = [0, 1, 2].map(|k| rel.iter().map(|p| p[k]).sum::<f64>() / n as f64 + o[k]);
    Some(Plane { n: nn, c })
}
