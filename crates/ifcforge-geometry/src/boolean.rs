// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Boolean operations on meshes (difference, union, intersection) with
//! binary space partitioning trees, and their IFC uses: `IfcBooleanResult`,
//! half spaces and openings (`IfcRelVoidsElement`).
//!
//! Trees are stored in arenas and walked without recursion, so deep trees
//! cannot exhaust the stack. Only the triangles near the other operand
//! take part: the rest of a mesh passes through untouched, which keeps
//! large elements with small openings cheap.

use std::collections::HashMap;

use crate::access::{self, Inst, item, reference};
use crate::math::{Aabb, Transform, Vec3, v3};
use crate::mesh::Mesh;
use crate::shape::Shape;
use crate::solid::{Ring3, loft};
use crate::{Engine, GeomError};

/// Distance under which points are on a plane, in metres: faces of two
/// operands within it count as the same face, so that cuts drawn flush
/// with a face (to rounding, or a slight tilt) leave no thin slivers.
pub(crate) const EPS: f64 = 5e-5;

/// Most open edges for which a result is computed again closing each
/// step: gaps between cuts a rounding apart are few edges, while data
/// with real gaps leaves many, where a second pass would only cost time.
const RETRY_OPEN: usize = 256;

#[derive(Debug, Clone, Copy)]
struct Plane {
    n: Vec3,
    w: f64,
}

#[derive(Debug, Clone)]
struct Poly {
    v: Vec<Vec3>,
    plane: Plane,
}

impl Plane {
    fn of(v: &[Vec3]) -> Option<Plane> {
        let n = crate::mesh::newell(v).normalized()?;
        let c = v.iter().fold(Vec3::ZERO, |a, p| a + *p) / v.len() as f64;
        Some(Plane { n, w: n.dot(c) })
    }

    fn flip(&mut self) {
        self.n = -self.n;
        self.w = -self.w;
    }
}

impl Poly {
    fn flip(&mut self) {
        self.v.reverse();
        self.plane.flip();
    }
}

const COPLANAR: u8 = 0;
const FRONT: u8 = 1;
const BACK: u8 = 2;

/// Splits `p` by `plane` into the four lists.
fn split(
    plane: &Plane,
    p: Poly,
    cf: &mut Vec<Poly>,
    cb: &mut Vec<Poly>,
    f: &mut Vec<Poly>,
    b: &mut Vec<Poly>,
) {
    let mut kind = 0u8;
    let types: Vec<u8> =
        p.v.iter()
            .map(|v| {
                let t = plane.n.dot(*v) - plane.w;
                let k = if t < -EPS {
                    BACK
                } else if t > EPS {
                    FRONT
                } else {
                    COPLANAR
                };
                kind |= k;
                k
            })
            .collect();
    // A face nearly parallel to the plane, clear of it at one end and
    // within the tolerance of it, on its other side, at the other (a long
    // face and a cutter tilted by a rounding): it is cut where it crosses
    // the plane, and the part within the tolerance is sorted as coplanar.
    if (kind == FRONT || kind == BACK)
        && types.contains(&COPLANAR)
        && plane.n.dot(p.plane.n).abs() > 1.0 - 1e-6
    {
        // At the plane itself when the face crosses it. A face reaching
        // the plane meets the faces crossing it there: it is left whole.
        // A face that stays within the tolerance without reaching the
        // plane is cut where the tolerance ends, as the faces facing it.
        let side = if kind == FRONT { 1.0 } else { -1.0 };
        let t = t_of(plane, &p);
        let crosses = t.iter().any(|d| d * side < 0.0);
        let reaches = t.iter().any(|d| d.abs() < 1e-9);
        let moved = Plane {
            n: plane.n,
            w: plane.w + side * EPS,
        };
        let at = if crosses {
            plane
        } else if reaches {
            if kind == FRONT {
                f.push(p)
            } else {
                b.push(p)
            }
            return;
        } else {
            &moved
        };
        let (mut bf, mut bb) = (Vec::new(), Vec::new());
        let (mut x, mut y) = (Vec::new(), Vec::new());
        split_exact(at, p, &mut x, &mut y, &mut bf, &mut bb);
        let (clear, near) = if kind == FRONT { (bf, bb) } else { (bb, bf) };
        if !clear.is_empty() && !near.is_empty() {
            if kind == FRONT {
                f.extend(clear);
            } else {
                b.extend(clear);
            }
            for q in near {
                if plane.n.dot(q.plane.n) > 0.0 {
                    cf.push(q)
                } else {
                    cb.push(q)
                }
            }
            return;
        }
        // Not split: as it was.
        let q = clear.into_iter().chain(near).chain(x).chain(y);
        if kind == FRONT {
            f.extend(q)
        } else {
            b.extend(q)
        }
        return;
    }
    match kind {
        COPLANAR => {
            if plane.n.dot(p.plane.n) > 0.0 {
                cf.push(p)
            } else {
                cb.push(p)
            }
        }
        FRONT => f.push(p),
        BACK => b.push(p),
        _ => {
            let n = p.v.len();
            let mut fv = Vec::with_capacity(n + 1);
            let mut bv = Vec::with_capacity(n + 1);
            for i in 0..n {
                let j = (i + 1) % n;
                let (ti, tj) = (types[i], types[j]);
                let (vi, vj) = (p.v[i], p.v[j]);
                if ti != BACK {
                    fv.push(vi);
                }
                if ti != FRONT {
                    bv.push(vi);
                }
                if (ti | tj) == (FRONT | BACK) {
                    let d = plane.n.dot(vj - vi);
                    let t = if d.abs() < 1e-300 {
                        0.0
                    } else {
                        (plane.w - plane.n.dot(vi)) / d
                    };
                    let v = vi.lerp(vj, t.clamp(0.0, 1.0));
                    fv.push(v);
                    bv.push(v);
                }
            }
            if fv.len() >= 3 {
                f.push(Poly {
                    v: fv,
                    plane: p.plane,
                });
            }
            if bv.len() >= 3 {
                b.push(Poly {
                    v: bv,
                    plane: p.plane,
                });
            }
        }
    }
}

/// Splits `p` by `plane` exactly (no tolerance band): parts on either
/// side; a polygon lying in the plane goes to `cf`/`cb`.
fn t_of(plane: &Plane, p: &Poly) -> Vec<f64> {
    p.v.iter().map(|v| plane.n.dot(*v) - plane.w).collect()
}

fn split_exact(
    plane: &Plane,
    p: Poly,
    cf: &mut Vec<Poly>,
    cb: &mut Vec<Poly>,
    f: &mut Vec<Poly>,
    b: &mut Vec<Poly>,
) {
    let t: Vec<f64> = p.v.iter().map(|v| plane.n.dot(*v) - plane.w).collect();
    let (front, back) = (t.iter().any(|&d| d > 0.0), t.iter().any(|&d| d < 0.0));
    if !front && !back {
        if plane.n.dot(p.plane.n) > 0.0 {
            cf.push(p)
        } else {
            cb.push(p)
        }
        return;
    }
    if !back {
        f.push(p);
        return;
    }
    if !front {
        b.push(p);
        return;
    }
    let n = p.v.len();
    let (mut fv, mut bv) = (Vec::with_capacity(n + 1), Vec::with_capacity(n + 1));
    for i in 0..n {
        let j = (i + 1) % n;
        let (vi, vj) = (p.v[i], p.v[j]);
        if t[i] >= 0.0 {
            fv.push(vi);
        }
        if t[i] <= 0.0 {
            bv.push(vi);
        }
        if (t[i] > 0.0 && t[j] < 0.0) || (t[i] < 0.0 && t[j] > 0.0) {
            let v = vi.lerp(vj, (t[i] / (t[i] - t[j])).clamp(0.0, 1.0));
            fv.push(v);
            bv.push(v);
        }
    }
    if fv.len() >= 3 {
        f.push(Poly {
            v: fv,
            plane: p.plane,
        });
    }
    if bv.len() >= 3 {
        b.push(Poly {
            v: bv,
            plane: p.plane,
        });
    }
}

