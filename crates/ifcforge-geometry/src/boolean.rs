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
const EPS: f64 = 5e-5;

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

/// Bounds the work of one operation (polygons created by splits).
const MAX_POLYS: usize = 2_000_000;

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
        let mut made = 0usize;
        while let Some((at, polys)) = stack.pop() {
            if polys.is_empty() {
                continue;
            }
            made += polys.len();
            if made > MAX_POLYS {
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
            for p in polys {
                split(&plane, p, &mut cf, &mut cb, &mut f, &mut b);
            }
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

fn boolean_closed(a: &Mesh, b: &Mesh, op: BoolOp) -> Mesh {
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
            let (b, b_closed) = if r.is(&second, "IfcHalfSpaceSolid") {
                (self.half_space(&second, &a.bounds())?, true)
            } else {
                let m = self.solid_depth(&second, depth + 1)?;
                (m, !self.is_surface_item(&second))
            };
            a = boolean_with(&a, &b, op, a_closed, b_closed);
            // A union with an open operand, or a cut of an open one, stays
            // open.
            a_closed = a_closed && (b_closed || op != BoolOp::Union);
        }
        Ok(a)
    }

    fn piece_is_surface(&self, item: u64) -> bool {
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
            let boundary = self.curve_points_2d(&*r.need_inst(inst, "PolygonalBoundary")?)?;
            let mut region = crate::profile::Region {
                outer: boundary,
                holes: vec![],
            };
            region.normalize();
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
            let mut prism = loft(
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
            for c in &cutters {
                piece.mesh = boolean_with(&piece.mesh, c, BoolOp::Difference, closed, true);
            }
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
    fn disjoint_operands_pass_through() {
        let a = cube(v3(0.0, 0.0, 0.0), v3(1.0, 1.0, 1.0));
        let b = cube(v3(5.0, 5.0, 5.0), v3(6.0, 6.0, 6.0));
        assert_eq!(boolean(&a, &b, BoolOp::Difference), a);
    }
}
