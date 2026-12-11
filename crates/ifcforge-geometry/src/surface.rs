// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Surfaces (planes, cylinders, cones, spheres, tori, B-spline surfaces,
//! surfaces of linear extrusion and of revolution) and the advanced
//! boundary representations whose faces lie on them.
//!
//! A curved face is meshed in the parameter space of its surface: its
//! bounds are mapped to (u, v), cut by a grid fine enough for the chord
//! tolerance, every cell triangulated, then lifted back onto the surface.

use std::f64::consts::{PI, TAU};

use crate::access::{Inst, list, number};
use crate::curve::{BSpline, Curve, uniform_knots};
use crate::math::{Transform, Vec2, Vec3, v2, v3};
use crate::mesh::Mesh;

use crate::{Engine, GeomError};

/// A rational B-spline surface (control points by u, then v).
#[derive(Debug, Clone)]
pub struct BSplineSurface {
    pub u_degree: usize,
    pub v_degree: usize,
    pub points: Vec<Vec<Vec3>>,
    pub weights: Option<Vec<Vec<f64>>>,
    pub u_knots: Vec<f64>,
    pub v_knots: Vec<f64>,
    /// Whether the surface closes on itself along u and along v (set by
    /// [`BSplineSurface::find_closed`]); parameters then wrap round.
    pub closed: (bool, bool),
}

impl BSplineSurface {
    /// Finds whether the surface closes along u and v: its first and last
    /// rows of control points coincide, or the first `degree` rows repeat
    /// as the last ones (a periodic surface).
    pub fn find_closed(&mut self) {
        let same = |a: Vec3, b: Vec3| (a - b).length() <= 1e-7 * (1.0 + a.length());
        let nu = self.points.len();
        let nv = self.points.first().map_or(0, |r| r.len());
        if nu < 2 || nv < 2 || self.points.iter().any(|r| r.len() != nv) {
            return;
        }
        let rows = |i: usize, k: usize| (0..nv).all(|j| same(self.points[i][j], self.points[k][j]));
        let cols = |i: usize, k: usize| (0..nu).all(|j| same(self.points[j][i], self.points[j][k]));
        let pu = self.u_degree;
        let pv = self.v_degree;
        let u = rows(0, nu - 1) || (pu > 0 && nu > pu && (0..pu).all(|k| rows(k, nu - pu + k)));
        let v = cols(0, nv - 1) || (pv > 0 && nv > pv && (0..pv).all(|k| cols(k, nv - pv + k)));
        self.closed = (u, v);
    }

    fn wrap(t: f64, (a, b): (f64, f64), closed: bool) -> f64 {
        let p = b - a;
        if closed && p > 0.0 && !(a..=b).contains(&t) {
            a + (t - a).rem_euclid(p)
        } else {
            t
        }
    }

    pub fn eval(&self, u: f64, v: f64) -> Vec3 {
        let (ru, rv) = self.range();
        let u = Self::wrap(u, ru, self.closed.0);
        let v = Self::wrap(v, rv, self.closed.1);
        // Each row (fixed u index) along v, then the column along u.
        let col: Vec<(Vec3, f64)> = self
            .points
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let w = self.weights.as_ref().map(|w| w[i].clone());
                let b = BSpline {
                    degree: self.v_degree,
                    points: row
                        .iter()
                        .enumerate()
                        .map(|(j, p)| *p * w.as_ref().map_or(1.0, |w| w[j]))
                        .collect(),
                    weights: None,
                    knots: self.v_knots.clone(),
                };
                let wsum = w.map_or(1.0, |w| {
                    BSpline {
                        degree: self.v_degree,
                        points: w.iter().map(|x| v3(*x, 0.0, 0.0)).collect(),
                        weights: None,
                        knots: self.v_knots.clone(),
                    }
                    .eval(v)
                    .x
                });
                (b.eval(v), wsum)
            })
            .collect();
        let b = BSpline {
            degree: self.u_degree,
            points: col.iter().map(|c| c.0).collect(),
            weights: None,
            knots: self.u_knots.clone(),
        };
        let p = b.eval(u);
        if self.weights.is_some() {
            let w = BSpline {
                degree: self.u_degree,
                points: col.iter().map(|c| v3(c.1, 0.0, 0.0)).collect(),
                weights: None,
                knots: self.u_knots.clone(),
            }
            .eval(u)
            .x;
            if w.abs() > 1e-300 { p / w } else { p }
        } else {
            p
        }
    }

    fn range(&self) -> ((f64, f64), (f64, f64)) {
        let (nu, nv) = (
            self.points.len(),
            self.points.first().map_or(0, |r| r.len()),
        );
        (
            (self.u_knots[self.u_degree], self.u_knots[nu]),
            (self.v_knots[self.v_degree], self.v_knots[nv]),
        )
    }
}

/// A surface with its parameterisation.
#[derive(Debug, Clone)]
pub enum Surface {
    Plane(Transform),
    /// u = angle, v = height.
    Cylinder {
        place: Transform,
        r: f64,
    },
    /// u = angle, v = height; the radius grows by tan(semi_angle).
    Cone {
        place: Transform,
        r: f64,
        tan: f64,
    },
    /// u = longitude, v = latitude.
    Sphere {
        place: Transform,
        r: f64,
    },
    /// u = angle about the axis, v = angle about the tube.
    Torus {
        place: Transform,
        major: f64,
        minor: f64,
    },
    BSpline(Box<BSplineSurface>),
    /// u = curve parameter, v = distance along `dir`.
    Extrusion {
        curve: Box<Curve>,
        dir: Vec3,
    },
    /// u = curve parameter, v = angle about the axis.
    Revolution {
        curve: Box<Curve>,
        axis: Transform,
    },
}

impl Surface {
    pub fn eval(&self, u: f64, v: f64) -> Vec3 {
        match self {
            Surface::Plane(p) => p.point(v3(u, v, 0.0)),
            Surface::Cylinder { place, r } => place.point(v3(r * u.cos(), r * u.sin(), v)),
            Surface::Cone { place, r, tan } => {
                let rv = r + v * tan;
                place.point(v3(rv * u.cos(), rv * u.sin(), v))
            }
            Surface::Sphere { place, r } => place.point(v3(
                r * v.cos() * u.cos(),
                r * v.cos() * u.sin(),
                r * v.sin(),
            )),
            Surface::Torus {
                place,
                major,
                minor,
            } => {
                let d = major + minor * v.cos();
                place.point(v3(d * u.cos(), d * u.sin(), minor * v.sin()))
            }
            Surface::BSpline(b) => b.eval(u, v),
            Surface::Extrusion { curve, dir } => curve.eval(u) + *dir * v,
            Surface::Revolution { curve, axis } => {
                let p = curve.eval(u);
                Transform::translation(axis.t)
                    .then_after(&Transform::rotation(axis.z, v))
                    .then_after(&Transform::translation(-axis.t))
                    .point(p)
            }
        }
    }

    /// The period of u and of v, if periodic.
    fn periods(&self) -> (Option<f64>, Option<f64>) {
        match self {
            Surface::Cylinder { .. } | Surface::Cone { .. } | Surface::Sphere { .. } => {
                (Some(TAU), None)
            }
            Surface::Torus { .. } => (Some(TAU), Some(TAU)),
            Surface::Revolution { .. } => (None, Some(TAU)),
            Surface::BSpline(b) => {
                let ((u0, u1), (v0, v1)) = b.range();
                (b.closed.0.then_some(u1 - u0), b.closed.1.then_some(v1 - v0))
            }
            _ => (None, None),
        }
    }

