// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Representation items to meshes: swept solids, primitives, boundary
//! representations, tessellations and mapped items.

use std::f64::consts::TAU;

use crate::access::{Inst, boolean, list, number};
use crate::math::{Transform, Vec3, v3};
use crate::mesh::Mesh;
use crate::profile::Profile;
use crate::repair::{RepairKind, note, note_at};
use crate::style::Color;
use crate::{Engine, GeomError};

/// A mesh of one representation item, with its colour if styled.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub mesh: Mesh,
    pub color: Option<Color>,
    /// The `IfcSurfaceTexture` drawn on it (with `mesh.uv`), if any.
    pub texture: Option<u64>,
    /// The representation item it comes from.
    pub item: u64,
}

/// A region in 3D: outer boundary and holes.
#[derive(Debug, Clone)]
pub(crate) struct Ring3 {
    pub outer: Vec<Vec3>,
    pub holes: Vec<Vec<Vec3>>,
}

/// The regions of a profile placed by `t`.
pub(crate) fn place_profile(p: &Profile, t: &Transform) -> Vec<Ring3> {
    let f = |l: &Vec<crate::math::Vec2>| l.iter().map(|q| t.point(q.to3(0.0))).collect::<Vec<_>>();
    p.regions
        .iter()
        .map(|r| Ring3 {
            outer: f(&r.outer),
            holes: r.holes.iter().map(f).collect(),
        })
        .collect()
}

/// Joins consecutive sections with the same topology, with caps at the
/// ends. Sections run along the sweep; profile loops are anticlockwise
/// about the sweep direction (holes clockwise).
pub(crate) fn loft(sections: &[Vec<Ring3>], caps: bool) -> Mesh {
    match cut_seams(sections) {
        Some((sections, skip)) => loft_skipping(&sections, caps, &skip),
        None => loft_skipping(sections, caps, &[]),
    }
}

/// A ring that runs back over a stretch of itself (a profile whose parts
/// touch along a side, written as one outline) would sweep that stretch
/// twice, the two walls facing each other with nothing between them: a
/// sheet inside the solid. The corners of a ring lying on another of its
/// sides are put in that side (in every section alike), and the sides
/// then run both ways are marked to be left out: per region, loop (outer
/// first) and side. `None` where there are none.
#[allow(clippy::type_complexity)]
fn cut_seams(sections: &[Vec<Ring3>]) -> Option<(Vec<Vec<Ring3>>, Vec<Vec<Vec<bool>>>)> {
    let first = sections.first()?;
    // Every section with the same rings, corner for corner.
    let shape = |s: &Vec<Ring3>| -> Vec<Vec<usize>> {
        s.iter()
            .map(|r| {
                std::iter::once(r.outer.len())
                    .chain(r.holes.iter().map(Vec::len))
                    .collect()
            })
            .collect()
    };
    let want = shape(first);
    if sections.iter().any(|s| shape(s) != want) {
        return None;
    }
    let loops = |r: &Ring3| -> Vec<Vec<Vec3>> {
        std::iter::once(r.outer.clone())
            .chain(r.holes.iter().cloned())
            .collect()
    };
    let mut out: Vec<Vec<Ring3>> = sections.to_vec();
    let mut skip = Vec::with_capacity(first.len());
    let mut any = false;
    for (ri, ring) in first.iter().enumerate() {
        let ls = loops(ring);
        let n: usize = ls.iter().map(Vec::len).sum();
        if n > 4096 {
            skip.push(ls.iter().map(|l| vec![false; l.len()]).collect());
            continue;
        }
        let corners: Vec<(usize, usize)> = ls
            .iter()
            .enumerate()
            .flat_map(|(li, l)| (0..l.len()).map(move |i| (li, i)))
            .collect();
        // For each side, the corners lying inside it, by position.
        let mut extra: Vec<Vec<Vec<(f64, usize, usize)>>> =
            ls.iter().map(|l| vec![Vec::new(); l.len()]).collect();
        let mut found = false;
        for (li, l) in ls.iter().enumerate() {
            for j in 0..l.len() {
                let (a, b) = (l[j], l[(j + 1) % l.len()]);
                let d = b - a;
                let len2 = d.length_squared();
                if len2 <= 0.0 {
                    continue;
                }
                let tol = 1e-9 * (1.0 + a.length().max(b.length()));
                for &(lk, i) in &corners {
                    let p = ls[lk][i];
                    if p == a || p == b {
                        continue;
                    }
                    let t = (p - a).dot(d) / len2;
                    if t <= 0.0 || t >= 1.0 || (a + d * t - p).length() > tol {
                        continue;
                    }
                    extra[li][j].push((t, lk, i));
                    found = true;
                }
            }
        }
        if !found {
            skip.push(ls.iter().map(|l| vec![false; l.len()]).collect());
            continue;
        }
        // The new loops of section 0, to find sides run both ways.
        let grown = |sec: &Ring3| -> Vec<Vec<Vec3>> {
            let src = loops(sec);
            src.iter()
                .enumerate()
                .map(|(li, l)| {
                    let mut v = Vec::with_capacity(l.len());
                    for j in 0..l.len() {
                        v.push(l[j]);
                        let mut e = extra[li][j].clone();
                        e.sort_by(|x, y| x.0.total_cmp(&y.0));
                        e.dedup_by(|x, y| src[x.1][x.2] == src[y.1][y.2]);
                        v.extend(e.iter().map(|&(_, lk, i)| src[lk][i]));
                    }
                    v
                })
                .collect()
        };
        let g0 = grown(ring);
        let key = |p: Vec3| [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
        let mut sides: Vec<([u64; 3], [u64; 3])> = g0
            .iter()
            .flat_map(|l| (0..l.len()).map(move |j| (key(l[j]), key(l[(j + 1) % l.len()]))))
            .collect();
        sides.sort_unstable();
        let marks: Vec<Vec<bool>> = g0
            .iter()
            .map(|l| {
                (0..l.len())
                    .map(|j| {
                        let (a, b) = (l[j], l[(j + 1) % l.len()]);
                        a != b && sides.binary_search(&(key(b), key(a))).is_ok()
                    })
                    .collect()
            })
            .collect();
        if !marks.iter().flatten().any(|&x| x) {
            skip.push(ls.iter().map(|l| vec![false; l.len()]).collect());
            continue;
        }
        any = true;
        for (sec, o) in sections.iter().zip(out.iter_mut()) {
            let mut g = grown(&sec[ri]);
            let outer = g.remove(0);
            o[ri] = Ring3 { outer, holes: g };
        }
        skip.push(marks);
    }
    any.then_some((out, skip))
}

/// As [`loft`], with every side swept, also those a ring runs back over.
pub(crate) fn loft_as_written(sections: &[Vec<Ring3>], caps: bool) -> Mesh {
    loft_skipping(sections, caps, &[])
}

fn loft_skipping(sections: &[Vec<Ring3>], caps: bool, skip: &[Vec<Vec<bool>>]) -> Mesh {
    let mut m = Mesh::default();
    let quad = |m: &mut Mesh, a: Vec3, b: Vec3, c: Vec3, d: Vec3| {
        let (ia, ib, ic, id) = (m.push(a), m.push(b), m.push(c), m.push(d));
        if (b - a).cross(c - a).length_squared() > 0.0 {
            m.triangles.push([ia, ib, ic]);
        }
        if (c - a).cross(d - a).length_squared() > 0.0 {
            m.triangles.push([ia, ic, id]);
        }
    };
    for w in sections.windows(2) {
        for (ri, (r0, r1)) in w[0].iter().zip(&w[1]).enumerate() {
            let loops0 = std::iter::once(&r0.outer).chain(&r0.holes);
            let loops1 = std::iter::once(&r1.outer).chain(&r1.holes);
            for (li, (l0, l1)) in loops0.zip(loops1).enumerate() {
                let n = l0.len().min(l1.len());
                let marks = skip.get(ri).and_then(|r| r.get(li));
                for j in 0..n {
                    if marks.and_then(|m| m.get(j)).copied().unwrap_or(false) {
                        continue;
                    }
                    let k = (j + 1) % n;
                    quad(&mut m, l0[j], l0[k], l1[k], l1[j]);
                }
            }
        }
    }
    if caps {
        if let Some(first) = sections.first() {
            for r in first {
                let outer: Vec<Vec3> = r.outer.iter().rev().copied().collect();
                let holes: Vec<Vec<Vec3>> = r
                    .holes
                    .iter()
                    .map(|h| h.iter().rev().copied().collect())
                    .collect();
                m.add_polygon(&outer, &holes);
            }
        }
        if let Some(last) = sections.last() {
            for r in last {
                m.add_polygon(&r.outer, &r.holes);
            }
        }
    }
    m
}

/// Affine maps from a profile plane to each vertex of a directrix: the
/// profile is perpendicular to the curve along each segment and mitred at
/// the vertices. `frame` gives the profile x axis for a tangent and the
/// previous x axis.
/// A polyline with each corner replaced by a tangent arc of radius `f`
/// (smaller where the segments are too short for it).
pub(crate) fn fillet(pts: &[Vec3], f: f64, tol: &crate::curve::Tol) -> Vec<Vec3> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let mut out = vec![pts[0]];
    // How much of each segment the previous corner already used.
    let mut used = 0.0;
    for i in 1..pts.len() - 1 {
        let (p0, p, p1) = (pts[i - 1], pts[i], pts[i + 1]);
        let (la, lb) = ((p - p0).length(), (p1 - p).length());
        let (Some(a), Some(b)) = ((p - p0).normalized(), (p1 - p).normalized()) else {
            continue;
        };
        let turn = a.dot(b).clamp(-1.0, 1.0).acos();
        if turn < 1e-6 || turn > std::f64::consts::PI - 1e-6 {
            out.push(p);
            used = 0.0;
            continue;
        }
        let half = (turn / 2.0).tan();
        let d = (f * half).min(la - used).min(lb / 2.0).max(0.0);
        let rad = d / half;
        let Some(n) = (b - a).normalized() else {
            out.push(p);
            used = 0.0;
            continue;
        };
        let c = p + n * (rad / (turn / 2.0).cos());
        let start = p - a * d;
        let Some(axis) = a.cross(b).normalized() else {
            out.push(p);
            used = 0.0;
            continue;
        };
        let k = tol.arc_segments(rad, turn).max(2);
        for j in 0..=k {
            let rot = Transform::rotation(axis, turn * j as f64 / k as f64);
            out.push(c + rot.vector(start - c));
        }
        used = d;
    }
    out.push(pts[pts.len() - 1]);
    out.dedup_by(|x, y| (*x - *y).length_squared() < 1e-18);
    out
}