/// Splits a polygon lying in the plane of `faces` (convex polygons) into
/// the parts on one of them and the rest.
fn on_faces(p: Poly, faces: &[&Poly]) -> (Vec<Poly>, Vec<Poly>) {
    let (mut on, mut rest) = (Vec::new(), vec![p]);
    for q in faces {
        let n = q.v.len();
        let mut next = Vec::new();
        for p in rest {
            // Cut by the planes through the edges of `q`, facing inward:
            // what stays in front of all of them is on `q`.
            let mut inside = vec![p];
            for i in 0..n {
                let (a, c) = (q.v[i], q.v[(i + 1) % n]);
                let Some(m) = q.plane.n.cross(c - a).normalized() else {
                    continue;
                };
                let edge = Plane { n: m, w: m.dot(a) };
                let mut keep = Vec::new();
                for p in inside {
                    let (mut cf, mut cb, mut f, mut b) =
                        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                    split(&edge, p, &mut cf, &mut cb, &mut f, &mut b);
                    keep.extend(f);
                    keep.extend(cf);
                    next.extend(b);
                    next.extend(cb);
                }
                inside = keep;
                if inside.is_empty() {
                    break;
                }
            }
            on.extend(inside);
        }
        rest = next;
        if rest.is_empty() {
            break;
        }
    }
    (on, rest)
}

#[derive(Debug, Default)]
struct Node {
    plane: Option<Plane>,
    front: Option<usize>,
    back: Option<usize>,
    polys: Vec<Poly>,
}

/// A BSP tree in an arena.
#[derive(Debug, Default)]
struct Bsp {
    nodes: Vec<Node>,
}

/// Bounds the polygons splits may create in one tree.
const MAX_POLYS: usize = 2_000_000;

/// Bounds the work of building one tree (polygons sorted at its nodes:
/// a convex solid's tree is a chain, sorting each polygon at every node
/// above it).
const MAX_WORK: usize = 400_000_000;

impl Bsp {
    fn new(polys: Vec<Poly>) -> Bsp {
        let mut t = Bsp {
            nodes: vec![Node::default()],
        };
        t.build(polys);
        t
    }

    fn build(&mut self, polys: Vec<Poly>) {
        let mut stack = vec![(0usize, polys)];
        let (mut made, mut work) = (0usize, 0usize);
        while let Some((at, polys)) = stack.pop() {
            if polys.is_empty() {
                continue;
            }
            work += polys.len();
            if made > MAX_POLYS || work > MAX_WORK {
                // Give up splitting further: keep the rest here.
                self.nodes[at].polys.extend(polys);
                continue;
            }
            let plane = match self.nodes[at].plane {
                Some(p) => p,
                None => {
                    let p = polys[0].plane;
                    self.nodes[at].plane = Some(p);
                    p
                }
            };
            let (mut f, mut b) = (Vec::new(), Vec::new());
            let (mut cf, mut cb) = (Vec::new(), Vec::new());
            let n = polys.len();
            for p in polys {
                split(&plane, p, &mut cf, &mut cb, &mut f, &mut b);
            }
            made += (f.len() + b.len() + cf.len() + cb.len()).saturating_sub(n);
            self.nodes[at].polys.extend(cf);
            self.nodes[at].polys.extend(cb);
            if !f.is_empty() {
                let k = self.child(at, true);
                stack.push((k, f));
            }
            if !b.is_empty() {
                let k = self.child(at, false);
                stack.push((k, b));
            }
        }
    }

    fn child(&mut self, at: usize, front: bool) -> usize {
        let existing = if front {
            self.nodes[at].front
        } else {
            self.nodes[at].back
        };
        if let Some(k) = existing {
            return k;
        }
        self.nodes.push(Node::default());
        let k = self.nodes.len() - 1;
        if front {
            self.nodes[at].front = Some(k);
        } else {
            self.nodes[at].back = Some(k);
        }
        k
    }

    /// Sorts `polys` into their parts outside and inside the solid of this
    /// tree (a closed mesh facing outward). A part lying on a face of the
    /// solid counts as outside when `same_out` (for faces facing the same
    /// way) or `opposite_out` (facing the other way) says so.
    fn classify(
        &self,
        polys: Vec<Poly>,
        same_out: bool,
        opposite_out: bool,
    ) -> (Vec<Poly>, Vec<Poly>) {
        if self.nodes.is_empty() || self.nodes[0].plane.is_none() {
            return (polys, Vec::new());
        }
        let (mut outside, mut inside) = (Vec::new(), Vec::new());
        let mut stack = vec![(0usize, polys)];
        while let Some((at, polys)) = stack.pop() {
            let node = &self.nodes[at];
            let Some(plane) = node.plane else {
                outside.extend(polys);
                continue;
            };
            let (mut f, mut b) = (Vec::new(), Vec::new());
            let (mut cf, mut cb) = (Vec::new(), Vec::new());
            for p in polys {
                split(&plane, p, &mut cf, &mut cb, &mut f, &mut b);
            }
            // Where the solid's own face in this plane faces the other way
            // (a plane with faces both ways: a step in a wall and the
            // bottom of a cut beside it), the parts on that face are
            // sorted against it.
            let mut flipped = Vec::new();
            if !cf.is_empty() || !cb.is_empty() {
                let opposite: Vec<&Poly> = node
                    .polys
                    .iter()
                    .filter(|q| q.plane.n.dot(plane.n) < 0.0)
                    .collect();
                if !opposite.is_empty() {
                    for (list, same) in [(&mut cf, true), (&mut cb, false)] {
                        let mut rest = Vec::new();
                        for p in list.drain(..) {
                            let (on, off) = on_faces(p, &opposite);
                            rest.extend(off);
                            flipped.extend(on.into_iter().map(|p| (p, same)));
                        }
                        *list = rest;
                    }
                }
            }
            if same_out {
                f.extend(cf)
            } else {
                b.extend(cf)
            }
            if opposite_out {
                f.extend(cb)
            } else {
                b.extend(cb)
            }
            for (p, same_as_plane) in flipped {
                // The face here faces against the plane: outside is behind.
                let out = if same_as_plane {
                    opposite_out
                } else {
                    same_out
                };
                if out { b.push(p) } else { f.push(p) }
            }
            if !f.is_empty() {
                match node.front {
                    Some(k) => stack.push((k, f)),
                    None => outside.extend(f),
                }
            }
            if !b.is_empty() {
                match node.back {
                    Some(k) => stack.push((k, b)),
                    None => inside.extend(b),
                }
            }
        }
        (outside, inside)
    }
}

/// The boolean operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoolOp {
    Difference,
    Union,
    Intersection,
}

fn polys_of(m: &Mesh, keep: impl Fn(&Aabb) -> bool) -> (Vec<Poly>, Mesh) {
    let mut polys = Vec::new();
    let mut rest = Mesh::default();
    for t in &m.triangles {
        let v = t.map(|i| m.positions[i as usize]);
        let mut b = Aabb::EMPTY;
        v.iter().for_each(|p| b.add(*p));
        if keep(&b) {
            if let Some(plane) = Plane::of(&v) {
                polys.push(Poly {
                    v: v.to_vec(),
                    plane,
                });
            }
        } else {
            let base = rest.positions.len() as u32;
            rest.positions.extend_from_slice(&v);
            rest.triangles.push([base, base + 1, base + 2]);
        }
    }
    (polys, rest)
}

fn mesh_of(polys: Vec<Poly>, into: &mut Mesh) {
    for p in polys {
        let base = into.positions.len() as u32;
        let n = p.v.len() as u32;
        into.positions.extend(p.v);
        for i in 1..n.saturating_sub(1) {
            // Splits near faces within the tolerance leave slivers along
            // edges: drop triangles less high than the tolerance.
            let [a, b, c] = [base, base + i, base + i + 1].map(|k| into.positions[k as usize]);
            let longest = (b - a).length().max((c - b).length()).max((a - c).length());
            if (b - a).cross(c - a).length() > EPS * longest.max(1e-9) {
                into.triangles.push([base, base + i, base + i + 1]);
            }
        }
    }
}