    /// Parameters of the point of the surface nearest to `p`.
    pub fn invert(&self, p: Vec3) -> Vec2 {
        let local = |t: &Transform| t.inverse().unwrap_or(Transform::IDENTITY).point(p);
        match self {
            Surface::Plane(t) => {
                let q = local(t);
                v2(q.x, q.y)
            }
            Surface::Cylinder { place, .. } | Surface::Cone { place, .. } => {
                let q = local(place);
                v2(q.y.atan2(q.x), q.z)
            }
            Surface::Sphere { place, .. } => {
                let q = local(place);
                v2(q.y.atan2(q.x), q.z.atan2((q.x * q.x + q.y * q.y).sqrt()))
            }
            Surface::Torus { place, major, .. } => {
                let q = local(place);
                let u = q.y.atan2(q.x);
                let d = (q.x * q.x + q.y * q.y).sqrt() - major;
                v2(u, q.z.atan2(d))
            }
            Surface::Revolution { axis, curve } => {
                // The angle about the axis, then the nearest profile point.
                let inv = axis.inverse().unwrap_or(Transform::IDENTITY);
                let q = inv.point(p);
                // The profile's angle, from its point farthest from the
                // axis (its start may lie on the axis, at no angle).
                let (a, b) = curve.range();
                let c0 = (0..=8)
                    .map(|i| inv.point(curve.eval(a + (b - a) * i as f64 / 8.0)))
                    .max_by(|x, y| x.x.hypot(x.y).total_cmp(&y.x.hypot(y.y)))
                    .unwrap_or(Vec3::ZERO);
                let v = q.y.atan2(q.x) - c0.y.atan2(c0.x);
                let back = Transform::translation(axis.t)
                    .then_after(&Transform::rotation(axis.z, -v))
                    .then_after(&Transform::translation(-axis.t))
                    .point(p);
                v2(curve.parameter_of(back), v)
            }
            Surface::Extrusion { curve, dir } => {
                let l2 = dir.length_squared().max(1e-300);
                let v = (p - curve.eval(curve.range().0)).dot(*dir) / l2;
                let u = curve.parameter_of(p - *dir * v);
                let v = (p - curve.eval(u)).dot(*dir) / l2;
                v2(u, v)
            }
            Surface::BSpline(b) => newton(|u, v| b.eval(u, v), b.range(), b.closed, p),
        }
    }
}

/// The parameters of the point of `f` nearest to `p`: a grid search,
/// then Gauss-Newton steps within the domain. A periodic parameter
/// (`closed`, which `f` must wrap) steps across the seam freely and is
/// brought back into the domain at the end: clamped, a point just across
/// the seam from the nearest grid point would land on the seam.
fn newton(
    f: impl Fn(f64, f64) -> Vec3,
    ((u0, u1), (v0, v1)): ((f64, f64), (f64, f64)),
    closed: (bool, bool),
    p: Vec3,
) -> Vec2 {
    let n = 16;
    let mut best = (f64::INFINITY, u0, v0);
    for i in 0..=n {
        for j in 0..=n {
            let u = u0 + (u1 - u0) * i as f64 / n as f64;
            let v = v0 + (v1 - v0) * j as f64 / n as f64;
            let d = (f(u, v) - p).length_squared();
            if d < best.0 {
                best = (d, u, v);
            }
        }
    }
    let (mut u, mut v) = (best.1, best.2);
    let (hu, hv) = (((u1 - u0) * 1e-6).max(1e-12), ((v1 - v0) * 1e-6).max(1e-12));
    for _ in 0..20 {
        let s = f(u, v);
        let su = (f(u + hu, v) - f(u - hu, v)) / (2.0 * hu);
        let sv = (f(u, v + hv) - f(u, v - hv)) / (2.0 * hv);
        let r = p - s;
        let (a, b, c) = (su.dot(su), su.dot(sv), sv.dot(sv));
        let det = a * c - b * b;
        if det.abs() < 1e-300 {
            break;
        }
        let (gu, gv) = (su.dot(r), sv.dot(r));
        let du = (c * gu - b * gv) / det;
        let dv = (a * gv - b * gu) / det;
        u += du;
        v += dv;
        if !closed.0 {
            u = u.clamp(u0.min(u1), u0.max(u1));
        }
        if !closed.1 {
            v = v.clamp(v0.min(v1), v0.max(v1));
        }
        if du.abs() < 1e-12 * (1.0 + u.abs()) && dv.abs() < 1e-12 * (1.0 + v.abs()) {
            break;
        }
    }
    let back = |t: f64, (a, b): (f64, f64)| {
        let w = b - a;
        if w > 0.0 && t.is_finite() {
            a + (t - a).rem_euclid(w)
        } else {
            t
        }
    };
    if closed.0 {
        u = back(u, (u0.min(u1), u0.max(u1)));
    }
    if closed.1 {
        v = back(v, (v0.min(v1), v0.max(v1)));
    }
    v2(u, v)
}

/// Unwraps periodic parameters along a loop so that it is continuous.
fn unwrap(lp: &mut [Vec2], periods: (Option<f64>, Option<f64>)) {
    for i in 1..lp.len() {
        if let Some(t) = periods.0 {
            while lp[i].x - lp[i - 1].x > t / 2.0 {
                lp[i].x -= t;
            }
            while lp[i].x - lp[i - 1].x < -t / 2.0 {
                lp[i].x += t;
            }
        }
        if let Some(t) = periods.1 {
            while lp[i].y - lp[i - 1].y > t / 2.0 {
                lp[i].y -= t;
            }
            while lp[i].y - lp[i - 1].y < -t / 2.0 {
                lp[i].y += t;
            }
        }
    }
}

/// A corner of a ring in parameter space: its parameters, its point
/// when it lies on the face's boundary (the edge's own point, so that
/// neighbouring faces meet exactly), and whether the side from it to the
/// next corner runs along a cell line rather than the boundary.
#[derive(Clone, Copy)]
struct Corner {
    uv: Vec2,
    at: Option<Vec3>,
    cell_line: bool,
}

/// Sutherland-Hodgman clipping of a ring to a rectangle. A corner cut on
/// a side of the boundary lies on that side's chord in 3D too.
fn clip_rect(ring: &[Corner], lo: Vec2, hi: Vec2) -> Vec<Corner> {
    let mut out = ring.to_vec();
    let edges: [(usize, f64, bool); 4] = [
        (0, lo.x, true),
        (0, hi.x, false),
        (1, lo.y, true),
        (1, hi.y, false),
    ];
    for (axis, k, keep_above) in edges {
        if out.is_empty() {
            break;
        }
        let inside = |p: &Corner| {
            let c = if axis == 0 { p.uv.x } else { p.uv.y };
            if keep_above { c >= k } else { c <= k }
        };
        let input = std::mem::take(&mut out);
        let n = input.len();
        for i in 0..n {
            let (a, b) = (input[(i + n - 1) % n], input[i]);
            let (ia, ib) = (inside(&a), inside(&b));
            let cut = |cell_line: bool| {
                let (ca, cb) = if axis == 0 {
                    (a.uv.x, b.uv.x)
                } else {
                    (a.uv.y, b.uv.y)
                };
                let t = if (cb - ca).abs() < 1e-300 {
                    0.0
                } else {
                    (k - ca) / (cb - ca)
                };
                let at = match (a.cell_line, a.at, b.at) {
                    (false, Some(p), Some(q)) => Some(p.lerp(q, t)),
                    _ => None,
                };
                Corner {
                    uv: a.uv.lerp(b.uv, t),
                    at,
                    cell_line,
                }
            };
            if ib {
                if !ia {
                    // Entering: on to b along a's side.
                    out.push(cut(a.cell_line));
                }
                out.push(b);
            } else if ia {
                // Leaving: along the clip line to where the ring enters.
                out.push(cut(true));
            }
        }
    }
    out
}

/// An outer ring with its holes.
type Region = (Vec<Corner>, Vec<Vec<Corner>>);