/// Turns the first and last frames of a sweep to the curve's own tangents
/// at its ends: along a curve sampled by chords the end sections would
/// otherwise lean by half a chord's turn.
pub(crate) fn align_end_frames(
    frames: &mut [Transform],
    curve: &crate::curve::Curve,
    start: f64,
    end: f64,
) {
    let n = frames.len();
    if n < 2 {
        return;
    }
    let h = ((end - start).abs() * 1e-6).max(1e-9) * if end >= start { 1.0 } else { -1.0 };
    let t0 = (curve.eval(start + h) - curve.eval(start)).normalized();
    let t1 = (curve.eval(end) - curve.eval(end - h)).normalized();
    let fix = |f: &mut Transform, t: Option<Vec3>| {
        let Some(t) = t else { return };
        // Only a small correction: a corner of a polyline is no tangent.
        if t.dot(f.z) < 0.866 {
            return;
        }
        if let Some(x) = (f.x - t * f.x.dot(t)).normalized() {
            let scale = f.x.length();
            f.x = x * scale;
            f.y = t.cross(x) * f.y.length();
            f.z = t;
        }
    };
    fix(&mut frames[0], t0);
    fix(&mut frames[n - 1], t1);
}

pub(crate) fn sweep_frames(
    pts: &[Vec3],
    mut frame: impl FnMut(Vec3, Option<Vec3>) -> Vec3,
) -> Vec<Transform> {
    let n = pts.len();
    let mut out = Vec::with_capacity(n);
    if n < 2 {
        return out;
    }
    // Repeated points (where segments join) have no direction of their
    // own: they take the nearest one before, or else after. Below 1e-9 a
    // step is rounding noise, its direction meaningless.
    let raw: Vec<Option<Vec3>> = pts
        .windows(2)
        .map(|w| {
            let d = w[1] - w[0];
            if d.length() > 1e-9 {
                d.normalized()
            } else {
                None
            }
        })
        .collect();
    let mut tangents: Vec<Vec3> = Vec::with_capacity(raw.len());
    let mut last = None;
    for (i, t) in raw.iter().enumerate() {
        let t = t
            .or(last)
            .or_else(|| raw[i..].iter().flatten().next().copied())
            .unwrap_or(Vec3::Z);
        last = Some(t);
        tangents.push(t);
    }
    let mut xs: Vec<Vec3> = Vec::with_capacity(tangents.len());
    for (i, t) in tangents.iter().enumerate() {
        let x = frame(*t, xs.get(i.wrapping_sub(1)).copied());
        xs.push(x);
    }
    for k in 0..n {
        let (t_in, x_in) = if k == 0 {
            (tangents[0], xs[0])
        } else {
            (tangents[k - 1], xs[k - 1])
        };
        let t_out = tangents.get(k).copied().unwrap_or(t_in);
        let m = (t_in + t_out).normalized().unwrap_or(t_in);
        let y_in = t_in.cross(x_in);
        // Project along the incoming tangent onto the mitre plane.
        let den = t_in.dot(m);
        let proj = |v: Vec3| {
            if den.abs() < 0.05 {
                v
            } else {
                v - t_in * (v.dot(m) / den)
            }
        };
        out.push(Transform {
            x: proj(x_in),
            y: proj(y_in),
            z: m,
            t: pts[k],
        });
    }
    out
}

/// The x axis for a tangent, transported from the previous one (or
/// started from `start`).
pub(crate) fn transported(start: Option<Vec3>) -> impl FnMut(Vec3, Option<Vec3>) -> Vec3 {
    move |t, prev| {
        let base = prev.or(start).unwrap_or_else(|| {
            // Profile y up where possible.
            let up = if t.z.abs() < 0.9 { Vec3::Z } else { Vec3::Y };
            up.cross(t)
        });
        (base - t * base.dot(t))
            .normalized()
            .unwrap_or_else(|| t.any_perpendicular())
    }
}