fn boolean_disjoint(a: &Mesh, b: &Mesh, op: BoolOp) -> Mesh {
    match op {
        BoolOp::Difference => a.clone(),
        BoolOp::Intersection => Mesh::default(),
        BoolOp::Union => {
            let mut m = a.clone();
            m.append(b);
            m
        }
    }
}

/// `a op b` for closed meshes facing outward.
pub fn boolean(a: &Mesh, b: &Mesh, op: BoolOp) -> Mesh {
    boolean_with(a, b, op, true, true)
}

/// `a op b` where either operand may be open (a surface): only what can
/// be classified is kept. Parts of `a` are classified against `b`, which
/// must enclose a volume, and the other way round; an open `b` leaves `a`
/// as it is, an open `a` gives no faces of `b` (a cut surface stays open).
pub fn boolean_with(a: &Mesh, b: &Mesh, op: BoolOp, a_closed: bool, b_closed: bool) -> Mesh {
    if a_closed && b_closed {
        return boolean_closed(a, b, op);
    }
    if !b_closed {
        return boolean_disjoint(a, b, op);
    }
    // `a` open, `b` closed: `a` clipped by `b`.
    let (ba, bb) = (a.bounds(), b.bounds());
    if a.is_empty() || b.is_empty() || !ba.overlaps(&bb, EPS * 10.0) {
        return boolean_disjoint(a, b, op);
    }
    let tb = Bsp::new(polys_of(b, |_| true).0);
    let (pa, _) = polys_of(a, |_| true);
    let mut out = Mesh::default();
    match op {
        BoolOp::Difference => mesh_of(tb.classify(pa, false, true).0, &mut out),
        BoolOp::Intersection => mesh_of(tb.classify(pa, false, true).1, &mut out),
        BoolOp::Union => {
            mesh_of(tb.classify(pa, true, false).0, &mut out);
            out.append(b);
        }
    }
    out
}

/// How far a corner of the second operand may lie off a face of the first
/// and still be moved on to it ([`snap_to_planes`]).
const SNAP: f64 = 2.0 * EPS;

/// The corners of `b` lying just off the plane of a face of `a` (written
/// a little out of plane: a cutter meant to be flush with a wall), moved
/// on to it, so that their faces lie in the face's plane as meant.
fn snap_to_planes(b: &Mesh, a: &Mesh, snap: f64) -> Option<Mesh> {
    // The planes of `a`, each with the box of its faces.
    let mut planes: Vec<(Plane, Aabb)> = Vec::new();
    let mut keys: Vec<([i64; 4], usize)> = Vec::new();
    for t in &a.triangles {
        let v = t.map(|i| a.positions[i as usize]);
        let Some(p) = Plane::of(&v) else {
            continue;
        };
        let q = 1.0 / EPS;
        let key = [
            (p.n.x * 1e9).round() as i64,
            (p.n.y * 1e9).round() as i64,
            (p.n.z * 1e9).round() as i64,
            (p.w * q).round() as i64,
        ];
        keys.push((key, planes.len()));
        let mut bx = Aabb::EMPTY;
        v.iter().for_each(|p| bx.add(*p));
        planes.push((p, bx));
    }
    keys.sort_unstable();
    let mut merged: Vec<(Plane, Aabb)> = Vec::new();
    for g in keys.chunk_by(|x, y| x.0 == y.0) {
        let (p, mut bx) = planes[g[0].1];
        for &(_, k) in &g[1..] {
            bx.add(planes[k].1.min);
            bx.add(planes[k].1.max);
        }
        merged.push((p, bx));
    }
    if merged.len().saturating_mul(b.positions.len()) > 4_000_000 {
        return None;
    }
    let mut out = b.clone();
    let mut moved = false;
    for p in out.positions.iter_mut() {
        for (plane, bx) in &merged {
            let d = plane.n.dot(*p) - plane.w;
            if d != 0.0 && d.abs() < snap {
                let mut pb = Aabb::EMPTY;
                pb.add(*p);
                if bx.overlaps(&pb, snap) {
                    *p -= plane.n * d;
                    moved = true;
                }
            }
        }
    }
    moved.then_some(out)
}

fn boolean_closed(a: &Mesh, b: &Mesh, op: BoolOp) -> Mesh {
    let (ba, bb) = (a.bounds(), b.bounds());
    if a.is_empty() || b.is_empty() || !ba.overlaps(&bb, EPS * 10.0) {
        return boolean_disjoint(a, b, op);
    }
    let plain = boolean_closed_as_is(a, b, op);
    // A cutter written a little off the faces it is flush with leaves
    // slivers and gaps: moved on to them, it is kept when that closes
    // more of the result.
    let open = |m: &Mesh| {
        let mut m = m.clone();
        m.split_t_junctions();
        m.close_within(EPS);
        m.open_edge_count()
    };
    let mut best = (open(&plain), plain);
    let mut snapped_used = false;
    // First within twice the tolerance, then, for a face written a little
    // askew, within ten times it.
    for snap in [SNAP, 5.0 * SNAP] {
        if best.0 == 0 {
            break;
        }
        let Some(snapped) = snap_to_planes(b, a, snap) else {
            continue;
        };
        let other = boolean_closed_as_is(a, &snapped, op);
        let n = open(&other);
        if n < best.0 {
            best = (n, other);
            snapped_used = true;
        }
    }
    if snapped_used {
        crate::repair::note(crate::repair::RepairKind::CutterSnapped, 1);
    }
    best.1
}

fn boolean_closed_as_is(a: &Mesh, b: &Mesh, op: BoolOp) -> Mesh {
    let (ba, bb) = (a.bounds(), b.bounds());
    if a.is_empty() || b.is_empty() || !ba.overlaps(&bb, EPS * 10.0) {
        return boolean_disjoint(a, b, op);
    }
    // Only the triangles in the common box can change: the others are
    // outside the other operand. Each operand is still classified against
    // the whole of the other, a closed solid.
    let mut common = ba;
    common.min = common.min.max(bb.min) - v3(EPS, EPS, EPS) * 10.0;
    common.max = common.max.min(bb.max) + v3(EPS, EPS, EPS) * 10.0;
    let near = |x: &Aabb| x.overlaps(&common, 0.0);
    let (pa, rest_a) = polys_of(a, near);
    let (pb, rest_b) = polys_of(b, near);
    if pa.is_empty() && pb.is_empty() {
        return boolean_disjoint(a, b, op);
    }
    let ta = Bsp::new(polys_of(a, |_| true).0);
    let tb = Bsp::new(polys_of(b, |_| true).0);
    let mut out = Mesh::default();
    match op {
        BoolOp::Difference => {
            // A outside B (A's faces on B's faces facing the same way are
            // cut away), and B inside A turned inward.
            out.append(&rest_a);
            mesh_of(tb.classify(pa, false, true).0, &mut out);
            let mut cut = ta.classify(pb, true, true).1;
            cut.iter_mut().for_each(Poly::flip);
            mesh_of(cut, &mut out);
        }
        BoolOp::Union => {
            // Faces shared by both are kept once; faces where the two touch
            // are dropped.
            out.append(&rest_a);
            out.append(&rest_b);
            mesh_of(tb.classify(pa, true, false).0, &mut out);
            mesh_of(ta.classify(pb, false, false).0, &mut out);
        }
        BoolOp::Intersection => {
            mesh_of(tb.classify(pa, false, true).1, &mut out);
            mesh_of(ta.classify(pb, true, true).1, &mut out);
        }
    }
    out
}