/// The part of a region (an outer ring and holes) inside a rectangle, as
/// regions of their own: rings crossing the rectangle are cut where they
/// leave and joined again along its sides (Weiler-Atherton), so that a
/// hole crossing the rectangle splits it instead of touching its sides.
/// `None` when the rings cannot be joined (then each is clipped alone).
fn clip_region(outer: &[Corner], holes: &[Vec<Corner>], lo: Vec2, hi: Vec2) -> Option<Vec<Region>> {
    let ring_area = |r: &[Corner]| {
        let p: Vec<Vec2> = r.iter().map(|c| c.uv).collect();
        area(&p)
    };
    // The region on the left of every ring: outer anticlockwise, holes
    // clockwise.
    let mut rings: Vec<Vec<Corner>> = Vec::with_capacity(holes.len() + 1);
    for (k, r) in std::iter::once(outer)
        .chain(holes.iter().map(|h| h.as_slice()))
        .enumerate()
    {
        if r.len() < 3 {
            continue;
        }
        let a = ring_area(r);
        let mut r = r.to_vec();
        if (k == 0) != (a > 0.0) {
            // Reversed: each corner's side flag belongs to the side after
            // it, which now runs from the next corner.
            let flags: Vec<bool> = r.iter().map(|c| c.cell_line).collect();
            r.reverse();
            let n = r.len();
            for (i, c) in r.iter_mut().enumerate() {
                c.cell_line = flags[(2 * n - 2 - i) % n];
            }
        }
        rings.push(r);
    }
    let (w, h) = (hi.x - lo.x, hi.y - lo.y);
    if !(w > 0.0 && h > 0.0) {
        return None;
    }
    let inside = |p: Vec2| p.x >= lo.x && p.x <= hi.x && p.y >= lo.y && p.y <= hi.y;
    // Liang-Barsky: the part of a side inside the rectangle.
    let span = |a: Vec2, b: Vec2| -> Option<(f64, f64)> {
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        let d = b - a;
        for (p, q) in [
            (-d.x, a.x - lo.x),
            (d.x, hi.x - a.x),
            (-d.y, a.y - lo.y),
            (d.y, hi.y - a.y),
        ] {
            if p == 0.0 {
                if q < 0.0 {
                    return None;
                }
            } else {
                let r = q / p;
                if p < 0.0 {
                    t0 = t0.max(r);
                } else {
                    t1 = t1.min(r);
                }
            }
        }
        (t0 < t1).then_some((t0, t1))
    };
    let cut = |a: &Corner, b: &Corner, t: f64, cell_line: bool| {
        let at = match (a.cell_line, a.at, b.at) {
            (false, Some(p), Some(q)) => Some(p.lerp(q, t)),
            _ => None,
        };
        let mut uv = a.uv.lerp(b.uv, t);
        uv = v2(uv.x.clamp(lo.x, hi.x), uv.y.clamp(lo.y, hi.y));
        Corner { uv, at, cell_line }
    };
    // Position along the rectangle's sides, anticlockwise from `lo`.
    let perimeter = 2.0 * (w + h);
    let along = |p: Vec2| {
        let e = 1e-12 * (w + h);
        if (p.y - lo.y).abs() <= e && p.x < hi.x {
            p.x - lo.x
        } else if (p.x - hi.x).abs() <= e && p.y < hi.y {
            w + (p.y - lo.y)
        } else if (p.y - hi.y).abs() <= e && p.x > lo.x {
            w + h + (hi.x - p.x)
        } else {
            2.0 * w + h + (hi.y - p.y).clamp(0.0, h)
        }
    };
    let mut chains: Vec<Vec<Corner>> = Vec::new();
    let mut whole: Vec<Vec<Corner>> = Vec::new();
    let mut crossing = Vec::new();
    for r in &rings {
        let n = r.len();
        let Some(start) = (0..n).find(|&i| !inside(r[i].uv)) else {
            whole.push(r.clone());
            continue;
        };
        crossing.push(r);
        let mut open: Option<Vec<Corner>> = None;
        for k in 0..n {
            let (a, b) = (&r[(start + k) % n], &r[(start + k + 1) % n]);
            let Some((t0, t1)) = span(a.uv, b.uv) else {
                // Leaves at a corner on the sides (the side after it
                // only touches the rectangle).
                if let Some(mut c) = open.take() {
                    if let Some(last) = c.last_mut() {
                        last.cell_line = true;
                    }
                    chains.push(c);
                }
                continue;
            };
            let mut c = match open.take() {
                Some(c) => c,
                None => vec![cut(a, b, t0, a.cell_line)],
            };
            if t1 < 1.0 {
                c.push(cut(a, b, t1, true));
                chains.push(c);
            } else {
                c.push(*b);
                open = Some(c);
            }
        }
        if open.is_some() {
            return None;
        }
    }
    let mut pieces: Vec<Region> = Vec::new();
    let corner = |s: f64| {
        let uv = if s < w {
            v2(hi.x, lo.y)
        } else if s < w + h {
            v2(hi.x, hi.y)
        } else if s < 2.0 * w + h {
            v2(lo.x, hi.y)
        } else {
            v2(lo.x, lo.y)
        };
        Corner {
            uv,
            at: None,
            cell_line: true,
        }
    };
    if chains.is_empty() {
        // No ring crosses: the rectangle is inside the region or not, by
        // the rings round it (rings inside it are handled below).
        let c = (lo + hi) * 0.5;
        let mut fill = false;
        for r in &crossing {
            let mut x = false;
            for i in 0..r.len() {
                let (a, b) = (r[i].uv, r[(i + 1) % r.len()].uv);
                if (a.y > c.y) != (b.y > c.y) && c.x < (b.x - a.x) * (c.y - a.y) / (b.y - a.y) + a.x
                {
                    x = !x;
                }
            }
            fill ^= x;
        }
        if fill {
            pieces.push((
                [lo, v2(hi.x, lo.y), hi, v2(lo.x, hi.y)]
                    .map(|uv| Corner {
                        uv,
                        at: None,
                        cell_line: true,
                    })
                    .to_vec(),
                Vec::new(),
            ));
        }
    } else {
        // Chains joined along the sides, anticlockwise.
        let entries: Vec<f64> = chains.iter().map(|c| along(c[0].uv)).collect();
        let mut used = vec![false; chains.len()];
        for first in 0..chains.len() {
            if used[first] {
                continue;
            }
            let mut ring: Vec<Corner> = Vec::new();
            let mut k = first;
            let mut steps = 0;
            loop {
                steps += 1;
                if steps > chains.len() + 1 {
                    return None;
                }
                used[k] = true;
                ring.extend_from_slice(&chains[k]);
                let exit = along(chains[k][chains[k].len() - 1].uv);
                let next = (0..chains.len())
                    .filter(|&j| !used[j] || j == first)
                    .min_by(|&a, &b| {
                        let da = (entries[a] - exit).rem_euclid(perimeter);
                        let db = (entries[b] - exit).rem_euclid(perimeter);
                        da.total_cmp(&db)
                    })?;
                // Corners of the rectangle passed on the way, in order.
                let gap = (entries[next] - exit).rem_euclid(perimeter);
                let mut passed: Vec<(f64, f64)> = [w, w + h, 2.0 * w + h, perimeter]
                    .iter()
                    .map(|&s| ((s - exit).rem_euclid(perimeter), s))
                    .filter(|&(d, _)| d > 0.0 && d < gap)
                    .collect();
                passed.sort_by(|a, b| a.0.total_cmp(&b.0));
                for (_, s) in passed {
                    ring.push(corner(s - 1e-9 * perimeter));
                }
                if next == first {
                    break;
                }
                k = next;
            }
            pieces.push((ring, Vec::new()));
        }
    }
    // Rings wholly inside: outer ones are pieces, holes go in the piece
    // around them.
    let mut inner_holes = Vec::new();
    for r in whole {
        if ring_area(&r) > 0.0 {
            pieces.push((r, Vec::new()));
        } else {
            inner_holes.push(r);
        }
    }
    for hole in inner_holes {
        let p = hole[0].uv;
        let host = pieces.iter().position(|(o, _)| {
            let mut x = false;
            for i in 0..o.len() {
                let (a, b) = (o[i].uv, o[(i + 1) % o.len()].uv);
                if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x
                {
                    x = !x;
                }
            }
            x
        });
        if let Some(k) = host {
            pieces[k].1.push(hole);
        }
    }
    Some(pieces)
}

/// Meshes a region of a surface given by loops in parameter space.
fn mesh_uv(
    surface: &Surface,
    outer: &[Vec2],
    holes: &[Vec<Vec2>],
    steps: (usize, usize),
    m: &mut Mesh,
) {
    mesh_uv_at(surface, outer, &[], holes, &[], steps, m);
}