impl Engine<'_> {
    /// The meshes of a representation item, in the coordinates of its
    /// representation.
    pub fn item(&self, inst: &Inst) -> Result<Vec<Piece>, GeomError> {
        self.item_depth(inst, 0)
    }

    pub(crate) fn item_depth(&self, inst: &Inst, depth: u32) -> Result<Vec<Piece>, GeomError> {
        if depth > 32 {
            return Err(GeomError::at(
                inst.id,
                "representation items are nested too deeply",
            ));
        }
        let r = &self.r;
        let color = self.item_color(inst.id);
        if r.is(inst, "IfcMappedItem") {
            let source = r.need_inst(inst, "MappingSource")?;
            let origin = self.axis_placement(&*r.need_inst(&source, "MappingOrigin")?)?;
            let target = self.transformation_operator(&*r.need_inst(inst, "MappingTarget")?)?;
            let t = target.then_after(&origin);
            let rep = r.need_inst(&source, "MappedRepresentation")?;
            let mut out = Vec::new();
            let texture = self.item_texture(inst.id);
            for it in r.insts(&rep, "Items")? {
                for mut p in self.item_depth(&it, depth + 1)? {
                    if p.texture.is_none()
                        && let Some(tx) = texture
                    {
                        self.generate_uv(&mut p.mesh, tx);
                        self.transform_uv(&mut p.mesh, tx);
                        p.texture = Some(tx);
                    }
                    p.mesh.transform(&t);
                    p.color = p.color.or(color);
                    out.push(p);
                }
            }
            return Ok(out);
        }
        if r.is(inst, "IfcTessellatedFaceSet")
            && let Some(map) = self.texture_map(inst.id)
        {
            let positions = self.face_set_points(inst)?;
            let (mut mesh, texture) = self.textured_face_set(inst, map, &positions)?;
            if let Some(tx) = texture {
                self.transform_uv(&mut mesh, tx);
            } else {
                mesh.uv.clear();
            }
            return Ok(if mesh.is_empty() {
                vec![]
            } else {
                vec![Piece {
                    mesh,
                    color,
                    texture,
                    item: inst.id,
                }]
            });
        }
        if r.is(inst, "IfcTessellatedFaceSet")
            && let Some(faces) = self.face_colors(inst.id)
        {
            return self.coloured_face_set(inst, &faces, color);
        }
        self.face_texture.set(None);
        let mut mesh = self.solid_depth(inst, depth)?;
        // A texture of the item's style, or of its faces' texture maps.
        let texture = self.item_texture(inst.id).or(self.face_texture.take());
        match texture {
            Some(tx) => {
                self.generate_uv(&mut mesh, tx);
                self.transform_uv(&mut mesh, tx);
            }
            None => mesh.uv.clear(),
        }
        Ok(if mesh.is_empty() {
            vec![]
        } else {
            vec![Piece {
                mesh,
                color,
                texture,
                item: inst.id,
            }]
        })
    }

    /// The mesh of a geometric item that is not a mapped item.
    pub fn solid(&self, inst: &Inst) -> Result<Mesh, GeomError> {
        self.solid_depth(inst, 0)
    }

    pub(crate) fn solid_depth(&self, inst: &Inst, depth: u32) -> Result<Mesh, GeomError> {
        if depth > 32 {
            return Err(GeomError::at(inst.id, "solids are nested too deeply"));
        }
        let r = &self.r;
        if r.is(inst, "IfcSweptAreaSolid") {
            let mut m = self.swept_area(inst)?;
            if r.has_attr(inst, "Position") {
                m.transform(&self.opt_placement(inst, "Position")?);
            }
            return Ok(m);
        }
        if r.is(inst, "IfcSweptDiskSolid") {
            return self.swept_disk(inst);
        }
        // Faces as written: points repeated a little apart are joined.
        if r.is(inst, "IfcTriangulatedFaceSet") || r.is(inst, "IfcTriangulatedIrregularNetwork") {
            let mut m = self.triangulated_face_set(inst)?;
            note_at(
                RepairKind::GapsClosed,
                inst.id,
                m.close_within(self.precision),
            );
            return Ok(m);
        }
        if r.is(inst, "IfcPolygonalFaceSet") {
            let mut m = self.polygonal_face_set(inst)?;
            note_at(
                RepairKind::GapsClosed,
                inst.id,
                m.close_within(self.precision),
            );
            return Ok(m);
        }
        if r.is(inst, "IfcManifoldSolidBrep") {
            if r.is(inst, "IfcAdvancedBrep") {
                return self.advanced_brep(inst);
            }
            // Faces written against their neighbours are turned to agree.
            // Faces written twice are kept once.
            let mut m = self.shell(&*r.need_inst(inst, "Outer")?)?;
            // Within the model precision, or, where that leaves gaps,
            // within the tolerance of Boolean operations if that closes
            // more.
            let mut wide = m.clone();
            let mut joined = m.close_within(self.precision);
            let open = m.open_edge_count();
            if open > 0 && self.precision < crate::boolean::EPS {
                let more = wide.close_within(crate::boolean::EPS);
                if wide.open_edge_count() < open {
                    m = wide;
                    joined = more;
                }
            }
            note_at(RepairKind::GapsClosed, inst.id, joined);
            note_at(
                RepairKind::DuplicateFacesDropped,
                inst.id,
                m.drop_duplicates(),
            );
            note_at(RepairKind::FacesFlipped, inst.id, m.orient_consistently());
            // A face missing from a closed shell, where the hole is flat.
            note_at(
                RepairKind::HolesFilled,
                inst.id,
                m.fill_flat_holes(self.precision),
            );
            if m.volume() < 0.0 {
                note_at(RepairKind::ShellTurnedOutward, inst.id, 1);
            }
            m.orient_outward();
            if r.has_attr(inst, "Voids") {
                for v in r.insts(inst, "Voids")? {
                    let mut h = self.shell(&v)?;
                    h.close_within(self.precision);
                    h.orient_consistently();
                    h.orient_outward();
                    h.flip();
                    m.append(&h);
                }
            }
            return Ok(m);
        }
        if r.is(inst, "IfcShellBasedSurfaceModel") {
            let mut m = Mesh::default();
            for s in r.insts(inst, "SbsmBoundary")? {
                let mut sh = self.shell(&s)?;
                sh.close_within(self.precision);
                m.append(&sh);
            }
            return Ok(m);
        }
        if r.is(inst, "IfcFaceBasedSurfaceModel") {
            let mut m = Mesh::default();
            for s in r.insts(inst, "FbsmFaces")? {
                let mut sh = self.shell(&s)?;
                sh.close_within(self.precision);
                m.append(&sh);
            }
            return Ok(m);
        }
        if r.is(inst, "IfcConnectedFaceSet") {
            let mut m = self.shell(inst)?;
            m.close_within(self.precision);
            return Ok(m);
        }
        if r.is(inst, "IfcFace") {
            let mut m = Mesh::default();
            self.face(inst, &mut m)?;
            return Ok(m);
        }
        if r.is(inst, "IfcCsgPrimitive3D") {
            let mut m = self.primitive(inst)?;
            m.transform(&self.opt_placement(inst, "Position")?);
            return Ok(m);
        }
        if r.is(inst, "IfcCsgSolid") {
            return self.solid_depth(&*r.need_inst(inst, "TreeRootExpression")?, depth + 1);
        }
        if r.is(inst, "IfcBooleanResult") {
            return self.boolean_result(inst, depth);
        }
        if r.is(inst, "IfcHalfSpaceSolid") {
            return Err(GeomError::at(
                inst.id,
                "a half space is unbounded: it is only an operand",
            ));
        }
        if r.is(inst, "IfcSectionedSolid")
            || r.is(inst, "IfcSectionedSpine")
            || r.is(inst, "IfcSectionedSurface")
        {
            return self.sectioned_solid(inst);
        }
        if r.is(inst, "IfcSurface") {
            return self.surface_mesh(inst);
        }
        if r.is(inst, "IfcGeometricSet") && !r.is(inst, "IfcGeometricCurveSet") {
            // The surfaces of the set; its points and curves have no area.
            let mut m = Mesh::default();
            for e in r.insts(inst, "Elements")? {
                if r.is(&e, "IfcSurface") {
                    m.append(&self.surface_mesh(&e)?);
                }
            }
            return Ok(m);
        }
        if r.is(inst, "IfcCurve")
            || r.is(inst, "IfcGeometricSet")
            || r.is(inst, "IfcPoint")
            || r.is(inst, "IfcAnnotationFillArea")
            || r.is(inst, "IfcTextLiteral")
            || r.is(inst, "IfcVector")
            || r.is(inst, "IfcDirection")
            || r.is(inst, "IfcPlacement")
            || r.is(inst, "IfcBoundingBox")
            || r.is(inst, "IfcPlanarExtent")
            // Drawing and presentation items, drawn by `drawing.rs`.
            || r.is(inst, "IfcStyledItem")
            || r.is(inst, "IfcDraughtingCallout")
            || r.is(inst, "IfcDefinedSymbol")
            || r.is(inst, "IfcAnnotationSurface")
            || r.is(inst, "IfcFillAreaStyleTileSymbolWithStyle")
            || r.is(inst, "IfcLightSource")
        {
            // Not a surface or a solid: nothing to mesh.
            return Ok(Mesh::default());
        }
        Err(GeomError::at(
            inst.id,
            format!("{} is not supported yet", r.name_of(inst)),
        ))
    }

    fn swept_area(&self, inst: &Inst) -> Result<Mesh, GeomError> {
        let r = &self.r;
        let profile = self.profile(&*r.need_inst(inst, "SweptArea")?)?;
        let closed = !profile.regions.is_empty();
        if r.is(inst, "IfcExtrudedAreaSolid") {
            let dir = self.direction(&*r.need_inst(inst, "ExtrudedDirection")?)?;
            let depth = r.need_f64(inst, "Depth")? * self.units.length;
            if depth <= 0.0 {
                return Err(GeomError::at(inst.id, "the depth is not positive"));
            }
            let top = Transform::translation(dir * depth);
            let end = if r.is(inst, "IfcExtrudedAreaSolidTapered") {
                self.profile(&*r.need_inst(inst, "EndSweptArea")?)?
            } else {
                profile.clone()
            };
            let mut m = self.loft_profiles(inst, &profile, &end, &[Transform::IDENTITY, top])?;
            if closed {
                m.orient_outward();
            }
            return Ok(m);
        }
        if r.is(inst, "IfcRevolvedAreaSolid") {
            let axis = self.axis_placement(&*r.need_inst(inst, "Axis")?)?;
            let angle = r.need_f64(inst, "Angle")? * self.units.angle;
            if angle.abs() < 1e-12 {
                return Err(GeomError::at(inst.id, "the angle is zero"));
            }
            let angle = angle.clamp(-TAU, TAU);
            let radius = profile
                .regions
                .iter()
                .flat_map(|g| g.outer.iter())
                .chain(profile.open.iter().flatten())
                .map(|p| {
                    let d = p.to3(0.0) - axis.t;
                    (d - axis.z * d.dot(axis.z)).length()
                })
                .fold(0.0, f64::max);
            let n = self.tol().arc_segments(radius, angle).max(3);
            let full = (angle.abs() - TAU).abs() < 1e-9;
            let frames: Vec<Transform> = (0..=n)
                .map(|i| {
                    let a = angle * i as f64 / n as f64;
                    Transform::translation(axis.t)
                        .then_after(&Transform::rotation(axis.z, a))
                        .then_after(&Transform::translation(-axis.t))
                })
                .collect();
            let end = if r.is(inst, "IfcRevolvedAreaSolidTapered") {
                self.profile(&*r.need_inst(inst, "EndSweptArea")?)?
            } else {
                profile.clone()
            };
            let mut m = self.loft_profiles(inst, &profile, &end, &frames)?;
            if full {
                // No caps on a full turn: rebuild without them.
                let mut sections: Vec<Vec<Ring3>> =
                    frames.iter().map(|f| place_profile(&profile, f)).collect();
                // The last section is the first: a turn rounded off would
                // leave it a little apart, and the shell open there.
                if let Some(first) = sections.first().cloned()
                    && let Some(last) = sections.last_mut()
                {
                    *last = first;
                }
                m = loft(&sections, false);
            }
            if closed {
                m.orient_outward();
            }
            return Ok(m);
        }
        // Sweeps along a directrix.
        let directrix = self.curve(&*r.need_inst(inst, "Directrix")?)?;
        let (start, end) = self.sweep_range(inst, &directrix);
        let pts = directrix.points_between(start, end, &self.tol());
        if pts.len() < 2 {
            return Err(GeomError::at(inst.id, "the directrix is too short"));
        }
        let frames = if r.is(inst, "IfcFixedReferenceSweptAreaSolid") {
            let fixed = self.direction(&*r.need_inst(inst, "FixedReference")?)?;
            sweep_frames(&pts, move |t, _| {
                (fixed - t * fixed.dot(t))
                    .normalized()
                    .unwrap_or_else(|| t.any_perpendicular())
            })
        } else if r.is(inst, "IfcSurfaceCurveSweptAreaSolid") {
            // The profile y axis follows the normal of the reference
            // surface (a plane, by far the most common).
            let surface = r.need_inst(inst, "ReferenceSurface")?;
            let normal = if r.is(&surface, "IfcPlane") {
                self.axis_placement(&*r.need_inst(&surface, "Position")?)?.z
            } else {
                Vec3::Z
            };
            sweep_frames(&pts, move |t, _| {
                let y = (normal - t * normal.dot(t))
                    .normalized()
                    .unwrap_or_else(|| t.any_perpendicular());
                y.cross(t)
            })
        } else if r.is(inst, "IfcDirectrixCurveSweptAreaSolid")
            || r.is(inst, "IfcDirectrixDerivedReferenceSweptAreaSolid")
        {
            return self.directrix_sweep(inst, &profile, &directrix, start, end);
        } else {
            return Err(GeomError::at(
                inst.id,
                format!("{} is not supported yet", r.name_of(inst)),
            ));
        };
        let mut frames = frames;
        align_end_frames(&mut frames, &directrix, start, end);
        let sections: Vec<Vec<Ring3>> = frames.iter().map(|f| place_profile(&profile, f)).collect();
        let mut m = loft(&sections, closed);
        if closed {
            m.orient_outward();
        }
        Ok(m)
    }

    /// A loft between two profiles with the same topology over frames
    /// (interpolating between them); open profiles become surfaces.
    fn loft_profiles(
        &self,
        inst: &Inst,
        p0: &Profile,
        p1: &Profile,
        frames: &[Transform],
    ) -> Result<Mesh, GeomError> {
        let same = p0.regions.len() == p1.regions.len()
            && p0.regions.iter().zip(&p1.regions).all(|(a, b)| {
                a.outer.len() == b.outer.len()
                    && a.holes.len() == b.holes.len()
                    && a.holes
                        .iter()
                        .zip(&b.holes)
                        .all(|(x, y)| x.len() == y.len())
            });
        if !same {
            return Err(GeomError::at(
                inst.id,
                "the start and end profiles differ in shape",
            ));
        }
        let n = frames.len().saturating_sub(1).max(1) as f64;
        let mut sections = Vec::with_capacity(frames.len());
        for (i, f) in frames.iter().enumerate() {
            let s = i as f64 / n;
            let mut p = p0.clone();
            if p0 != p1 {
                for (ra, rb) in p.regions.iter_mut().zip(&p1.regions) {
                    for (a, b) in ra.outer.iter_mut().zip(&rb.outer) {
                        *a = a.lerp(*b, s);
                    }
                    for (ha, hb) in ra.holes.iter_mut().zip(&rb.holes) {
                        for (a, b) in ha.iter_mut().zip(hb) {
                            *a = a.lerp(*b, s);
                        }
                    }
                }
            }
            sections.push(place_profile(&p, f));
        }
        let mut m = loft(&sections, true);
        // Open profiles: the swept curves as surfaces.
        for line in &p0.open {
            let rings: Vec<Vec<Vec3>> = frames
                .iter()
                .map(|f| line.iter().map(|q| f.point(q.to3(0.0))).collect())
                .collect();
            for w in rings.windows(2) {
                for j in 0..w[0].len().saturating_sub(1) {
                    m.add_polygon(&[w[0][j], w[0][j + 1], w[1][j + 1], w[1][j]], &[]);
                }
            }
        }
        Ok(m)
    }

    /// The internal parameters between which a solid is swept along its
    /// directrix (`StartParam`, `EndParam`, else the whole curve).
    fn sweep_range(&self, inst: &Inst, directrix: &crate::curve::Curve) -> (f64, f64) {
        let r = &self.r;
        let (a, b) = directrix.range();
        let param = |name| {
            r.opt_f64(inst, name)
                .map(|s| directrix.from_file_param(s, self.units.angle))
        };
        let (mut start, mut end) = (
            param("StartParam").unwrap_or(a),
            param("EndParam").unwrap_or(b),
        );
        // Exporters write 0 and 1 for the whole of a polyline or composite
        // curve of several segments (ISO would give its first segment).
        let segments = match directrix {
            crate::curve::Curve::Polyline(p) => p.len().saturating_sub(1),
            crate::curve::Curve::Composite(s) => s.len(),
            _ => 1,
        };
        if segments > 1
            && r.opt_f64(inst, "StartParam") == Some(0.0)
            && r.opt_f64(inst, "EndParam") == Some(1.0)
        {
            (start, end) = (a, b);
        }
        // On a trimmed directrix, parameters outside its trimmed range were
        // meant from the start of the trim (as some exporters write them).
        if let crate::curve::Curve::Trimmed { t1, t2, .. } = directrix {
            let (lo, hi) = (t1.min(*t2) - 1e-9, t1.max(*t2) + 1e-9);
            let inside = |t: f64| (lo..=hi).contains(&t);
            if !inside(start) || !inside(end) {
                let dir = if t2 >= t1 { 1.0 } else { -1.0 };
                let (s0, e0) = (
                    r.opt_f64(inst, "StartParam")
                        .map(|s| directrix.from_file_param(s, self.units.angle)),
                    r.opt_f64(inst, "EndParam")
                        .map(|s| directrix.from_file_param(s, self.units.angle)),
                );
                if let (Some(s0), Some(e0)) = (s0, e0)
                    && inside(t1 + dir * s0)
                    && inside(t1 + dir * e0)
                {
                    start = t1 + dir * s0;
                    end = t1 + dir * e0;
                } else {
                    (start, end) = (a, b);
                }
            }
        }
        (start, end)
    }

    fn swept_disk(&self, inst: &Inst) -> Result<Mesh, GeomError> {
        let r = &self.r;
        let directrix = self.curve(&*r.need_inst(inst, "Directrix")?)?;
        let radius = r.need_f64(inst, "Radius")? * self.units.length;
        let inner = r
            .opt_f64(inst, "InnerRadius")
            .map(|v| v * self.units.length)
            .filter(|v| *v > 0.0 && *v < radius);
        if radius <= 0.0 {
            return Err(GeomError::at(inst.id, "the radius is not positive"));
        }
        let (start, end) = self.sweep_range(inst, &directrix);
        let mut pts = directrix.points_between(start, end, &self.tol());
        if pts.len() < 2 {
            return Err(GeomError::at(inst.id, "the directrix is too short"));
        }
        let tol = self.tol();
        // IfcSweptDiskSolidPolygonal: corners rounded with FilletRadius.
        if r.has_attr(inst, "FilletRadius")
            && let Some(f) = r
                .opt_f64(inst, "FilletRadius")
                .map(|v| v * self.units.length)
            && f > 0.0
        {
            pts = fillet(&pts, f, &tol);
        }
        let n = tol.arc_segments(radius, TAU).clamp(8, 64);
        let circle = |rad: f64| -> Vec<crate::math::Vec2> {
            (0..n)
                .map(|i| {
                    let t = TAU * i as f64 / n as f64;
                    crate::math::v2(rad * t.cos(), rad * t.sin())
                })
                .collect()
        };
        let mut region = crate::profile::Region {
            outer: circle(radius),
            holes: inner.map(|i| vec![circle(i)]).unwrap_or_default(),
        };
        region.normalize();
        let profile = Profile {
            regions: vec![region],
            open: vec![],
        };
        let mut frames = sweep_frames(&pts, transported(None));
        align_end_frames(&mut frames, &directrix, start, end);
        let sections: Vec<Vec<Ring3>> = frames.iter().map(|f| place_profile(&profile, f)).collect();
        let mut m = loft(&sections, true);
        m.orient_outward();
        Ok(m)
    }

    /// The faces of a shell (closed, open or a connected face set).
    pub(crate) fn shell(&self, inst: &Inst) -> Result<Mesh, GeomError> {
        let r = &self.r;
        let faces = r.insts(inst, "CfsFaces")?;
        // Faces on one plane instance, grouped (sorted: no hashing of
        // file-chosen keys needed).
        let mut on_plane: Vec<(u64, usize)> = Vec::new();
        for (k, f) in faces.iter().enumerate() {
            if r.is(f, "IfcFaceSurface")
                && let Ok(Some(s)) = r.attr_inst(f, "FaceSurface")
                && r.is(&s, "IfcPlane")
            {
                on_plane.push((s.id, k));
            }
        }
        on_plane.sort_unstable();
        let mut merged = vec![false; faces.len()];
        let mut regions = Vec::new();
        for group in on_plane.chunk_by(|a, b| a.0 == b.0) {
            if group.len() < 2 {
                continue;
            }
            let mut loops: Vec<(usize, Vec<Vec3>)> = Vec::new();
            for &(_, k) in group {
                for b in r.insts(&faces[k], "Bounds")? {
                    let pts = self.bound_loop(&b)?;
                    if pts.len() >= 3 {
                        loops.push((k, pts));
                    }
                }
            }
            if let Some(polys) = overlapping_faces(&loops) {
                for &(_, k) in group {
                    merged[k] = true;
                }
                regions.push(polys);
            }
        }
        let mut m = Mesh::default();
        // In a closed shell, a face written twice (once whole, once in
        // pieces, or the same twice) is kept once: a face each of whose
        // sides another face also runs the same way, with too few running
        // it back, goes.
        let mut spans = Vec::new();
        for (k, f) in faces.iter().enumerate() {
            if !merged[k] {
                let t0 = m.triangles.len();
                self.face(f, &mut m)?;
                spans.push((t0, m.triangles.len()));
            }
        }
        if r.is(inst, "IfcClosedShell") {
            note(
                RepairKind::DuplicateFacesDropped,
                drop_faces_written_twice(&mut m, &spans),
            );
        }
        // Each merged face takes the orientation its edges have with the
        // faces around it.
        for polys in regions {
            let mut fm = Mesh::default();
            for (outer, holes) in &polys {
                fm.add_polygon(outer, holes);
            }
            if fm.triangles.is_empty() {
                continue;
            }
            if against_neighbours(&m, &fm) {
                fm.flip();
            }
            m.append(&fm);
        }
        Ok(m)
    }

    /// The loop of a face bound, in its orientation.
    pub(crate) fn bound_loop(&self, bound: &Inst) -> Result<Vec<Vec3>, GeomError> {
        let r = &self.r;
        let lp = r.need_inst(bound, "Bound")?;
        let mut pts = if r.is(&lp, "IfcPolyLoop") {
            r.insts(&lp, "Polygon")?
                .iter()
                .map(|p| self.point(p))
                .collect::<Result<Vec<_>, _>>()?
        } else if r.is(&lp, "IfcEdgeLoop") {
            self.edge_loop(&lp)?
        } else if r.is(&lp, "IfcVertexLoop") {
            vec![]
        } else {
            return Err(GeomError::at(
                lp.id,
                format!("{} is not a supported loop", r.name_of(&lp)),
            ));
        };
        if boolean(r.attr(bound, "Orientation")) == Some(false) {
            pts.reverse();
        }
        pts.dedup_by(|a, b| (*a - *b).length() < 1e-12);
        while pts.len() > 1 && (pts[0] - pts[pts.len() - 1]).length() < 1e-12 {
            pts.pop();
        }
        Ok(pts)
    }

    /// The points of an edge loop (edge curves sampled).
    pub(crate) fn edge_loop(&self, lp: &Inst) -> Result<Vec<Vec3>, GeomError> {
        let r = &self.r;
        let mut out: Vec<Vec3> = Vec::new();
        for oe in r.insts(lp, "EdgeList")? {
            let forward = boolean(r.attr(&oe, "Orientation")).unwrap_or(true);
            let edge = if r.is(&oe, "IfcOrientedEdge") {
                r.need_inst(&oe, "EdgeElement")?
            } else {
                oe.clone()
            };
            let mut pts = self.edge_points(&edge)?;
            if !forward {
                pts.reverse();
            }
            for p in pts {
                if out.last().is_none_or(|q| (*q - p).length() > 1e-12) {
                    out.push(p);
                }
            }
        }
        Ok(out)
    }

    /// The points of an edge from its start to its end vertex.
    pub(crate) fn edge_points(&self, edge: &Inst) -> Result<Vec<Vec3>, GeomError> {
        let r = &self.r;
        let vertex = |name: &str| -> Result<Vec3, GeomError> {
            let v = r.need_inst(edge, name)?;
            self.point(&*r.need_inst(&v, "VertexGeometry")?)
        };
        let (s, e) = (vertex("EdgeStart")?, vertex("EdgeEnd")?);
        if r.is(edge, "IfcEdgeCurve") {
            let geom = r.need_inst(edge, "EdgeGeometry")?;
            let same = boolean(r.attr(edge, "SameSense")).unwrap_or(true);
            if let Ok(c) = self.curve(&geom) {
                let (mut a, mut b) = (c.parameter_of(s), c.parameter_of(e));
                let closed = (s - e).length() < 1e-9;
                if closed
                    && !matches!(
                        c,
                        crate::curve::Curve::Circle { .. } | crate::curve::Curve::Ellipse { .. }
                    )
                {
                    // An edge from a vertex back to itself: the whole curve.
                    (a, b) = c.range();
                    if !same {
                        std::mem::swap(&mut a, &mut b);
                    }
                }
                if matches!(
                    c,
                    crate::curve::Curve::Circle { .. } | crate::curve::Curve::Ellipse { .. }
                ) {
                    // Periodic: go round in the sense of the edge.
                    if same {
                        while b <= a + 1e-9 {
                            b += TAU;
                        }
                    } else {
                        while a <= b + 1e-9 {
                            a += TAU;
                        }
                    }
                }
                let mut pts = c.points_between(a, b, &self.tol());
                if pts.len() >= 2 {
                    if !closed {
                        pts[0] = s;
                        let last = pts.len() - 1;
                        pts[last] = e;
                    }
                    return Ok(pts);
                }
            }
        } else if r.is(edge, "IfcSubedge") {
            // The part of its parent edge between its own vertices (the
            // first parent that is not itself a subedge).
            let mut parent = r.need_inst(edge, "ParentEdge")?;
            for _ in 0..64 {
                if !r.is(&parent, "IfcSubedge") {
                    break;
                }
                parent = r.need_inst(&parent, "ParentEdge")?;
            }
            if r.is(&parent, "IfcSubedge") {
                return Err(GeomError::at(edge.id, "subedges are nested too deeply"));
            }
            let line = crate::curve::Curve::Polyline(self.edge_points(&parent)?);
            let (a, b) = (line.parameter_of(s), line.parameter_of(e));
            let mut pts = line.points_between(a, b, &self.tol());
            if pts.len() >= 2 {
                pts[0] = s;
                let last = pts.len() - 1;
                pts[last] = e;
                return Ok(pts);
            }
        }
        Ok(vec![s, e])
    }

    /// Appends a planar (or nearly planar) face.
    pub(crate) fn face(&self, face: &Inst, m: &mut Mesh) -> Result<(), GeomError> {
        let r = &self.r;
        if r.is(face, "IfcFaceSurface") {
            return self.advanced_face(face, m);
        }
        let bounds = r.insts(face, "Bounds")?;
        let mut outer = None;
        let mut holes = Vec::new();
        let mut more_outers = Vec::new();
        for b in &bounds {
            let pts = self.bound_loop(b)?;
            if pts.len() < 3 {
                continue;
            }
            if r.is(b, "IfcFaceOuterBound") {
                if outer.is_none() {
                    outer = Some(pts);
                } else {
                    more_outers.push(pts);
                }
            } else {
                holes.push(pts);
            }
        }
        // Several outer bounds (not valid, but written): each is a face
        // of its own, with the holes inside it.
        if let Some(first) = outer.as_ref().filter(|_| !more_outers.is_empty()) {
            let mut outers = vec![first.clone()];
            outers.append(&mut more_outers);
            let mut of: Vec<Vec<Vec<Vec3>>> = vec![Vec::new(); outers.len()];
            for h in holes {
                if let Some(k) = outers
                    .iter()
                    .position(|o| crate::mesh::inside_loop(o, h[0]))
                {
                    of[k].push(h);
                }
            }
            for (o, hs) in outers.iter().zip(&of) {
                m.add_polygon(o, hs);
            }
            return Ok(());
        }
        let outer = match outer {
            Some(o) => o,
            None => {
                // No outer bound marked: the largest loop.
                if holes.is_empty() {
                    return Ok(());
                }
                let k = (0..holes.len())
                    .max_by(|&a, &b| {
                        crate::mesh::newell(&holes[a])
                            .length()
                            .total_cmp(&crate::mesh::newell(&holes[b]).length())
                    })
                    .unwrap_or(0);
                holes.remove(k)
            }
        };
        match self.face_uv(face, &outer) {
            Some((uv, texture)) => {
                // The holes take the coordinates of their nearest corner.
                let mut all = uv.clone();
                for h in holes.iter().filter(|h| h.len() >= 3) {
                    all.extend(h.iter().map(|p| {
                        (0..outer.len())
                            .min_by(|&a, &b| {
                                (outer[a] - *p)
                                    .length()
                                    .total_cmp(&(outer[b] - *p).length())
                            })
                            .map_or_else(Default::default, |k| uv[k])
                    }));
                }
                m.add_polygon_uv(&outer, &holes, &all);
                if texture.is_some() {
                    self.face_texture.set(texture);
                }
            }
            None => {
                m.add_polygon(&outer, &holes);
            }
        }
        Ok(())
    }

    pub(crate) fn face_set_points(&self, inst: &Inst) -> Result<Vec<Vec3>, GeomError> {
        let r = &self.r;
        let coords = self.point_list(&*r.need_inst(inst, "Coordinates")?)?;
        // IFC4X1+: PnIndex maps indices to coordinates.
        if r.has_attr(inst, "PnIndex") {
            let pn: Vec<usize> = list(r.attr(inst, "PnIndex"))
                .iter()
                .filter_map(number)
                .map(|v| v as usize)
                .collect();
            if !pn.is_empty() {
                return pn
                    .iter()
                    .map(|&i| {
                        coords.get(i.wrapping_sub(1)).copied().ok_or_else(|| {
                            GeomError::at(
                                inst.id,
                                format!("PnIndex {i} is outside the coordinates"),
                            )
                        })
                    })
                    .collect();
            }
        }
        Ok(coords)
    }

    /// A face set whose faces have their own colours: a piece per colour
    /// (faces without one take the item's).
    fn coloured_face_set(
        &self,
        inst: &Inst,
        faces: &[Option<Color>],
        item: Option<Color>,
    ) -> Result<Vec<Piece>, GeomError> {
        let r = &self.r;
        let mut groups: Vec<(Option<Color>, Mesh)> = Vec::new();
        let mut group = |c: Option<Color>| -> usize {
            groups.iter().position(|(g, _)| *g == c).unwrap_or_else(|| {
                groups.push((c, Mesh::default()));
                groups.len() - 1
            })
        };
        let mut at = Vec::new();
        if r.is(inst, "IfcPolygonalFaceSet") {
            let all = self.polygonal_face_set_faces(inst)?;
            for (i, (outer, holes)) in all.iter().enumerate() {
                let g = group(faces.get(i).copied().flatten().or(item));
                at.push((g, outer.clone(), holes.clone()));
            }
            for (g, outer, holes) in at {
                groups[g].1.add_polygon(&outer, &holes);
            }
        } else {
            let all = self.triangulated_face_set(inst)?;
            let mut idx = Vec::new();
            for (i, t) in all.triangles.iter().enumerate() {
                idx.push((group(faces.get(i).copied().flatten().or(item)), *t));
            }
            for (_, m) in &mut groups {
                m.positions = all.positions.clone();
            }
            for (g, t) in idx {
                groups[g].1.triangles.push(t);
            }
            for (_, m) in &mut groups {
                m.compact();
            }
        }
        Ok(groups
            .into_iter()
            .filter(|(_, m)| !m.is_empty())
            .map(|(color, mesh)| Piece {
                mesh,
                color,
                texture: None,
                item: inst.id,
            })
            .collect())
    }

    fn triangulated_face_set(&self, inst: &Inst) -> Result<Mesh, GeomError> {
        let r = &self.r;
        let positions = self.face_set_points(inst)?;
        let n = positions.len();
        let mut m = Mesh {
            positions,
            ..Mesh::default()
        };
        for t in list(r.attr(inst, "CoordIndex")) {
            let idx: Vec<usize> = list(t)
                .iter()
                .filter_map(number)
                .map(|v| v as usize)
                .collect();
            if idx.len() != 3 || idx.iter().any(|&i| i == 0 || i > n) {
                return Err(GeomError::at(
                    inst.id,
                    "a triangle index is outside the coordinates",
                ));
            }
            m.triangles
                .push([idx[0] as u32 - 1, idx[1] as u32 - 1, idx[2] as u32 - 1]);
        }
        Ok(m)
    }

    /// The faces of a polygonal face set: outer bound and holes.
    #[allow(clippy::type_complexity)]
    fn polygonal_face_set_faces(
        &self,
        inst: &Inst,
    ) -> Result<Vec<(Vec<Vec3>, Vec<Vec<Vec3>>)>, GeomError> {
        let r = &self.r;
        let positions = self.face_set_points(inst)?;
        let pick = |v: &ifcforge_model::Value| -> Result<Vec<Vec3>, GeomError> {
            list(v)
                .iter()
                .filter_map(number)
                .map(|i| {
                    positions
                        .get((i as usize).wrapping_sub(1))
                        .copied()
                        .ok_or_else(|| {
                            GeomError::at(inst.id, "a face index is outside the coordinates")
                        })
                })
                .collect()
        };
        let mut out = Vec::new();
        for f in r.insts(inst, "Faces")? {
            let outer = pick(r.attr(&f, "CoordIndex"))?;
            let mut holes = Vec::new();
            if r.has_attr(&f, "InnerCoordIndices") {
                for h in list(r.attr(&f, "InnerCoordIndices")) {
                    holes.push(pick(h)?);
                }
            }
            out.push((outer, holes));
        }
        Ok(out)
    }

    fn polygonal_face_set(&self, inst: &Inst) -> Result<Mesh, GeomError> {
        let mut m = Mesh::default();
        for (outer, holes) in self.polygonal_face_set_faces(inst)? {
            m.add_polygon(&outer, &holes);
        }
        Ok(m)
    }

    fn primitive(&self, inst: &Inst) -> Result<Mesh, GeomError> {
        let r = &self.r;
        let s = self.units.length;
        let len = |name: &str| -> Result<f64, GeomError> {
            let v = r.need_f64(inst, name)? * s;
            if v > 0.0 {
                Ok(v)
            } else {
                Err(GeomError::at(inst.id, format!("{name} is not positive")))
            }
        };
        let tol = self.tol();
        let mut m = Mesh::default();
        if r.is(inst, "IfcBlock") {
            let (x, y, z) = (len("XLength")?, len("YLength")?, len("ZLength")?);
            let base = vec![
                v3(0.0, 0.0, 0.0),
                v3(x, 0.0, 0.0),
                v3(x, y, 0.0),
                v3(0.0, y, 0.0),
            ];
            let top: Vec<Vec3> = base.iter().map(|p| *p + v3(0.0, 0.0, z)).collect();
            m = loft(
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
        } else if r.is(inst, "IfcRectangularPyramid") {
            let (x, y, h) = (len("XLength")?, len("YLength")?, len("Height")?);
            let base = [
                v3(0.0, 0.0, 0.0),
                v3(x, 0.0, 0.0),
                v3(x, y, 0.0),
                v3(0.0, y, 0.0),
            ];
            let apex = v3(x / 2.0, y / 2.0, h);
            m.add_polygon(&[base[3], base[2], base[1], base[0]], &[]);
            for i in 0..4 {
                m.add_polygon(&[base[i], base[(i + 1) % 4], apex], &[]);
            }
        } else if r.is(inst, "IfcRightCircularCylinder") {
            let (h, rad) = (len("Height")?, len("Radius")?);
            let n = tol.arc_segments(rad, TAU).max(8);
            let ring = |z: f64| -> Vec<Vec3> {
                (0..n)
                    .map(|i| {
                        let t = TAU * i as f64 / n as f64;
                        v3(rad * t.cos(), rad * t.sin(), z)
                    })
                    .collect()
            };
            m = loft(
                &[
                    vec![Ring3 {
                        outer: ring(0.0),
                        holes: vec![],
                    }],
                    vec![Ring3 {
                        outer: ring(h),
                        holes: vec![],
                    }],
                ],
                true,
            );
        } else if r.is(inst, "IfcRightCircularCone") {
            let (h, rad) = (len("Height")?, len("BottomRadius")?);
            let n = tol.arc_segments(rad, TAU).max(8);
            let base: Vec<Vec3> = (0..n)
                .map(|i| {
                    let t = TAU * i as f64 / n as f64;
                    v3(rad * t.cos(), rad * t.sin(), 0.0)
                })
                .collect();
            let apex = v3(0.0, 0.0, h);
            let rev: Vec<Vec3> = base.iter().rev().copied().collect();
            m.add_polygon(&rev, &[]);
            for i in 0..n {
                m.add_polygon(&[base[i], base[(i + 1) % n], apex], &[]);
            }
        } else if r.is(inst, "IfcSphere") {
            let rad = len("Radius")?;
            let n = tol.arc_segments(rad, TAU).max(8);
            let rings = (n / 2).max(4);
            // The poles and the seam each one point, so the shell closes.
            let at = |i: usize, j: usize| {
                if i == 0 || i == rings {
                    return v3(0.0, 0.0, if i == 0 { -rad } else { rad });
                }
                let phi =
                    std::f64::consts::PI * i as f64 / rings as f64 - std::f64::consts::FRAC_PI_2;
                let th = TAU * (j % n) as f64 / n as f64;
                v3(
                    rad * phi.cos() * th.cos(),
                    rad * phi.cos() * th.sin(),
                    rad * phi.sin(),
                )
            };
            for i in 0..rings {
                for j in 0..n {
                    let (a, b, c, d) = (at(i, j), at(i, j + 1), at(i + 1, j + 1), at(i + 1, j));
                    if i == 0 {
                        m.add_polygon(&[a, c, d], &[]);
                    } else if i == rings - 1 {
                        m.add_polygon(&[a, b, d], &[]);
                    } else {
                        m.add_polygon(&[a, b, c, d], &[]);
                    }
                }
            }
        } else {
            return Err(GeomError::at(
                inst.id,
                format!("{} is not supported yet", r.name_of(inst)),
            ));
        }
        m.orient_outward();
        Ok(m)
    }
}