/// A box (in the frame `f`) as a closed mesh.
fn box_mesh(f: &Transform, min: Vec3, max: Vec3) -> Mesh {
    let base = vec![
        f.point(v3(min.x, min.y, min.z)),
        f.point(v3(max.x, min.y, min.z)),
        f.point(v3(max.x, max.y, min.z)),
        f.point(v3(min.x, max.y, min.z)),
    ];
    let top: Vec<Vec3> = [
        v3(min.x, min.y, max.z),
        v3(max.x, min.y, max.z),
        v3(max.x, max.y, max.z),
        v3(min.x, max.y, max.z),
    ]
    .iter()
    .map(|p| f.point(*p))
    .collect();
    let mut m = loft(
        &[
            vec![Ring3 {
                outer: base,
                holes: vec![],
            }],
            vec![Ring3 {
                outer: top,
                holes: vec![],
            }],
        ],
        true,
    );
    m.orient_outward();
    m
}

impl Engine<'_> {
    pub(crate) fn boolean_result(&self, inst: &Inst, depth: u32) -> Result<Mesh, GeomError> {
        let m = self.boolean_chain(inst, depth, false)?;
        // Corners a step leaves a rounding apart can be cut again by the
        // next step along long thin triangles, so that their gaps grow
        // beyond the precision: a result left open is computed again
        // closing each step, and the one with fewer open edges is kept.
        let open = m.open_edge_count();
        if (1..=RETRY_OPEN).contains(&open) {
            let each = self.boolean_chain(inst, depth, true)?;
            if each.open_edge_count() < open {
                return Ok(each);
            }
        }
        Ok(m)
    }

    fn boolean_chain(&self, inst: &Inst, depth: u32, each: bool) -> Result<Mesh, GeomError> {
        let r = &self.r;
        // Chains of results on their first operand (a cut after a cut,
        // often hundreds long) are walked without recursion.
        let mut chain: Vec<std::rc::Rc<Inst>> = Vec::new();
        let mut base = r.need_inst(inst, "FirstOperand")?;
        while r.is(&base, "IfcBooleanResult") {
            if chain.len() >= 100_000 {
                return Err(GeomError::at(inst.id, "the boolean chain is too long"));
            }
            let next = r.need_inst(&base, "FirstOperand")?;
            chain.push(base);
            base = next;
        }
        let mut a = self.solid_depth(&base, depth + 1)?;
        // Closed unless the item is a surface: Boolean results and cut
        // solids meet at T-junctions, so their edges cannot tell.
        let mut a_closed = !self.is_surface_item(&base);
        let nodes = chain
            .iter()
            .rev()
            .map(|n| &**n)
            .chain(std::iter::once(inst));
        for node in nodes {
            let op = match item(r.attr(node, "Operator")) {
                Some("DIFFERENCE") => BoolOp::Difference,
                Some("UNION") => BoolOp::Union,
                Some("INTERSECTION") => BoolOp::Intersection,
                _ => return Err(GeomError::at(node.id, "the boolean operator is unknown")),
            };
            let second = r.need_inst(node, "SecondOperand")?;
            // A half space the operand lies wholly outside of (to the
            // tolerance: often a clipping plane flush with an end face)
            // removes nothing.
            if op == BoolOp::Difference
                && let Some((p, n)) = self.half_space_plane(&second)
                && a.positions.iter().all(|q| (*q - p).dot(n) <= EPS)
            {
                continue;
            }
            let (b, b_closed) = if r.is(&second, "IfcHalfSpaceSolid") {
                (self.half_space(&second, &a.bounds())?, true)
            } else {
                let m = self.solid_depth(&second, depth + 1)?;
                (m, !self.is_surface_item(&second))
            };
            // A closed operand with no thickness (its faces folded on to
            // each other) encloses nothing: cutting with it, or adding it,
            // changes nothing.
            if b_closed && op != BoolOp::Intersection && b.volume().abs() <= EPS * b.area() {
                continue;
            }
            a = boolean_with(&a, &b, op, a_closed, b_closed);
            // A union with an open operand, or a cut of an open one, stays
            // open.
            a_closed = a_closed && (b_closed || op != BoolOp::Union);
            if each {
                a.split_t_junctions();
                a.close_within(self.precision.max(EPS));
            }
        }
        // T-junctions closed, and the gaps where triangles under the
        // tolerance were dropped.
        a.split_t_junctions();
        a.close_within(self.precision.max(EPS));
        Ok(a)
    }

    pub(crate) fn piece_is_surface(&self, item: u64) -> bool {
        self.r.inst(item).is_ok_and(|i| self.is_surface_item(&i))
    }

    /// Whether an item describes a surface rather than a volume.
    pub(crate) fn is_surface_item(&self, inst: &Inst) -> bool {
        let r = &self.r;
        // A Boolean result is what its first operand is.
        let mut first = None;
        let mut at = r.is(inst, "IfcBooleanResult").then_some(inst.id);
        for _ in 0..100_000 {
            let Some(id) = at else { break };
            let Ok(Some(f)) = r.inst(id).and_then(|i| r.attr_inst(&i, "FirstOperand")) else {
                break;
            };
            at = r.is(&f, "IfcBooleanResult").then_some(f.id);
            first = Some(f);
        }
        let inst = first.as_deref().unwrap_or(inst);
        if r.is(inst, "IfcTessellatedFaceSet") {
            return crate::access::boolean(r.attr(inst, "Closed")) == Some(false);
        }
        r.is(inst, "IfcShellBasedSurfaceModel")
            || r.is(inst, "IfcFaceBasedSurfaceModel")
            || r.is(inst, "IfcSurface")
            || r.is(inst, "IfcSectionedSurface")
            || r.is(inst, "IfcOpenShell")
            || r.is(inst, "IfcFace")
            || (r.is(inst, "IfcConnectedFaceSet") && !r.is(inst, "IfcClosedShell"))
    }

    /// A point and the unit normal towards the material of a half space
    /// bounded by a plane (also boxed or polygonal bounded ones, which are
    /// within it).
    fn half_space_plane(&self, inst: &Inst) -> Option<(Vec3, Vec3)> {
        let r = &self.r;
        if !r.is(inst, "IfcHalfSpaceSolid") {
            return None;
        }
        let surface = r.need_inst(inst, "BaseSurface").ok()?;
        if !r.is(&surface, "IfcPlane") {
            return None;
        }
        let plane = self
            .axis_placement(&*r.need_inst(&surface, "Position").ok()?)
            .ok()?;
        let agree = access::boolean(r.attr(inst, "AgreementFlag")).unwrap_or(true);
        let n = plane.z.normalized()?;
        Some((plane.t, if agree { -n } else { n }))
    }

    /// A half space bounded to a box enclosing `around`, as a closed mesh.
    fn half_space(&self, inst: &Inst, around: &Aabb) -> Result<Mesh, GeomError> {
        let r = &self.r;
        let surface = r.need_inst(inst, "BaseSurface")?;
        // Material on the side opposite the normal when the flag is true.
        let agree = access::boolean(r.attr(inst, "AgreementFlag")).unwrap_or(true);
        if !r.is(&surface, "IfcPlane") {
            return self.curved_half_space(inst, &surface, agree, around);
        }
        let plane = self.axis_placement(&*r.need_inst(&surface, "Position")?)?;
        let size = if around.is_empty() {
            1.0
        } else {
            around.size().length()
        };
        let c = if around.is_empty() {
            plane.t
        } else {
            around.center()
        };
        let big = size * 2.0 + 1.0;
        // Frame on the plane, centred near the operand.
        let on_plane = c - plane.z * (c - plane.t).dot(plane.z);
        let frame = Transform {
            x: plane.x,
            y: plane.y,
            z: plane.z,
            t: on_plane,
        };
        let (z0, z1) = if agree { (-big, 0.0) } else { (0.0, big) };
        let mut m = box_mesh(&frame, v3(-big, -big, z0), v3(big, big, z1));
        if r.is(inst, "IfcPolygonalBoundedHalfSpace") {
            // The half space within a prism along the z axis of Position.
            let pos = self.axis_placement(&*r.need_inst(inst, "Position")?)?;
            // Spikes are kept: in boundaries whose segments do not meet,
            // the retraced parts are where the cut was meant to be.
            let mut boundary = self.curve_points_2d(&*r.need_inst(inst, "PolygonalBoundary")?)?;
            crate::profile::clean(&mut boundary);
            if crate::profile::signed_area(&boundary) < 0.0 {
                boundary.reverse();
            }
            let region = crate::profile::Region {
                outer: boundary,
                holes: vec![],
            };
            if region.outer.len() < 3 {
                return Err(GeomError::at(
                    inst.id,
                    "the polygonal boundary is degenerate",
                ));
            }
            let local = pos.inverse().map(|i| {
                let mut b = Aabb::EMPTY;
                for k in 0..8 {
                    let p = v3(
                        if k & 1 == 0 {
                            around.min.x
                        } else {
                            around.max.x
                        },
                        if k & 2 == 0 {
                            around.min.y
                        } else {
                            around.max.y
                        },
                        if k & 4 == 0 {
                            around.min.z
                        } else {
                            around.max.z
                        },
                    );
                    b.add(i.point(p));
                }
                b
            });
            let (zmin, zmax) = match local {
                Some(b) if !b.is_empty() => (b.min.z - 1.0, b.max.z + 1.0),
                _ => (-big, big),
            };
            let ring = |z: f64| -> Vec<Vec3> {
                region.outer.iter().map(|p| pos.point(p.to3(z))).collect()
            };
            let mut prism = crate::solid::loft_as_written(
                &[
                    vec![Ring3 {
                        outer: ring(zmin),
                        holes: vec![],
                    }],
                    vec![Ring3 {
                        outer: ring(zmax),
                        holes: vec![],
                    }],
                ],
                true,
            );
            prism.orient_outward();
            m = boolean(&prism, &m, BoolOp::Intersection);
        }
        Ok(m)
    }

    /// A half space bounded by a closed or cylindrical surface: the solid
    /// it encloses (its normals point outwards), or, with the flag false,
    /// a box around `around` less that solid.
    fn curved_half_space(
        &self,
        inst: &Inst,
        surface: &Inst,
        agree: bool,
        around: &Aabb,
    ) -> Result<Mesh, GeomError> {
        use crate::surface::Surface;
        let tol = self.tol();
        let s = self.surface(surface)?;
        let size = if around.is_empty() {
            1.0
        } else {
            around.size().length()
        };
        let mut inside = match &s {
            Surface::Cylinder { place, r } => {
                // Long enough to cross the operand along its axis.
                let (mut lo, mut hi) = (-size, size);
                if let Some(i) = place.inverse()
                    && !around.is_empty()
                {
                    let z: Vec<f64> = (0..8)
                        .map(|k| {
                            let p = v3(
                                if k & 1 == 0 {
                                    around.min.x
                                } else {
                                    around.max.x
                                },
                                if k & 2 == 0 {
                                    around.min.y
                                } else {
                                    around.max.y
                                },
                                if k & 4 == 0 {
                                    around.min.z
                                } else {
                                    around.max.z
                                },
                            );
                            i.point(p).z
                        })
                        .collect();
                    lo = z.iter().copied().fold(f64::INFINITY, f64::min) - 1.0;
                    hi = z.iter().copied().fold(f64::NEG_INFINITY, f64::max) + 1.0;
                }
                let n = tol.arc_segments(*r, std::f64::consts::TAU).max(8);
                let ring = |z: f64| -> Vec<Vec3> {
                    (0..n)
                        .map(|k| {
                            let a = std::f64::consts::TAU * k as f64 / n as f64;
                            place.point(v3(r * a.cos(), r * a.sin(), z))
                        })
                        .collect()
                };
                loft(
                    &[
                        vec![Ring3 {
                            outer: ring(lo),
                            holes: vec![],
                        }],
                        vec![Ring3 {
                            outer: ring(hi),
                            holes: vec![],
                        }],
                    ],
                    true,
                )
            }
            Surface::Sphere { .. } | Surface::Torus { .. } => self.surface_mesh(surface)?,
            _ => {
                return Err(GeomError::at(
                    inst.id,
                    format!(
                        "a half space bounded by {} is not closed",
                        self.r.name_of(surface)
                    ),
                ));
            }
        };
        inside.orient_outward();
        if agree {
            return Ok(inside);
        }
        let b = inside.bounds();
        let mut all = *around;
        if all.is_empty() {
            all = b;
        }
        all.add(b.min);
        all.add(b.max);
        let pad = v3(1.0, 1.0, 1.0);
        let outer = box_mesh(&Transform::IDENTITY, all.min - pad, all.max + pad);
        Ok(boolean(&outer, &inside, BoolOp::Difference))
    }

    /// Openings of every element (one pass over `IfcRelVoidsElement`).
    fn openings_of(&self, element: u64) -> Vec<u64> {
        if self.voids.borrow().is_none() {
            let mut map: HashMap<u64, Vec<u64>> = HashMap::new();
            if let Ok(ids) = self.r.model.instances_of("IfcRelVoidsElement", true) {
                for id in ids {
                    let Ok(rel) = self.r.inst(id) else { continue };
                    let (Some(e), Some(o)) = (
                        reference(self.r.attr(&rel, "RelatingBuildingElement")),
                        reference(self.r.attr(&rel, "RelatedOpeningElement")),
                    ) else {
                        continue;
                    };
                    map.entry(e).or_default().push(o);
                }
            }
            // Parts of an element (layers of a wall, say) are cut by the
            // openings of the element they make up.
            if let Ok(ids) = self.r.model.instances_of("IfcRelAggregates", true) {
                let mut inherited: Vec<(u64, Vec<u64>)> = Vec::new();
                for id in ids {
                    let Ok(rel) = self.r.inst(id) else { continue };
                    let Some(whole) = reference(self.r.attr(&rel, "RelatingObject")) else {
                        continue;
                    };
                    let Some(open) = map.get(&whole) else {
                        continue;
                    };
                    for v in access::list(self.r.attr(&rel, "RelatedObjects")) {
                        let Some(part) = reference(v) else { continue };
                        if self
                            .r
                            .inst(part)
                            .is_ok_and(|p| self.r.is(&p, "IfcBuildingElementPart"))
                        {
                            inherited.push((part, open.clone()));
                        }
                    }
                }
                for (part, open) in inherited {
                    let e = map.entry(part).or_default();
                    for o in open {
                        if !e.contains(&o) {
                            e.push(o);
                        }
                    }
                }
            }
            *self.voids.borrow_mut() = Some(map);
        }
        self.voids
            .borrow()
            .as_ref()
            .and_then(|m| m.get(&element).cloned())
            .unwrap_or_default()
    }

    /// Cuts the openings of an element from its shape.
    pub(crate) fn subtract_openings(&self, element: &Inst, shape: &mut Shape) {
        let openings = self.openings_of(element.id);
        if openings.is_empty() || shape.pieces.is_empty() {
            return;
        }
        let Some(to_local) = shape.placement.inverse() else {
            return;
        };
        let mut cutters = Vec::new();
        for o in openings {
            // Each item cuts on its own: items that touch would leave
            // their shared faces inside a single cutter.
            let s = (|| -> Result<Vec<Mesh>, GeomError> {
                let inst = self.r.inst(o)?;
                let Some(rep) = self.body_representation(&inst)? else {
                    return Ok(Vec::new());
                };
                let placement = self.product_placement(o)?;
                let t = to_local.then_after(&placement);
                let mut out = Vec::new();
                for it in self.r.insts(&rep, "Items")? {
                    for p in self.item(&it)? {
                        let mut m = p.mesh;
                        m.transform(&t);
                        if !m.is_empty() {
                            out.push(m);
                        }
                    }
                }
                Ok(out)
            })();
            match s {
                Ok(m) => cutters.extend(m),
                Err(e) => shape.errors.push(e),
            }
        }
        for piece in &mut shape.pieces {
            let closed = !self.piece_is_surface(piece.item);
            let before = (!piece.mesh.uv.is_empty()).then(|| piece.mesh.clone());
            // As for Boolean results: closed at the end, or, if that
            // leaves it open, after each cut, whichever leaves fewer open
            // edges.
            let tol = self.precision.max(EPS);
            let chord = self.options.chord_tolerance;
            let cut = |each: bool| {
                let mut left_out = 0;
                let mut m = piece.mesh.clone();
                for c in &cutters {
                    if !m.bounds().overlaps(&c.bounds(), EPS * 10.0) {
                        continue;
                    }
                    let next = boolean_with(&m, c, BoolOp::Difference, closed, true);
                    // An opening matching a hole the element already has
                    // (both tessellated, differently) removes only slivers
                    // thinner than the chords stray from the curve: the
                    // element is left as it is.
                    if closed {
                        let (v0, v1) = (m.volume(), next.volume());
                        let removed = (v0 - v1).abs();
                        if removed <= 0.5 * c.area() * chord && removed <= 1e-4 * v0.abs() {
                            left_out += 1;
                            continue;
                        }
                    }
                    m = next;
                    if each {
                        m.split_t_junctions();
                        m.close_within(tol);
                    }
                }
                m.split_t_junctions();
                m.close_within(tol);
                (m, left_out)
            };
            // The repairs of the trial whose result is kept only.
            crate::repair::set_item(piece.item);
            let earlier = crate::repair::take();
            let (mut m, mut left_out) = cut(false);
            let mut noted = crate::repair::take();
            let open = m.open_edge_count();
            if closed && (1..=RETRY_OPEN).contains(&open) {
                let (e, l) = cut(true);
                let other = crate::repair::take();
                if e.open_edge_count() < open {
                    (m, left_out, noted) = (e, l, other);
                }
            }
            crate::repair::restore(earlier);
            crate::repair::restore(noted);
            crate::repair::note(crate::repair::RepairKind::OpeningLeftOut, left_out);
            if m.triangles.is_empty() && !piece.mesh.triangles.is_empty() {
                crate::repair::note(crate::repair::RepairKind::CutAway, 1);
            }
            piece.mesh = m;
            piece.mesh.compact();
            // Texture coordinates from the faces the cut ones come from.
            if let Some(src) = before {
                crate::texture::carry_uv(&src, &mut piece.mesh);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(min: Vec3, max: Vec3) -> Mesh {
        box_mesh(&Transform::IDENTITY, min, max)
    }

    #[test]
    fn wall_minus_opening() {
        let wall = cube(v3(0.0, 0.0, 0.0), v3(5.0, 0.3, 3.0));
        let hole = cube(v3(1.0, -0.1, 1.0), v3(2.0, 0.4, 2.2));
        let m = boolean(&wall, &hole, BoolOp::Difference);
        let expected = 5.0 * 0.3 * 3.0 - 1.0 * 0.3 * 1.2;
        assert!((m.volume() - expected).abs() < 1e-9, "{}", m.volume());
    }

    #[test]
    fn union_and_intersection() {
        let a = cube(v3(0.0, 0.0, 0.0), v3(2.0, 2.0, 2.0));
        let b = cube(v3(1.0, 1.0, 1.0), v3(3.0, 3.0, 3.0));
        let u = boolean(&a, &b, BoolOp::Union);
        assert!((u.volume() - 15.0).abs() < 1e-9, "{}", u.volume());
        let i = boolean(&a, &b, BoolOp::Intersection);
        assert!((i.volume() - 1.0).abs() < 1e-9, "{}", i.volume());
    }

    #[test]
    fn cutter_face_within_the_tolerance_of_a_face() {
        // A cutter whose side runs along the plate's face, 0.2 mm from it
        // at one end and 0.014 mm at the other, without reaching it: the
        // plate's face and the cutter's side are cut alike where the
        // tolerance ends, and the result is closed.
        use crate::math::v2;
        use crate::profile::{Profile, Region};
        let plate = cube(v3(0.0, -0.01, 0.0), v3(3.75, 0.0, 3.25));
        let section = [
            (0.0, -0.01),
            (3.75, -0.01),
            (3.75, 5.6e-8),
            (3.73, 5.6e-8),
            (3.73, -1.38e-5),
            (0.0, -2.0e-4),
        ];
        let mut region = Region {
            outer: section.map(|(x, y)| v2(x, y)).to_vec(),
            holes: vec![],
        };
        region.normalize();
        let p = Profile {
            regions: vec![region],
            open: vec![],
        };
        let s0 = crate::solid::place_profile(&p, &Transform::IDENTITY);
        let s1 = crate::solid::place_profile(&p, &Transform::translation(v3(0.0, 0.0, 0.09)));
        let mut cutter = crate::solid::loft(&[s0, s1], true);
        cutter.orient_outward();
        let mut m = boolean(&plate, &cutter, BoolOp::Difference);
        m.close_within(EPS);
        assert_eq!(m.open_edge_count(), 0);
        let expected = plate.volume() - cutter.volume() + 0.02 * 5.6e-8 * 0.09;
        assert!(
            (m.volume() - expected).abs() < 2e-5,
            "{} {expected}",
            m.volume()
        );
    }

    #[test]
    fn stacked_cutters_leave_no_shared_face() {
        // An opening written as boxes one behind the other through a wall
        // whose own faces lie in the plane between them, cut one at a
        // time: the face between the boxes goes.
        use crate::math::v2;
        use crate::profile::{Profile, Region};
        let mut region = Region {
            outer: [
                (0.0, 0.0),
                (2.923899, 0.0),
                (2.923899, 0.2),
                (2.623934, 0.2),
                (2.623934, 0.4),
                (0.373680, 0.4),
                (0.373680, 0.2),
                (0.198680, 0.2),
                (0.198680, 0.38),
                (0.0, 0.38),
            ]
            .map(|(x, y)| v2(x, y))
            .to_vec(),
            holes: vec![],
        };
        region.normalize();
        let p = Profile {
            regions: vec![region],
            open: vec![],
        };
        let s0 = crate::solid::place_profile(&p, &Transform::IDENTITY);
        let s1 = crate::solid::place_profile(&p, &Transform::translation(v3(0.0, 0.0, 2.58)));
        let mut wall = crate::solid::loft(&[s0, s1], true);
        wall.orient_outward();
        let mut m = wall.clone();
        let (x0, x1) = (0.8239234714659673, 1.9739234714659675);
        for (y0, y1) in [(0.0, 0.2), (0.2, 0.38), (0.38, 0.4)] {
            let c = cube(v3(x0, y0, 0.0), v3(x1, y1, 2.35));
            m = boolean_with(&m, &c, BoolOp::Difference, true, true);
        }
        m.split_t_junctions();
        m.close_within(EPS);
        let expected = wall.volume() - (x1 - x0) * 0.4 * 2.35;
        assert!((m.volume() - expected).abs() < 1e-9, "{}", m.volume());
        assert_eq!(m.open_edge_count(), 0);
    }

    /// A cutter from S_Office, in micrometres: its faces on the wall's
    /// face at y = 0.11 are written up to 54 um off it.
    const CUTTER_UM: [[i32; 3]; 30] = [
        [0, 110000, 0],
        [0, 110000, 65000],
        [0, 110000, 2715000],
        [0, 110000, 2730000],
        [0, 110000, 3900000],
        [0, 125000, 0],
        [0, 125000, 65000],
        [0, 125000, 2715000],
        [0, 125000, 3900000],
        [1825000, 110000, 65000],
        [1825000, 110000, 2730000],
        [1825000, 110026, 2715000],
        [1825000, 110026, 2730000],
        [1825000, 125000, 65000],
        [1825000, 125000, 2715000],
        [1915000, 110000, 65000],
        [1915000, 110000, 2730000],
        [1915000, 110028, 2715000],
        [1915000, 110028, 2730000],
        [1915000, 125000, 65000],
        [1915000, 125000, 2715000],
        [3750000, 110000, 0],
        [3750000, 110000, 65000],
        [3750000, 110054, 2715000],
        [3750000, 110054, 2730000],
        [3750000, 110054, 3900000],
        [3750000, 125000, 0],
        [3750000, 125000, 65000],
        [3750000, 125000, 2715000],
        [3750000, 125000, 3900000],
    ];
    const CUTTER_TRIS: [[u32; 3]; 56] = [
        [25, 24, 28],
        [28, 29, 25],
        [24, 23, 28],
        [17, 23, 24],
        [24, 18, 17],
        [17, 20, 28],
        [28, 23, 17],
        [14, 7, 8],
        [14, 8, 29],
        [29, 28, 20],
        [14, 29, 20],
        [13, 14, 20],
        [13, 20, 19],
        [19, 27, 26],
        [13, 19, 26],
        [13, 26, 5],
        [5, 6, 13],
        [8, 4, 25],
        [25, 29, 8],
        [3, 12, 25],
        [25, 4, 3],
        [12, 18, 25],
        [18, 24, 25],
        [15, 19, 20],
        [15, 20, 17],
        [15, 17, 18],
        [18, 16, 15],
        [2, 7, 14],
        [14, 11, 2],
        [2, 3, 8],
        [8, 7, 2],
        [3, 4, 8],
        [15, 22, 27],
        [27, 19, 15],
        [26, 27, 22],
        [22, 21, 26],
        [26, 21, 0],
        [0, 5, 26],
        [0, 1, 6],
        [6, 5, 0],
        [9, 13, 6],
        [6, 1, 9],
        [11, 14, 13],
        [11, 13, 9],
        [11, 9, 10],
        [10, 12, 11],
        [12, 3, 2],
        [2, 11, 12],
        [12, 10, 16],
        [16, 18, 12],
        [9, 1, 0],
        [9, 0, 21],
        [21, 22, 15],
        [9, 21, 15],
        [10, 9, 15],
        [15, 16, 10],
    ];

    const GROOVED_POS: [[f64; 3]; 35] = [
        [5.344999873280001, 0.01, 0.0],
        [5.344999873280001, 0.01, 0.08000000000000007],
        [-1.26720166804e-7, 0.01, 0.0],
        [5.344999873280001, 0.01, 3.25],
        [5.07999987328, 0.01, 3.25],
        [5.045, 0.01, 3.25],
        [0.10999987328000001, 0.01, 3.25],
        [-1.26720166804e-7, 0.01, 3.25],
        [-1.26720166804e-7, 0.01, 2.73],
        [-1.26720166804e-7, 0.01, 0.08000000000000002],
        [5.344999873280001, 0.02, 0.0],
        [5.344999873280001, 0.02, 0.08],
        [5.344999873280001, 0.010246153846153846, 0.08000000000000007],
        [-1.26720166804e-7, 0.02, 0.0],
        [-1.26720166804e-7, 0.019753846153846157, 0.08000000000000007],
        [-1.26720166804e-7, 0.02, 0.08000000000000007],
        [0.1099998732799996, 0.02, 0.08000000000000002],
        [5.07999987328, 0.02, 0.08000000000000007],
        [5.213430642510766, 0.02, 0.08000000000000007],
        [5.07999987328, 0.010495790458372296, 3.25],
        [5.344999873280001, 0.02, 3.25],
        [5.07999987328, 0.02, 3.25],
        [5.07999987328, 0.02, 0.16113189897099645],
        [5.07999987328, 0.02, 2.73],
        [5.045, 0.010561271979943858, 3.25],
        [5.045, 0.02, 3.25],
        [5.045, 0.02, 2.73],
        [0.10999987328000002, 0.02, 3.1831150608043908],
        [0.8551998732798601, 0.02, 2.73],
        [0.10999987328000005, 0.02, 2.73],
        [0.10999987328000001, 0.02, 3.25],
        [0.1099998732799996, 0.019794200187090435, 3.25],
        [-1.26720166804e-7, 0.011600000000000001, 2.73],
        [-1.26720166804e-7, 0.02, 3.25],
        [-1.26720166804e-7, 0.02, 2.73],
    ];
    const GROOVED_TRIS: [[u32; 3]; 66] = [
        [0, 1, 2],
        [1, 3, 2],
        [3, 4, 2],
        [4, 5, 2],
        [5, 6, 2],
        [7, 8, 6],
        [8, 9, 6],
        [9, 2, 6],
        [0, 10, 11],
        [0, 11, 12],
        [0, 12, 1],
        [2, 13, 10],
        [10, 0, 2],
        [13, 2, 9],
        [13, 9, 14],
        [13, 14, 15],
        [10, 13, 15],
        [15, 16, 10],
        [16, 17, 10],
        [17, 18, 10],
        [10, 18, 11],
        [4, 3, 19],
        [3, 20, 21],
        [3, 21, 19],
        [11, 20, 12],
        [12, 20, 3],
        [12, 3, 1],
        [22, 18, 17],
        [22, 23, 18],
        [23, 21, 18],
        [18, 21, 20],
        [18, 20, 11],
        [5, 4, 19],
        [5, 19, 24],
        [21, 25, 24],
        [21, 24, 19],
        [25, 21, 23],
        [25, 23, 26],
        [27, 28, 29],
        [28, 27, 30],
        [28, 30, 25],
        [28, 25, 26],
        [6, 5, 24],
        [6, 24, 31],
        [25, 30, 31],
        [25, 31, 24],
        [8, 7, 32],
        [32, 7, 33],
        [32, 33, 34],
        [33, 7, 6],
        [33, 6, 31],
        [30, 33, 31],
        [34, 33, 27],
        [34, 27, 29],
        [27, 33, 30],
        [29, 28, 22],
        [29, 22, 17],
        [29, 17, 16],
        [28, 26, 22],
        [26, 23, 22],
        [9, 8, 32],
        [9, 32, 14],
        [14, 32, 34],
        [14, 34, 15],
        [15, 34, 29],
        [15, 29, 16],
    ];
    const ASKEW_POS: [[f64; 3]; 72] = [
        [5.344999873280001, 0.01, 0.0],
        [5.344999873280001, 0.01, 3.25],
        [-1.26720166804e-7, 0.01, 3.25],
        [-1.26720166804e-7, 0.01, 0.0],
        [0.0199998732798, 0.01, 0.08],
        [0.0199998732798, 0.01, 3.235],
        [5.045, 0.01, 3.235],
        [5.045, 0.01, 3.22],
        [5.045, 0.01, 2.73],
        [4.9449998732800005, 0.01, 2.73],
        [4.9449998732800005, 0.01, 0.08],
        [5.344999873280001, 0.02, 0.0],
        [5.344999873280001, 0.02, 3.25],
        [5.344999873280001, 0.01, 3.25],
        [5.344999873280001, 0.01, 0.0],
        [5.045, 0.019778963343, 3.25],
        [0.0199998732798, 0.02, 3.25],
        [-1.26720166804e-7, 0.02, 3.25],
        [-1.26720166804e-7, 0.01, 3.25],
        [5.344999873280001, 0.01, 3.25],
        [5.344999873280001, 0.02, 3.25],
        [5.045, 0.020000002384199998, 3.25],
        [-1.26720166804e-7, 0.01, 0.0],
        [-1.26720166804e-7, 0.01, 3.25],
        [-1.26720166804e-7, 0.02, 3.25],
        [-1.26720166804e-7, 0.02, 0.0],
        [-1.26720166804e-7, 0.02, 0.0],
        [5.344999873280001, 0.02, 0.0],
        [5.344999873280001, 0.01, 0.0],
        [-1.26720166804e-7, 0.01, 0.0],
        [0.0199998732798, 0.020000000001400002, 0.08],
        [0.0199998732798, 0.02, 3.235],
        [0.0199998732798, 0.01, 3.235],
        [0.0199998732798, 0.01, 0.08],
        [5.045, 0.01, 3.235],
        [0.0199998732798, 0.01, 3.235],
        [0.0199998732798, 0.02, 3.235],
        [5.045, 0.019778963343, 3.235],
        [5.045, 0.019778963343, 3.25],
        [5.045, 0.020000002384199998, 3.25],
        [5.045, 0.0200000021856, 2.73],
        [5.045, 0.01, 2.73],
        [5.045, 0.01, 3.22],
        [5.045, 0.01, 3.235],
        [5.045, 0.019778963343, 3.235],
        [5.045, 0.0200000021856, 2.73],
        [4.9449998732800005, 0.020000002384199998, 2.73],
        [4.9449998732800005, 0.01, 2.73],
        [5.045, 0.01, 2.73],
        [4.9449998732800005, 0.020000002384199998, 2.73],
        [4.9449998732800005, 0.0200000000699, 0.08],
        [4.9449998732800005, 0.01, 0.08],
        [4.9449998732800005, 0.01, 2.73],
        [4.9449998732800005, 0.0200000000699, 0.08],
        [0.0199998732798, 0.020000000001400002, 0.08],
        [0.0199998732798, 0.01, 0.08],
        [4.9449998732800005, 0.01, 0.08],
        [4.9449998732800005, 0.020000002384199998, 2.73],
        [5.045, 0.0200000021856, 2.73],
        [5.045, 0.020000002384199998, 3.25],
        [5.344999873280001, 0.02, 3.25],
        [5.344999873280001, 0.02, 0.0],
        [-1.26720166804e-7, 0.02, 0.0],
        [-1.26720166804e-7, 0.02, 3.25],
        [0.0199998732798, 0.02, 3.25],
        [0.0199998732798, 0.02, 3.235],
        [0.0199998732798, 0.020000000001400002, 0.08],
        [4.9449998732800005, 0.0200000000699, 0.08],
        [0.0199998732798, 0.02, 3.25],
        [5.045, 0.019778963343, 3.25],
        [5.045, 0.019778963343, 3.235],
        [0.0199998732798, 0.02, 3.235],
    ];
    const ASKEW_TRIS: [[u32; 3]; 48] = [
        [0, 1, 6],
        [6, 7, 0],
        [0, 8, 9],
        [0, 9, 10],
        [3, 0, 10],
        [3, 10, 4],
        [3, 4, 5],
        [5, 6, 1],
        [5, 1, 2],
        [5, 2, 3],
        [7, 8, 0],
        [14, 11, 12],
        [12, 13, 14],
        [15, 16, 17],
        [15, 17, 18],
        [15, 18, 19],
        [21, 15, 19],
        [19, 20, 21],
        [25, 22, 23],
        [23, 24, 25],
        [29, 26, 27],
        [27, 28, 29],
        [33, 30, 31],
        [31, 32, 33],
        [37, 34, 35],
        [35, 36, 37],
        [44, 38, 39],
        [44, 39, 40],
        [44, 40, 41],
        [41, 42, 44],
        [42, 43, 44],
        [48, 45, 46],
        [46, 47, 48],
        [52, 49, 50],
        [50, 51, 52],
        [56, 53, 54],
        [54, 55, 56],
        [67, 57, 58],
        [58, 59, 60],
        [67, 58, 60],
        [67, 60, 61],
        [67, 61, 62],
        [62, 63, 64],
        [64, 65, 62],
        [62, 66, 67],
        [65, 66, 62],
        [71, 68, 69],
        [69, 70, 71],
    ];

    #[test]
    fn cutter_a_little_off_the_faces_it_is_flush_with() {
        let wall = cube(v3(0.0, 0.11, 0.0), v3(3.75, 0.125, 3.9));
        let cutter = Mesh {
            positions: CUTTER_UM
                .iter()
                .map(|p| v3(p[0] as f64, p[1] as f64, p[2] as f64) * 1e-6)
                .collect(),
            triangles: CUTTER_TRIS.to_vec(),
            ..Mesh::default()
        };
        let mut m = boolean(&wall, &cutter, BoolOp::Difference);
        m.split_t_junctions();
        m.close_within(EPS);
        assert_eq!(m.open_edge_count(), 0);
        // Within the volume the cutter loses where it is moved on to the face.
        assert!(
            (m.volume() - (wall.volume() - cutter.volume())).abs() < 2e-4,
            "{}",
            m.volume()
        );
    }

    #[test]
    fn cutter_face_a_little_askew_to_the_face_it_is_flush_with() {
        // A grooved wall layer 10 mm thick and a cutter whose outer face is
        // written 0.22 mm off the layer's face at one end, 5 m away
        // (S_Office #996270).
        let mesh = |pos: &[[f64; 3]], tris: &[[u32; 3]]| Mesh {
            positions: pos.iter().map(|p| v3(p[0], p[1], p[2])).collect(),
            triangles: tris.to_vec(),
            ..Mesh::default()
        };
        let layer = mesh(&GROOVED_POS, &GROOVED_TRIS);
        let cutter = mesh(&ASKEW_POS, &ASKEW_TRIS);
        let mut m = boolean(&layer, &cutter, BoolOp::Difference);
        m.split_t_junctions();
        m.close_within(EPS);
        assert_eq!(m.open_edge_count(), 0);
        assert!((m.volume() - 0.155889).abs() < 1e-5, "{}", m.volume());
    }

    #[test]
    fn cap_of_a_finely_tessellated_sphere() {
        // A sphere of 5,000 triangles (its tree a chain 5,000 deep) and a
        // box cutting a cap 0.5 high off it.
        let (r, nu, nv) = (5.0, 100usize, 26usize);
        let mut sphere = Mesh::default();
        sphere.positions.push(v3(0.0, 0.0, -r));
        for j in 1..nv {
            let phi = std::f64::consts::PI * (j as f64 / nv as f64) - std::f64::consts::FRAC_PI_2;
            for i in 0..nu {
                let th = std::f64::consts::TAU * i as f64 / nu as f64;
                sphere.positions.push(v3(
                    r * phi.cos() * th.cos(),
                    r * phi.cos() * th.sin(),
                    r * phi.sin(),
                ));
            }
        }
        sphere.positions.push(v3(0.0, 0.0, r));
        let ring = |j: usize, i: usize| (1 + (j - 1) * nu + i % nu) as u32;
        let top = sphere.positions.len() as u32 - 1;
        for i in 0..nu {
            sphere.triangles.push([0, ring(1, i + 1), ring(1, i)]);
            sphere
                .triangles
                .push([top, ring(nv - 1, i), ring(nv - 1, i + 1)]);
            for j in 1..nv - 1 {
                let (a, b, c, d) = (
                    ring(j, i),
                    ring(j, i + 1),
                    ring(j + 1, i + 1),
                    ring(j + 1, i),
                );
                sphere.triangles.push([a, b, c]);
                sphere.triangles.push([a, c, d]);
            }
        }
        assert!(sphere.triangles.len() >= 5000);
        let block = cube(v3(-6.0, -6.0, 4.5), v3(6.0, 6.0, 6.0));
        let mut m = boolean(&sphere, &block, BoolOp::Intersection);
        m.split_t_junctions();
        m.close_within(EPS);
        assert_eq!(m.open_edge_count(), 0);
        // The cap of the polyhedron, a little less than the sphere's.
        let h = 0.5;
        let exact = std::f64::consts::PI * h * h * (3.0 * r - h) / 3.0;
        assert!(
            m.volume() < exact && m.volume() > 0.9 * exact,
            "{}",
            m.volume()
        );
    }

    #[test]
    fn disjoint_operands_pass_through() {
        let a = cube(v3(0.0, 0.0, 0.0), v3(1.0, 1.0, 1.0));
        let b = cube(v3(5.0, 5.0, 5.0), v3(6.0, 6.0, 6.0));
        assert_eq!(boolean(&a, &b, BoolOp::Difference), a);
    }
}