/// [`mesh_uv`] with the 3D points of the loops' corners (where known):
/// they are kept as they are, so that faces sharing an edge meet.
fn mesh_uv_at(
    surface: &Surface,
    outer: &[Vec2],
    outer3: &[Option<Vec3>],
    holes: &[Vec<Vec2>],
    holes3: &[Vec<Option<Vec3>>],
    steps: (usize, usize),
    m: &mut Mesh,
) {
    let corners = |l: &[Vec2], l3: &[Option<Vec3>]| -> Vec<Corner> {
        l.iter()
            .enumerate()
            .map(|(i, p)| Corner {
                uv: *p,
                at: l3.get(i).copied().flatten(),
                cell_line: false,
            })
            .collect()
    };
    let outer_c = corners(outer, outer3);
    let holes_c: Vec<Vec<Corner>> = holes
        .iter()
        .enumerate()
        .map(|(k, h)| corners(h, holes3.get(k).map_or(&[], Vec::as_slice)))
        .collect();
    let mut lo = v2(f64::INFINITY, f64::INFINITY);
    let mut hi = v2(f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in outer {
        lo = v2(lo.x.min(p.x), lo.y.min(p.y));
        hi = v2(hi.x.max(p.x), hi.y.max(p.y));
    }
    if !(lo.x.is_finite() && hi.x.is_finite() && lo.y.is_finite() && hi.y.is_finite()) {
        return;
    }
    let (nu, nv) = (steps.0.clamp(1, 256), steps.1.clamp(1, 256));
    let point = |c: &Corner| c.at.unwrap_or_else(|| surface.eval(c.uv.x, c.uv.y));
    for i in 0..nu {
        for j in 0..nv {
            let c0 = v2(
                lo.x + (hi.x - lo.x) * i as f64 / nu as f64,
                lo.y + (hi.y - lo.y) * j as f64 / nv as f64,
            );
            let c1 = v2(
                lo.x + (hi.x - lo.x) * (i + 1) as f64 / nu as f64,
                lo.y + (hi.y - lo.y) * (j + 1) as f64 / nv as f64,
            );
            // Holes crossing the cell split it: the region is cut out of
            // the cell as a whole when a hole reaches its sides.
            let pieces = if holes_c.is_empty() {
                None
            } else {
                clip_region(&outer_c, &holes_c, c0, c1)
            };
            let pieces = pieces.unwrap_or_else(|| {
                let o = clip_rect(&outer_c, c0, c1);
                let hs: Vec<Vec<Corner>> = holes_c
                    .iter()
                    .map(|h| clip_rect(h, c0, c1))
                    .filter(|h| h.len() >= 3)
                    .collect();
                vec![(o, hs)]
            });
            for (o, hs) in pieces {
                if o.len() < 3 {
                    continue;
                }
                let o2: Vec<Vec2> = o.iter().map(|c| c.uv).collect();
                let h2: Vec<Vec<Vec2>> = hs
                    .iter()
                    .map(|h| h.iter().map(|c| c.uv).collect())
                    .collect();
                let hr: Vec<&[Vec2]> = h2.iter().map(|h| h.as_slice()).collect();
                let tris = crate::triangulate::triangulate_with(&o2, &hr, true);
                let base = m.positions.len() as u32;
                m.positions.extend(o.iter().map(point));
                for h in &hs {
                    m.positions.extend(h.iter().map(point));
                }
                m.triangles
                    .extend(tris.iter().map(|t| [t[0] + base, t[1] + base, t[2] + base]));
            }
        }
    }
}

impl Engine<'_> {
    /// A surface from its instance.
    pub fn surface(&self, inst: &Inst) -> Result<Surface, GeomError> {
        let r = &self.r;
        // A bounded surface as the surface of a face, whose own bounds
        // trim it: its basis.
        let is_bounded = |i: &Inst| {
            r.is(i, "IfcRectangularTrimmedSurface")
                || r.is(i, "IfcCurveBoundedPlane")
                || r.is(i, "IfcCurveBoundedSurface")
        };
        if is_bounded(inst) {
            let mut basis = r.need_inst(inst, "BasisSurface")?;
            for _ in 0..64 {
                if !is_bounded(&basis) {
                    return self.surface(&basis);
                }
                basis = r.need_inst(&basis, "BasisSurface")?;
            }
            return Err(GeomError::at(inst.id, "surfaces are nested too deeply"));
        }
        let k = self.units.length;
        let place = || self.opt_placement(inst, "Position");
        if r.is(inst, "IfcPlane") {
            return Ok(Surface::Plane(place()?));
        }
        if r.is(inst, "IfcCylindricalSurface") {
            return Ok(Surface::Cylinder {
                place: place()?,
                r: r.need_f64(inst, "Radius")? * k,
            });
        }
        if r.is(inst, "IfcConicalSurface") {
            return Ok(Surface::Cone {
                place: place()?,
                r: r.need_f64(inst, "Radius")? * k,
                tan: (r.need_f64(inst, "SemiAngle")? * self.units.angle).tan(),
            });
        }
        if r.is(inst, "IfcSphericalSurface") {
            return Ok(Surface::Sphere {
                place: place()?,
                r: r.need_f64(inst, "Radius")? * k,
            });
        }
        if r.is(inst, "IfcToroidalSurface") {
            return Ok(Surface::Torus {
                place: place()?,
                major: r.need_f64(inst, "MajorRadius")? * k,
                minor: r.need_f64(inst, "MinorRadius")? * k,
            });
        }
        if r.is(inst, "IfcBSplineSurface") {
            return self.bspline_surface(inst);
        }
        if r.is(inst, "IfcSurfaceOfLinearExtrusion") {
            let pos = place()?;
            let curve = self.profile_curve(&*r.need_inst(inst, "SweptCurve")?, &pos)?;
            let dir = self.direction(&*r.need_inst(inst, "ExtrudedDirection")?)?;
            let depth = r.need_f64(inst, "Depth")? * k;
            return Ok(Surface::Extrusion {
                curve: Box::new(curve),
                dir: pos.vector(dir) * depth,
            });
        }
        if r.is(inst, "IfcSurfaceOfRevolution") {
            let pos = place()?;
            let curve = self.profile_curve(&*r.need_inst(inst, "SweptCurve")?, &pos)?;
            let a = self.axis_placement(&*r.need_inst(inst, "AxisPosition")?)?;
            return Ok(Surface::Revolution {
                curve: Box::new(curve),
                axis: pos.then_after(&a),
            });
        }
        Err(GeomError::at(
            inst.id,
            format!("{} is not a supported surface", r.name_of(inst)),
        ))
    }

    /// Internal (u, v) for parameters given in the file: lengths and
    /// angles in the file's units, B-spline knots as they are.
    pub(crate) fn surface_param(&self, s: &Surface, u: f64, v: f64) -> Vec2 {
        let (len, ang) = (self.units.length, self.units.angle);
        match s {
            Surface::Plane(_) => v2(u * len, v * len),
            Surface::Cylinder { .. } | Surface::Cone { .. } => v2(u * ang, v * len),
            Surface::Sphere { .. } | Surface::Torus { .. } => v2(u * ang, v * ang),
            Surface::BSpline(_) => v2(u, v),
            Surface::Extrusion { curve, dir } => v2(
                curve.from_file_param(u, ang),
                v * len / dir.length().max(1e-300),
            ),
            Surface::Revolution { curve, .. } => v2(curve.from_file_param(u, ang), v * ang),
        }
    }

    /// A curve in the parameter space of a surface (`IfcPcurve`), lifted
    /// onto it: each step between the reference curve's points is halved
    /// until the surface strays less than the chord tolerance from it.
    pub(crate) fn pcurve(&self, inst: &Inst, depth: u32) -> Result<Curve, GeomError> {
        let r = &self.r;
        let s = self.surface(&*r.need_inst(inst, "BasisSurface")?)?;
        let c = self.curve_depth(&*r.need_inst(inst, "ReferenceCurve")?, depth + 1)?;
        let tol = self.tol();
        let k = self.units.length;
        let uv: Vec<Vec2> = c
            .points(&tol)
            .iter()
            .map(|p| self.surface_param(&s, p.x / k, p.y / k))
            .collect();
        if uv.len() < 2 {
            return Err(GeomError::at(inst.id, "the reference curve has no extent"));
        }
        let mut out = Vec::new();
        for w in uv.windows(2) {
            lift(&s, w[0], w[1], tol.chord.max(1e-9), 0, &mut out);
        }
        out.push(s.eval(uv[uv.len() - 1].x, uv[uv.len() - 1].y));
        if out.iter().any(|p| !p.is_finite()) {
            return Err(GeomError::at(inst.id, "the curve leaves its surface"));
        }
        Ok(Curve::Polyline(out))
    }

    /// The curve of a profile used by a swept surface, placed.
    fn profile_curve(&self, profile: &Inst, pos: &Transform) -> Result<Curve, GeomError> {
        // Some exporters give the profile's curve in 3D (off the profile's
        // plane): it is used as it is then, not flattened.
        let r = &self.r;
        let attr = if r.is(profile, "IfcArbitraryOpenProfileDef") {
            Some("Curve")
        } else if r.is(profile, "IfcArbitraryClosedProfileDef") {
            Some("OuterCurve")
        } else {
            None
        };
        if let Some(a) = attr
            && let Some(ci) = r.attr_inst(profile, a)?
        {
            let pts = self.curve(&ci)?.points(&self.tol());
            if pts.iter().any(|q| q.z.abs() > 1e-9) {
                return Ok(Curve::Polyline(pts.iter().map(|q| pos.point(*q)).collect()));
            }
        }
        let p = self.profile(profile)?;
        let line = p
            .open
            .first()
            .cloned()
            .or_else(|| {
                p.regions.first().map(|r| {
                    let mut o = r.outer.clone();
                    if let Some(f) = o.first().copied() {
                        o.push(f);
                    }
                    o
                })
            })
            .ok_or_else(|| GeomError::at(profile.id, "the profile has no curve"))?;
        Ok(Curve::Polyline(
            line.iter().map(|q| pos.point(q.to3(0.0))).collect(),
        ))
    }

    fn bspline_surface(&self, inst: &Inst) -> Result<Surface, GeomError> {
        let r = &self.r;
        let ud = r.need_f64(inst, "UDegree")? as usize;
        let vd = r.need_f64(inst, "VDegree")? as usize;
        let mut points = Vec::new();
        for row in list(r.attr(inst, "ControlPointsList")) {
            let mut pr = Vec::new();
            for p in list(row) {
                let id = crate::access::reference(p)
                    .ok_or_else(|| GeomError::at(inst.id, "a control point is not an instance"))?;
                pr.push(self.point_id(id)?);
            }
            points.push(pr);
        }
        let nu = points.len();
        let nv = points.first().map_or(0, |r| r.len());
        if ud == 0 || vd == 0 || nu <= ud || nv <= vd || points.iter().any(|r| r.len() != nv) {
            return Err(GeomError::at(
                inst.id,
                "the control points do not fit the degrees",
            ));
        }
        let knots = |mult: &str, ks: &str, n: usize, d: usize| -> Vec<f64> {
            if r.has_attr(inst, ks) {
                let m: Vec<usize> = list(r.attr(inst, mult))
                    .iter()
                    .filter_map(number)
                    .map(|x| x as usize)
                    .collect();
                let k: Vec<f64> = list(r.attr(inst, ks)).iter().filter_map(number).collect();
                k.iter()
                    .zip(&m)
                    .flat_map(|(k, m)| std::iter::repeat_n(*k, *m))
                    .collect()
            } else {
                uniform_knots(n, d)
            }
        };
        let u_knots = knots("UMultiplicities", "UKnots", nu, ud);
        let v_knots = knots("VMultiplicities", "VKnots", nv, vd);
        if u_knots.len() != nu + ud + 1 || v_knots.len() != nv + vd + 1 {
            return Err(GeomError::at(
                inst.id,
                "the knots do not match the control points",
            ));
        }
        let weights = if r.has_attr(inst, "WeightsData") {
            let w: Vec<Vec<f64>> = list(r.attr(inst, "WeightsData"))
                .iter()
                .map(|row| list(row).iter().filter_map(number).collect())
                .collect();
            (w.len() == nu && w.iter().all(|r| r.len() == nv)).then_some(w)
        } else {
            None
        };
        let mut b = BSplineSurface {
            u_degree: ud,
            v_degree: vd,
            points,
            weights,
            u_knots,
            v_knots,
            closed: (false, false),
        };
        b.find_closed();
        Ok(Surface::BSpline(Box::new(b)))
    }

    /// Grid steps over a parameter box for the tolerances.
    fn steps(&self, s: &Surface, lo: Vec2, hi: Vec2) -> (usize, usize) {
        let tol = self.tol();
        let (du, dv) = ((hi.x - lo.x).abs(), (hi.y - lo.y).abs());
        match s {
            Surface::Plane(_) => (1, 1),
            Surface::Cylinder { r, .. } => (tol.arc_segments(*r, du), 1),
            Surface::Cone { r, tan, .. } => {
                let rmax = (r + lo.y * tan).abs().max((r + hi.y * tan).abs());
                (tol.arc_segments(rmax, du), 1)
            }
            Surface::Sphere { r, .. } => (tol.arc_segments(*r, du), tol.arc_segments(*r, dv)),
            Surface::Torus { major, minor, .. } => (
                tol.arc_segments(major + minor, du),
                tol.arc_segments(*minor, dv),
            ),
            Surface::Revolution { curve, axis } => {
                let rmax = curve
                    .points(&tol)
                    .iter()
                    .map(|p| {
                        let d = *p - axis.t;
                        (d - axis.z * d.dot(axis.z)).length()
                    })
                    .fold(0.0, f64::max);
                (
                    curve.points(&tol).len().saturating_sub(1).max(1),
                    tol.arc_segments(rmax, dv),
                )
            }
            Surface::Extrusion { curve, .. } => {
                (curve.points(&tol).len().saturating_sub(1).max(1), 1)
            }
            Surface::BSpline(b) => {
                // Spans times a factor for the curvature of the net.
                let spans = |k: &[f64]| {
                    let mut d: Vec<f64> = k.to_vec();
                    d.dedup();
                    d.len().saturating_sub(1).max(1)
                };
                let f = |deg: usize| if deg == 1 { 1 } else { 4 };
                // A twisted net (a cell's corners off one plane) bends
                // even where the degree is one: a bilinear cell twisted
                // by h strays h / 4n² from n × n flat cells.
                let mut twist: f64 = 0.0;
                for w in b.points.windows(2) {
                    for j in 0..w[0].len().min(w[1].len()).saturating_sub(1) {
                        let (p00, p01, p10, p11) = (w[0][j], w[0][j + 1], w[1][j], w[1][j + 1]);
                        if let Some(n) = (p10 - p00).cross(p01 - p00).normalized() {
                            twist = twist.max((p11 - p00).dot(n).abs());
                        }
                    }
                }
                let extra = if twist > tol.chord && tol.chord > 0.0 {
                    ((twist / (4.0 * tol.chord)).sqrt().ceil() as usize).min(64)
                } else {
                    1
                };
                let (nu, nv) = (
                    (spans(&b.u_knots) * f(b.u_degree)).max(extra),
                    (spans(&b.v_knots) * f(b.v_degree)).max(extra),
                );
                // Measured on the surface: where a step strays more than
                // the chord tolerance from its chord, steps are added (the
                // error falls with the square of the step).
                if tol.chord <= 0.0 || nu * nv > 40_000 {
                    return (nu, nv);
                }
                let at = |i: usize, n: usize, a: f64, b: f64| a + (b - a) * i as f64 / n as f64;
                let (mut du_err, mut dv_err): (f64, f64) = (0.0, 0.0);
                for i in 0..=nu {
                    for j in 0..=nv {
                        let (u, v) = (at(i, nu, lo.x, hi.x), at(j, nv, lo.y, hi.y));
                        let p = s.eval(u, v);
                        if i < nu {
                            let (u1, um) =
                                (at(i + 1, nu, lo.x, hi.x), at(2 * i + 1, 2 * nu, lo.x, hi.x));
                            let q = s.eval(u1, v);
                            du_err = du_err.max((s.eval(um, v) - (p + q) * 0.5).length());
                        }
                        if j < nv {
                            let (v1, vm) =
                                (at(j + 1, nv, lo.y, hi.y), at(2 * j + 1, 2 * nv, lo.y, hi.y));
                            let q = s.eval(u, v1);
                            dv_err = dv_err.max((s.eval(u, vm) - (p + q) * 0.5).length());
                        }
                    }
                }
                let more = |e: f64| {
                    if e > tol.chord && e.is_finite() {
                        (e / tol.chord).sqrt().ceil() as usize
                    } else {
                        1
                    }
                };
                let (mu, mv) = ((nu * more(du_err)).min(512), (nv * more(dv_err)).min(512));
                // At most 2¹⁶ cells a face, in the same proportions.
                let k = ((mu * mv) as f64 / 65_536.0).sqrt().max(1.0);
                (
                    ((mu as f64 / k) as usize).max(nu.min(mu)),
                    ((mv as f64 / k) as usize).max(nv.min(mv)),
                )
            }
        }
    }

    /// A surface used as a representation item: its natural extent.
    pub(crate) fn surface_mesh(&self, inst: &Inst) -> Result<Mesh, GeomError> {
        let r = &self.r;
        if r.is(inst, "IfcRectangularTrimmedSurface") {
            let s = self.surface(&*r.need_inst(inst, "BasisSurface")?)?;
            let k = |n: &str| r.need_f64(inst, n);
            let lo = self.surface_param(&s, k("U1")?, k("V1")?);
            let hi = self.surface_param(&s, k("U2")?, k("V2")?);
            return Ok(self.surface_box(&s, lo, hi));
        }
        if r.is(inst, "IfcCurveBoundedPlane") {
            return self.curve_bounded_plane(inst);
        }
        if r.is(inst, "IfcCurveBoundedSurface") {
            return self.curve_bounded_surface(inst);
        }
        let s = self.surface(inst)?;
        let Some((lo, hi)) = natural_box(&s) else {
            return Err(GeomError::at(
                inst.id,
                "an unbounded surface cannot be meshed",
            ));
        };
        Ok(self.surface_box(&s, lo, hi))
    }

    /// A plane bounded by curves in its own coordinates (or in 3D, when
    /// they leave its plane).
    fn curve_bounded_plane(&self, inst: &Inst) -> Result<Mesh, GeomError> {
        let r = &self.r;
        let Surface::Plane(place) = self.surface(&*r.need_inst(inst, "BasisSurface")?)? else {
            return Err(GeomError::at(inst.id, "the basis surface is not a plane"));
        };
        let tol = self.tol();
        let ring = |c: &Inst| -> Result<Vec<Vec3>, GeomError> {
            let mut pts = self.curve(c)?.points(&tol);
            if pts.iter().all(|p| p.z.abs() < 1e-9) {
                pts.iter_mut().for_each(|p| *p = place.point(*p));
            }
            while pts.len() > 1 && (pts[0] - pts[pts.len() - 1]).length() < 1e-9 {
                pts.pop();
            }
            Ok(pts)
        };
        let outer = ring(&*r.need_inst(inst, "OuterBoundary")?)?;
        let mut holes = Vec::new();
        for c in r.insts(inst, "InnerBoundaries")? {
            holes.push(ring(&c)?);
        }
        let mut m = Mesh::default();
        if outer.len() >= 3 {
            m.add_polygon(&outer, &holes);
        }
        Ok(m)
    }

    /// A surface bounded by curves on it (`IfcBoundaryCurve`); with an
    /// implicit outer boundary, they are holes in its natural extent.
    fn curve_bounded_surface(&self, inst: &Inst) -> Result<Mesh, GeomError> {
        let r = &self.r;
        let surface = self.surface(&*r.need_inst(inst, "BasisSurface")?)?;
        let implicit = crate::access::boolean(r.attr(inst, "ImplicitOuter")) == Some(true);
        let tol = self.tol();
        let mut loops = Vec::new();
        for c in r.insts(inst, "Boundaries")? {
            let mut pts = self.curve(&c)?.points(&tol);
            while pts.len() > 1 && (pts[0] - pts[pts.len() - 1]).length() < 1e-9 {
                pts.pop();
            }
            if pts.len() >= 2 {
                loops.push((!implicit && r.is(&c, "IfcOuterBoundaryCurve"), pts));
            }
        }
        let mut m = Mesh::default();
        if implicit {
            let Some((lo, hi)) = natural_box(&surface) else {
                return Err(GeomError::at(
                    inst.id,
                    "an unbounded surface has no implicit outer boundary",
                ));
            };
            let outer = vec![lo, v2(hi.x, lo.y), hi, v2(lo.x, hi.y)];
            let periods = surface.periods();
            let holes: Vec<Vec<Vec2>> = loops
                .iter()
                .map(|(_, pts)| {
                    let mut uv: Vec<Vec2> = pts.iter().map(|p| surface.invert(*p)).collect();
                    unwrap(&mut uv, periods);
                    // Into the box, where periodic.
                    if let (Some(t), Some(f)) = (periods.0, uv.first().copied()) {
                        let k = ((f.x - lo.x) / t).floor();
                        uv.iter_mut().for_each(|p| p.x -= k * t);
                    }
                    if let (Some(t), Some(f)) = (periods.1, uv.first().copied()) {
                        let k = ((f.y - lo.y) / t).floor();
                        uv.iter_mut().for_each(|p| p.y -= k * t);
                    }
                    uv
                })
                .collect();
            mesh_uv(
                &surface,
                &outer,
                &holes,
                self.steps(&surface, lo, hi),
                &mut m,
            );
        } else {
            self.face_on_surface(&surface, loops, &mut m);
        }
        Ok(m)
    }

    fn surface_box(&self, s: &Surface, lo: Vec2, hi: Vec2) -> Mesh {
        let outer = vec![lo, v2(hi.x, lo.y), hi, v2(lo.x, hi.y)];
        let mut m = Mesh::default();
        mesh_uv(s, &outer, &[], self.steps(s, lo, hi), &mut m);
        m
    }

    pub(crate) fn advanced_brep(&self, inst: &Inst) -> Result<Mesh, GeomError> {
        let r = &self.r;
        let mut m = self.shell(&*r.need_inst(inst, "Outer")?)?;
        // Faces meet where their edges do: corners cut on one face's
        // boundary lie on the chords of the face next to it, which are
        // split there. Gaps the data leaves are closed within the model
        // precision when that leaves fewer open edges.
        let mut wide = m.clone();
        m.close_within(1e-7);
        let open = m.open_edge_count();
        if open > 0 && self.precision > 1e-7 {
            wide.close_within(self.precision);
            if wide.open_edge_count() < open {
                m = wide;
            }
        }
        m.orient_consistently();
        m.orient_outward();
        if r.is(inst, "IfcAdvancedBrepWithVoids") {
            for v in r.insts(inst, "Voids")? {
                let mut h = self.shell(&v)?;
                h.close_within(1e-7);
                h.orient_consistently();
                h.orient_outward();
                h.flip();
                m.append(&h);
            }
        }
        Ok(m)
    }

    /// A face on a surface (`IfcAdvancedFace`, and `IfcFaceSurface`).
    pub(crate) fn advanced_face(&self, face: &Inst, m: &mut Mesh) -> Result<(), GeomError> {
        let r = &self.r;
        let surface_inst = r.need_inst(face, "FaceSurface")?;
        let mut loops3 = Vec::new();
        for b in r.insts(face, "Bounds")? {
            let pts = self.bound_loop(&b)?;
            if pts.len() >= 2 {
                loops3.push((r.is(&b, "IfcFaceOuterBound"), pts));
            }
        }
        if loops3.is_empty() {
            return Ok(());
        }
        let surface = self.surface(&surface_inst)?;
        self.face_on_surface(&surface, loops3, m);
        Ok(())
    }

    /// A face of `surface` bounded by loops (`true`: an outer bound), in
    /// the orientation of its outer bound.
    pub(crate) fn face_on_surface(
        &self,
        surface: &Surface,
        loops3: Vec<(bool, Vec<Vec3>)>,
        m: &mut Mesh,
    ) {
        if let Surface::Plane(_) = surface {
            // Planar: the loops themselves, in the face's orientation.
            let mut outer = None;
            let mut holes = Vec::new();
            for (is_outer, pts) in loops3 {
                if is_outer && outer.is_none() {
                    outer = Some(pts);
                } else {
                    holes.push(pts);
                }
            }
            let outer = outer.unwrap_or_else(|| {
                let k = (0..holes.len())
                    .max_by(|&a, &b| {
                        crate::mesh::newell(&holes[a])
                            .length()
                            .total_cmp(&crate::mesh::newell(&holes[b]).length())
                    })
                    .unwrap_or(0);
                holes.remove(k)
            });
            m.add_polygon(&outer, &holes);
            return;
        }
        // Map to parameter space.
        let periods = surface.periods();
        let mut closed = Vec::new();
        let mut open = Vec::new();
        for (is_outer, pts) in loops3 {
            let mut uv: Vec<Vec2> = pts.iter().map(|p| surface.invert(*p)).collect();
            let mut at: Vec<Option<Vec3>> = pts.iter().copied().map(Some).collect();
            // A corner at a pole (a point of the axis a surface turns
            // about, where every value of the periodic parameter gives it)
            // is reached along the edge before and left along the edge
            // after: two corners, each with the other parameter's value.
            for axis in 0..2 {
                let Some(t) = (if axis == 0 { periods.0 } else { periods.1 }) else {
                    continue;
                };
                let n = uv.len();
                if n < 3 {
                    break;
                }
                let turn = |q: Vec2, d: f64| {
                    if axis == 0 {
                        v2(q.x + d, q.y)
                    } else {
                        v2(q.x, q.y + d)
                    }
                };
                let pole = |q: Vec2| {
                    let p = surface.eval(q.x, q.y);
                    let r = (surface.eval(turn(q, t / 4.0).x, turn(q, t / 4.0).y) - p).length()
                        + (surface.eval(turn(q, t / 2.0).x, turn(q, t / 2.0).y) - p).length();
                    r <= 1e-9 * (1.0 + p.length())
                };
                if !(0..n).any(|i| pole(uv[i])) {
                    continue;
                }
                let (mut uv2, mut at2) = (Vec::with_capacity(n + 4), Vec::with_capacity(n + 4));
                for i in 0..n {
                    let (a, b) = (uv[(i + n - 1) % n], uv[(i + 1) % n]);
                    if pole(uv[i]) && !pole(a) && !pole(b) {
                        let with = |o: Vec2| {
                            if axis == 0 {
                                v2(o.x, uv[i].y)
                            } else {
                                v2(uv[i].x, o.y)
                            }
                        };
                        uv2.push(with(a));
                        at2.push(at[i]);
                        uv2.push(with(b));
                        at2.push(at[i]);
                    } else {
                        uv2.push(uv[i]);
                        at2.push(at[i]);
                    }
                }
                uv = uv2;
                at = at2;
            }
            unwrap(&mut uv, periods);
            let (a, b) = (uv[0], uv[uv.len() - 1]);
            // Close the loop through the last edge back to the first point.
            let mut back = a;
            if let Some(t) = periods.0 {
                while back.x - b.x > t / 2.0 {
                    back.x -= t;
                }
                while back.x - b.x < -t / 2.0 {
                    back.x += t;
                }
            }
            if let Some(t) = periods.1 {
                while back.y - b.y > t / 2.0 {
                    back.y -= t;
                }
                while back.y - b.y < -t / 2.0 {
                    back.y += t;
                }
            }
            if (back - a).length() > 1e-6 {
                // Goes round the surface: a band boundary.
                uv.push(back);
                at.push(Some(pts[0]));
                open.push((uv, at));
            } else {
                closed.push((is_outer, uv, at));
            }
        }
        // Two loops round a periodic surface bound a band between them.
        if open.len() == 2 {
            let (b, b3) = open.pop().unwrap_or_default();
            let (mut a, mut a3) = open.pop().unwrap_or_default();
            let shift = |l: &[Vec2], to: Vec2| -> Vec<Vec2> {
                let d = l[0] - to;
                let mut out = l.to_vec();
                if let Some(t) = periods.0 {
                    let k = (d.x / t).round();
                    out.iter_mut().for_each(|p| p.x -= k * t);
                }
                out
            };
            let b = shift(&b, a[a.len() - 1]);
            a.extend(b);
            a3.extend(b3);
            closed.push((true, a, a3));
        } else if !open.is_empty() {
            // A loop round a sphere pole or a single seam loop: close it
            // through the parameter box.
            for (mut l, mut l3) in open {
                if let (Some(f), Some(e)) = (l.first().copied(), l.last().copied()) {
                    let pole = if surface_is_sphere(surface) {
                        if f.y + e.y > 0.0 { PI / 2.0 } else { -PI / 2.0 }
                    } else {
                        f.y
                    };
                    l.push(v2(e.x, pole));
                    l.push(v2(f.x, pole));
                    l3.extend([None, None]);
                }
                closed.push((true, l, l3));
            }
        }
        if closed.is_empty() {
            return;
        }
        let k = closed.iter().position(|(o, _, _)| *o).unwrap_or_else(|| {
            (0..closed.len())
                .max_by(|&a, &b| {
                    area(&closed[a].1)
                        .abs()
                        .total_cmp(&area(&closed[b].1).abs())
                })
                .unwrap_or(0)
        });
        let (_, outer, outer3) = closed.remove(k);
        let (mut holes, mut holes3): (Vec<Vec<Vec2>>, Vec<Vec<Option<Vec3>>>) =
            closed.into_iter().map(|c| (c.1, c.2)).unzip();
        let mut lo = v2(f64::INFINITY, f64::INFINITY);
        let mut hi = v2(f64::NEG_INFINITY, f64::NEG_INFINITY);
        for p in &outer {
            lo = v2(lo.x.min(p.x), lo.y.min(p.y));
            hi = v2(hi.x.max(p.x), hi.y.max(p.y));
        }
        // A hole across the seam of a periodic surface (where the outer
        // bound's parameters start again) is cut there: its copy a period
        // away gives the part on the other side. Holes are clipped cell by
        // cell, so each copy only adds what falls inside the outer bound.
        let mut copies = Vec::new();
        for (h, h3) in holes.iter_mut().zip(&holes3) {
            for (axis, t) in [(0, periods.0), (1, periods.1)] {
                let Some(t) = t else { continue };
                let get = |p: &Vec2| if axis == 0 { p.x } else { p.y };
                let (a, b) = if axis == 0 {
                    (lo.x, hi.x)
                } else {
                    (lo.y, hi.y)
                };
                let (hl, hh) = h
                    .iter()
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, u), p| {
                        (l.min(get(p)), u.max(get(p)))
                    });
                if !(hl.is_finite() && hh.is_finite()) || hh - hl >= t {
                    continue;
                }
                // Its middle into the outer bound's range first.
                let mid = (hl + hh) / 2.0;
                let k = if mid < a {
                    ((a - mid) / t).ceil()
                } else if mid > b {
                    -((mid - b) / t).ceil()
                } else {
                    0.0
                };
                let shift = |h: &mut Vec<Vec2>, d: f64| {
                    for p in h.iter_mut() {
                        if axis == 0 {
                            p.x += d;
                        } else {
                            p.y += d;
                        }
                    }
                };
                if k != 0.0 && (mid + k * t >= a && mid + k * t <= b) {
                    shift(h, k * t);
                }
                let (hl, hh) = (hl + k * t, hh + k * t);
                let d = if hh > b + 1e-12 {
                    -t
                } else if hl < a - 1e-12 {
                    t
                } else {
                    continue;
                };
                let mut c = h.clone();
                shift(&mut c, d);
                copies.push((c, h3.clone()));
            }
        }
        for (c, c3) in copies {
            holes.push(c);
            holes3.push(c3);
        }
        let mut fm = Mesh::default();
        mesh_uv_at(
            surface,
            &outer,
            &outer3,
            &holes,
            &holes3,
            self.steps(surface, lo, hi),
            &mut fm,
        );
        // Triangles follow su × sv. The face faces the side its oriented
        // outer bound turns anticlockwise around (ISO 10303-42: the
        // topological normal); SameSense only relates the surface to it.
        if area(&outer) < 0.0 {
            fm.flip();
        }
        m.append(&fm);
    }
}