/// An outer loop with its holes.
type Region3 = (Vec<Vec3>, Vec<Vec<Vec3>>);

/// Loops of faces on one plane (with the face each comes from) that
/// overlap: a face with holes written as several faces, one bounded by
/// the hole and one by the outer boundary (as Revit does). Returns the
/// regions they make together, each an outer loop with its holes
/// (nesting: a loop inside an odd number of others is a hole), or `None`
/// when no face lies inside another.
fn overlapping_faces(loops: &[(usize, Vec<Vec3>)]) -> Option<Vec<Region3>> {
    // Most corners of `a` inside `b`: `a` lies within `b` (corners on
    // shared edges count either way).
    // Only loops in one plane: a surface instance is sometimes shared
    // by faces that do not lie on it.
    let flat = |a: &[Vec3], b: &[Vec3]| {
        let Some(n) = crate::mesh::newell(b).normalized() else {
            return false;
        };
        let (mut lo, mut hi) = (b[0], b[0]);
        for p in b {
            lo = v3(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
            hi = v3(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
        }
        let tol = ((hi - lo).length() * 1e-6).max(1e-7);
        a.iter().all(|p| n.dot(*p - b[0]).abs() <= tol)
    };
    let within = |a: &[Vec3], b: &[Vec3]| {
        if !flat(a, b) {
            return false;
        }
        let n = a
            .iter()
            .filter(|p| crate::mesh::inside_loop(b, **p))
            .count();
        2 * n > a.len()
    };
    let n = loops.len();
    if n > 256 {
        return None;
    }
    let mut inside: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut overlap = false;
    for i in 0..n {
        for j in 0..n {
            if i != j && within(&loops[i].1, &loops[j].1) {
                inside[i].push(j);
                overlap |= loops[i].0 != loops[j].0;
            }
        }
    }
    if !overlap {
        return None;
    }
    let depth: Vec<usize> = inside.iter().map(Vec::len).collect();
    let mut out: Vec<Region3> = Vec::new();
    let mut slot = vec![usize::MAX; n];
    for i in 0..n {
        if depth[i] % 2 == 0 {
            slot[i] = out.len();
            out.push((loops[i].1.clone(), Vec::new()));
        }
    }
    for i in 0..n {
        if depth[i] % 2 == 1
            && let Some(&p) = inside[i].iter().find(|&&j| depth[j] + 1 == depth[i])
            && slot[p] != usize::MAX
        {
            let mut h = loops[i].1.clone();
            // Holes turn against their outer loop.
            let (no, nh) = (
                crate::mesh::newell(&out[slot[p]].0),
                crate::mesh::newell(&h),
            );
            if no.dot(nh) > 0.0 {
                h.reverse();
            }
            out[slot[p]].1.push(h);
        }
    }
    for (o, _) in &mut out {
        // Outer loops all turn one way.
        let n0 = crate::mesh::newell(&loops[0].1);
        if crate::mesh::newell(o).dot(n0) < 0.0 {
            o.reverse();
        }
    }
    Some(out)
}

/// Whether the edges of `face` run the same way as those of `m` they
/// meet (so the face is turned against its neighbours).
fn against_neighbours(m: &Mesh, face: &Mesh) -> bool {
    let key = |p: Vec3| [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
    let mut edges: Vec<([u64; 3], [u64; 3])> = m
        .triangles
        .iter()
        .flat_map(|t| {
            (0..3).map(move |k| {
                (
                    key(m.positions[t[k] as usize]),
                    key(m.positions[t[(k + 1) % 3] as usize]),
                )
            })
        })
        .collect();
    edges.sort_unstable();
    let has = |e: &([u64; 3], [u64; 3])| edges.binary_search(e).is_ok();
    let (mut same, mut opposite) = (0usize, 0usize);
    for t in &face.triangles {
        for k in 0..3 {
            let a = key(face.positions[t[k] as usize]);
            let b = key(face.positions[t[(k + 1) % 3] as usize]);
            if has(&(a, b)) {
                same += 1;
            } else if has(&(b, a)) {
                opposite += 1;
            }
        }
    }
    same > opposite
}

/// Removes the faces (`spans` of triangles of `m`) written twice: every
/// side of such a face is run the same way by another face and run back
/// by fewer, so that without it the sides balance. Gives how many went.
fn drop_faces_written_twice(m: &mut Mesh, spans: &[(usize, usize)]) -> usize {
    if spans.len() < 2 {
        return 0;
    }
    let key = |v: u32| {
        let p = m.positions[v as usize];
        [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()]
    };
    type Edge = ([u64; 3], [u64; 3]);
    // The sides of a face: its triangles' edges not run back inside it.
    let sides = |t0: usize, t1: usize| -> Vec<Edge> {
        let mut e: Vec<Edge> = Vec::new();
        for t in &m.triangles[t0..t1] {
            for k in 0..3 {
                let (a, b) = (key(t[k]), key(t[(k + 1) % 3]));
                if a != b {
                    e.push((a, b));
                }
            }
        }
        e.sort_unstable();
        e.iter()
            .filter(|&&(a, b)| e.binary_search(&(b, a)).is_err())
            .copied()
            .collect()
    };
    let mut all: Vec<Edge> = Vec::new();
    for t in &m.triangles {
        for k in 0..3 {
            let (a, b) = (key(t[k]), key(t[(k + 1) % 3]));
            if a != b {
                all.push((a, b));
            }
        }
    }
    all.sort_unstable();
    let count = |all: &[Edge], e: Edge| {
        let i = all.partition_point(|x| *x < e);
        all[i..].iter().take_while(|x| **x == e).count()
    };
    let mut gone = vec![false; m.triangles.len()];
    let mut dropped = 0;
    for &(t0, t1) in spans {
        if t1 == t0 {
            continue;
        }
        let sd = sides(t0, t1);
        if sd.is_empty() {
            continue;
        }
        let twice = sd.iter().all(|&(a, b)| {
            let (f, r) = (count(&all, (a, b)), count(&all, (b, a)));
            f >= 2 && f > r
        });
        if twice {
            gone[t0..t1].iter_mut().for_each(|g| *g = true);
            dropped += 1;
            // Its edges no longer count.
            for t in &m.triangles[t0..t1] {
                for k in 0..3 {
                    let (a, b) = (key(t[k]), key(t[(k + 1) % 3]));
                    if a != b
                        && let Ok(i) = all.binary_search(&(a, b))
                    {
                        all.remove(i);
                    }
                }
            }
        }
    }
    if dropped > 0 {
        let mut k = 0;
        m.triangles.retain(|_| {
            k += 1;
            !gone[k - 1]
        });
    }
    dropped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::v2;
    use crate::profile::Region;

    #[test]
    fn a_face_written_twice_is_kept_once() {
        // A unit cube whose top face is written twice: once whole and once
        // as two triangles split the other way.
        let mut m = Mesh::default();
        let mut spans = Vec::new();
        let faces: [&[[f64; 3]]; 8] = [
            &[[0., 0., 0.], [0., 1., 0.], [1., 1., 0.], [1., 0., 0.]],
            &[[0., 0., 1.], [1., 0., 1.], [1., 1., 1.], [0., 1., 1.]],
            &[[0., 0., 1.], [1., 0., 1.], [0., 1., 1.]],
            &[[1., 0., 1.], [1., 1., 1.], [0., 1., 1.]],
            &[[0., 0., 0.], [1., 0., 0.], [1., 0., 1.], [0., 0., 1.]],
            &[[0., 1., 0.], [0., 1., 1.], [1., 1., 1.], [1., 1., 0.]],
            &[[0., 0., 0.], [0., 0., 1.], [0., 1., 1.], [0., 1., 0.]],
            &[[1., 0., 0.], [1., 1., 0.], [1., 1., 1.], [1., 0., 1.]],
        ];
        for f in faces {
            let t0 = m.triangles.len();
            let pts: Vec<Vec3> = f.iter().map(|p| v3(p[0], p[1], p[2])).collect();
            m.add_polygon(&pts, &[]);
            spans.push((t0, m.triangles.len()));
        }
        assert!(m.open_edge_count() > 0);
        drop_faces_written_twice(&mut m, &spans);
        assert_eq!(m.open_edge_count(), 0);
        assert!((m.volume() - 1.0).abs() < 1e-12);
        assert!((m.area() - 6.0).abs() < 1e-12);
    }

    #[test]
    fn a_profile_running_back_over_itself_leaves_no_sheet() {
        // A hollow box on a plate, written as one outline (D32-600-25 of
        // 1015): the foot of the right web runs back over the plate's top
        // edge for 5.2 mm. Swept 1 mm.
        let pts = [
            (-206.153846150584, 148.0),
            (-295.0, -160.0),
            (430.0, -160.0),
            (430.0, -185.0),
            (-430.0, -185.0),
            (-430.0, -160.0),
            (-300.203868892379, -160.0),
            (-209.804117952663, 153.385803256511),
            (-205.0, 160.0),
            (205.0, 160.0),
            (209.804117952663, 153.385803256511),
            (300.203868900426, -160.0),
            (295.0, -160.0),
            (206.153846158631, 148.0),
        ];
        let ring = |z: f64| Ring3 {
            outer: pts.iter().map(|&(x, y)| v3(x, y, z) * 1e-3).collect(),
            holes: vec![],
        };
        let sections = [vec![ring(0.0)], vec![ring(1.0)]];
        let written = loft_as_written(&sections, true);
        let m = loft(&sections, true);
        assert_eq!(m.open_edge_count(), 0);
        let seam = (300.203868900426 - 295.0) * 1e-3;
        assert!(
            (written.area() - m.area() - 2.0 * seam * 1e-3).abs() < 1e-12,
            "{} {}",
            written.area(),
            m.area()
        );
        assert!((written.volume().abs() - m.volume().abs()).abs() < 1e-12);
    }

    #[test]
    fn extruded_square_is_a_closed_box() {
        let mut region = Region {
            outer: vec![v2(0.0, 0.0), v2(2.0, 0.0), v2(2.0, 1.0), v2(0.0, 1.0)],
            holes: vec![vec![
                v2(0.5, 0.25),
                v2(1.0, 0.25),
                v2(1.0, 0.75),
                v2(0.5, 0.75),
            ]],
        };
        region.normalize();
        let p = Profile {
            regions: vec![region],
            open: vec![],
        };
        let s0 = place_profile(&p, &Transform::IDENTITY);
        let s1 = place_profile(&p, &Transform::translation(v3(0.0, 0.0, 3.0)));
        let mut m = loft(&[s0, s1], true);
        m.orient_outward();
        assert!(
            (m.volume() - (2.0 - 0.25) * 3.0).abs() < 1e-9,
            "{}",
            m.volume()
        );
    }

    #[test]
    fn mitred_sweep_keeps_the_section() {
        // An L-shaped directrix: the section at the corner is stretched by √2.
        let pts = [v3(0.0, 0.0, 0.0), v3(10.0, 0.0, 0.0), v3(10.0, 10.0, 0.0)];
        let f = sweep_frames(&pts, transported(Some(Vec3::Y)));
        assert!(
            (f[1].x.length() - 2f64.sqrt()).abs() < 1e-9
                || (f[1].y.length() - 2f64.sqrt()).abs() < 1e-9
        );
        assert!((f[0].x.length() - 1.0).abs() < 1e-12);
    }
}