/// The natural parameter box of a bounded surface.
fn natural_box(s: &Surface) -> Option<(Vec2, Vec2)> {
    Some(match s {
        Surface::BSpline(b) => {
            let ((u0, u1), (v0, v1)) = b.range();
            (v2(u0, v0), v2(u1, v1))
        }
        Surface::Extrusion { curve, .. } => {
            let (a, b) = curve.range();
            (v2(a, 0.0), v2(b, 1.0))
        }
        Surface::Revolution { curve, .. } => {
            let (a, b) = curve.range();
            (v2(a, 0.0), v2(b, TAU))
        }
        Surface::Sphere { .. } => (v2(0.0, -PI / 2.0), v2(TAU, PI / 2.0)),
        Surface::Torus { .. } => (v2(0.0, 0.0), v2(TAU, TAU)),
        _ => return None,
    })
}

/// Points of the surface from `a` towards `b` (without `b`): halves the
/// step where the surface strays from the chord (checked at a quarter, a
/// half and three quarters), at most 2¹⁰ times.
fn lift(s: &Surface, a: Vec2, b: Vec2, chord: f64, depth: u32, out: &mut Vec<Vec3>) {
    let (pa, pb) = (s.eval(a.x, a.y), s.eval(b.x, b.y));
    let off = |t: f64| {
        let q = a + (b - a) * t;
        let p = s.eval(q.x, q.y);
        let d = pb - pa;
        let l2 = d.length_squared();
        let f = if l2 > 0.0 {
            ((p - pa).dot(d) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (p - (pa + d * f)).length()
    };
    if depth < 10 && (off(0.5) > chord || off(0.25) > chord || off(0.75) > chord) {
        let m = (a + b) * 0.5;
        lift(s, a, m, chord, depth + 1, out);
        lift(s, m, b, chord, depth + 1, out);
    } else {
        out.push(pa);
    }
}

fn surface_is_sphere(s: &Surface) -> bool {
    matches!(s, Surface::Sphere { .. })
}

fn area(p: &[Vec2]) -> f64 {
    crate::profile::signed_area(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hole_across_a_cell_splits_it() {
        // A square with a square hole; the cell, a strip through the
        // hole, falls in two parts: below and above the hole.
        let ring = |p: &[(f64, f64)]| -> Vec<Corner> {
            p.iter()
                .map(|&(x, y)| Corner {
                    uv: v2(x, y),
                    at: None,
                    cell_line: false,
                })
                .collect()
        };
        // Corners on the cell lines too: the outer bound passes through
        // the cells' corners.
        let outer = ring(&[
            (0.0, 0.0),
            (0.5, 0.0),
            (1.5, 0.0),
            (2.5, 0.0),
            (4.0, 0.0),
            (4.0, 4.0),
            (2.5, 4.0),
            (1.5, 4.0),
            (0.5, 4.0),
            (0.0, 4.0),
        ]);
        let hole = ring(&[(1.0, 1.0), (1.0, 3.0), (3.0, 3.0), (3.0, 1.0)]);
        for (lo, hi, want) in [
            (v2(1.5, 0.0), v2(2.5, 4.0), 2.0),
            (v2(0.5, 0.0), v2(1.5, 4.0), 3.0),
            (v2(0.0, 0.0), v2(4.0, 4.0), 12.0),
            (v2(1.2, 1.2), v2(2.8, 2.8), 0.0),
        ] {
            let pieces = clip_region(&outer, std::slice::from_ref(&hole), lo, hi).unwrap();
            let mut total = 0.0;
            for (o, hs) in &pieces {
                let o2: Vec<Vec2> = o.iter().map(|c| c.uv).collect();
                total += area(&o2);
                for h in hs {
                    let h2: Vec<Vec2> = h.iter().map(|c| c.uv).collect();
                    total -= area(&h2).abs();
                }
            }
            assert!(
                (total - want).abs() < 1e-9,
                "{lo:?} {hi:?}: {total} in {} pieces",
                pieces.len()
            );
        }
    }

    #[test]
    fn revolution_of_a_profile_starting_on_its_axis() {
        // A cone turned from a profile that starts on the axis (where it
        // has no angle; written a rounding off it, on the other side):
        // points round it come back to their parameters.
        let surface = Surface::Revolution {
            curve: Box::new(Curve::Polyline(vec![
                v3(-3e-17, 0.0, -1.0),
                v3(0.5, 0.0, -0.5),
                v3(1.0, 0.0, 0.0),
            ])),
            axis: Transform::IDENTITY,
        };
        for (u, v) in [(0.5, 0.3), (1.5, 2.0), (1.0, -2.5), (1.9, 3.0)] {
            let q = surface.invert(surface.eval(u, v));
            let dv = (q.y - v).rem_euclid(std::f64::consts::TAU);
            assert!((q.x - u).abs() < 1e-6, "u {u}: {q:?}");
            assert!(dv.min(std::f64::consts::TAU - dv) < 1e-6, "v {v}: {q:?}");
        }
    }

    #[test]
    fn inversion_steps_across_a_seam() {
        // A cylinder closed along v: a point just before the seam is found
        // there, not on the seam (the grid's nearest point is across it).
        let f = |u: f64, v: f64| {
            let a = v.rem_euclid(1.0) * TAU;
            v3(a.cos(), a.sin(), u)
        };
        let p = f(0.5, 0.995);
        let uv = newton(f, ((0.0, 1.0), (0.0, 1.0)), (false, true), p);
        assert!(
            (uv.x - 0.5).abs() < 1e-9 && (uv.y - 0.995).abs() < 1e-9,
            "{uv:?}"
        );
    }

    #[test]
    fn bilinear_bspline_surface() {
        let s = BSplineSurface {
            u_degree: 1,
            v_degree: 1,
            points: vec![
                vec![v3(0.0, 0.0, 0.0), v3(0.0, 1.0, 0.0)],
                vec![v3(2.0, 0.0, 0.0), v3(2.0, 1.0, 1.0)],
            ],
            weights: None,
            u_knots: vec![0.0, 0.0, 1.0, 1.0],
            v_knots: vec![0.0, 0.0, 1.0, 1.0],
            closed: (false, false),
        };
        assert!((s.eval(0.5, 0.5) - v3(1.0, 0.5, 0.25)).length() < 1e-12);
        let uv = newton(
            |u, v| s.eval(u, v),
            s.range(),
            (false, false),
            v3(1.0, 0.5, 0.25),
        );
        assert!((uv - v2(0.5, 0.5)).length() < 1e-9);
    }

    #[test]
    fn cylinder_band_area() {
        // A full cylinder band of radius 1 and height 2, meshed by cells.
        let s = Surface::Cylinder {
            place: Transform::IDENTITY,
            r: 1.0,
        };
        let outer = vec![v2(0.0, 0.0), v2(TAU, 0.0), v2(TAU, 2.0), v2(0.0, 2.0)];
        let mut m = Mesh::default();
        mesh_uv(&s, &outer, &[], (256, 1), &mut m);
        assert!((m.area() - TAU * 2.0).abs() < 1e-3, "{}", m.area());
        // Normals point outward (su × sv).
        let t = m.triangles[0];
        let [a, b, c] = t.map(|i| m.positions[i as usize]);
        let n = (b - a).cross(c - a);
        let mid = (a + b + c) / 3.0;
        assert!(n.dot(v3(mid.x, mid.y, 0.0)) > 0.0);
    }
}
