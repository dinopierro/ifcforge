// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Curves (ISO 10303-42 as in IFC): evaluation by parameter and
//! approximation by polylines within the chord and angle tolerances.
//!
//! Parameters follow the standard: a line `p + t·v` (with the vector's
//! magnitude), conics by angle in radians, polylines and indexed poly
//! curves by segment index (segment `i` spans `[i, i+1]`, its own
//! parameter for arcs), B-splines by knot value, composite curves by
//! segment, each segment spanning its parent's parameter range.

use std::f64::consts::TAU;

use crate::access::{Inst, boolean, item, list, number, type_name};
use crate::math::{Transform, Vec2, Vec3, v3};
use crate::{Engine, GeomError};

/// A curve ready for evaluation, in metres.
#[derive(Debug, Clone)]
pub enum Curve {
    /// `origin + t·dir`.
    Line {
        origin: Vec3,
        dir: Vec3,
    },
    /// In the xy plane of `place`, parameter = angle.
    Circle {
        place: Transform,
        radius: f64,
    },
    Ellipse {
        place: Transform,
        a: f64,
        b: f64,
    },
    /// Segment `i` spans `[i, i+1]`.
    Polyline(Vec<Vec3>),
    /// Segments of an indexed poly curve: lines and arcs through 3 points.
    Indexed(Vec<Seg>),
    BSpline(BSpline),
    /// Segments with their sense; segment `i` spans `[i, i+1]`, mapped to
    /// the parent's range.
    Composite(Vec<(Curve, bool)>),
    Trimmed {
        basis: Box<Curve>,
        t1: f64,
        t2: f64,
        sense: bool,
    },
    /// An offset of a 2D curve to its left by `distance`.
    Offset2D {
        basis: Box<Curve>,
        distance: f64,
    },
    /// An offset of a 3D curve along `ref_dir × tangent`.
    Offset3D {
        basis: Box<Curve>,
        distance: f64,
        ref_dir: Vec3,
    },
    /// A sampled curve (alignment segments and other evaluated curves):
    /// points with their parameter (curve length), and the frame at each.
    Sampled(Vec<(f64, Transform)>),
}

/// A segment of an indexed poly curve.
#[derive(Debug, Clone)]
pub enum Seg {
    Line(Vec3, Vec3),
    Arc(Vec3, Vec3, Vec3),
}

/// A non-uniform rational B-spline.
#[derive(Debug, Clone)]
pub struct BSpline {
    pub degree: usize,
    pub points: Vec<Vec3>,
    pub weights: Option<Vec<f64>>,
    /// Expanded knot vector (multiplicities applied).
    pub knots: Vec<f64>,
}

/// Tolerances for approximating curves.
#[derive(Debug, Clone, Copy)]
pub struct Tol {
    pub chord: f64,
    pub angle: f64,
    pub max_circle: usize,
}

impl Tol {
    /// Segments for an arc of `sweep` radians and radius `r`.
    pub fn arc_segments(&self, r: f64, sweep: f64) -> usize {
        let sweep = sweep.abs();
        if !(r > 0.0 && sweep > 0.0 && r.is_finite() && sweep.is_finite()) {
            return 1;
        }
        let mut step = self.angle;
        if self.chord < r {
            step = step.min(2.0 * (1.0 - self.chord / r).acos());
        }
        let n = (sweep / step.max(1e-6)).ceil() as usize;
        let full = sweep / TAU;
        let min = (12.0 * full).ceil() as usize;
        let max = ((self.max_circle as f64 * full).ceil() as usize).max(1);
        n.max(min).clamp(1, max.max(min))
    }
}

impl BSpline {
    fn span(&self, t: f64) -> usize {
        let p = self.degree;
        let n = self.points.len() - 1;
        if t >= self.knots[n + 1] {
            return n;
        }
        if t <= self.knots[p] {
            return p;
        }
        let (mut lo, mut hi) = (p, n + 1);
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if t < self.knots[mid] {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        lo
    }

    pub fn range(&self) -> (f64, f64) {
        (self.knots[self.degree], self.knots[self.points.len()])
    }

    /// De Boor's algorithm (homogeneous for rational curves).
    pub fn eval(&self, t: f64) -> Vec3 {
        let p = self.degree;
        let k = self.span(t);
        let w = |i: usize| self.weights.as_ref().map_or(1.0, |w| w[i]);
        let mut d: Vec<(Vec3, f64)> = (0..=p)
            .map(|j| {
                let i = j + k - p;
                let wi = w(i);
                (self.points[i] * wi, wi)
            })
            .collect();
        for r in 1..=p {
            for j in (r..=p).rev() {
                let i = j + k - p;
                let den = self.knots[i + p + 1 - r] - self.knots[i];
                let a = if den.abs() < 1e-300 {
                    0.0
                } else {
                    (t - self.knots[i]) / den
                };
                d[j] = (
                    d[j - 1].0 * (1.0 - a) + d[j].0 * a,
                    d[j - 1].1 * (1.0 - a) + d[j].1 * a,
                );
            }
        }
        let (pt, wt) = d[p];
        if wt.abs() < 1e-300 { pt } else { pt / wt }
    }
}

fn circle_point(place: &Transform, a: f64, b: f64, t: f64) -> Vec3 {
    let (s, c) = t.sin_cos();
    place.point(v3(a * c, b * s, 0.0))
}

/// The circle through three points: centre, radius and the plane axes.
fn circle3(p1: Vec3, p2: Vec3, p3: Vec3) -> Option<(Vec3, f64, Vec3, Vec3)> {
    let a = p1 - p3;
    let b = p2 - p3;
    let axb = a.cross(b);
    let den = 2.0 * axb.length_squared();
    if den < 1e-24 {
        return None;
    }
    let c = p3 + (b * a.length_squared() - a * b.length_squared()).cross(axb) / den;
    let n = axb.normalized()?;
    let x = (p1 - c).normalized()?;
    Some((c, (p1 - c).length(), x, n.cross(x)))
}

/// Points of the arc from `p1` through `p2` to `p3`.
fn arc3(p1: Vec3, p2: Vec3, p3: Vec3, tol: &Tol, out: &mut Vec<Vec3>) {
    let Some((c, r, x, y)) = circle3(p1, p2, p3) else {
        out.push(p1);
        out.push(p3);
        return;
    };
    let angle = |p: Vec3| {
        let d = p - c;
        let a = d.dot(y).atan2(d.dot(x));
        if a < 0.0 { a + TAU } else { a }
    };
    let (a2, a3) = (angle(p2), angle(p3));
    // p1 is at angle 0; the arc goes anticlockwise (about n) if p2 comes
    // before p3, else clockwise.
    let sweep = if a2 <= a3 { a3 } else { a3 - TAU };
    let n = tol.arc_segments(r, sweep);
    for i in 0..=n {
        let t = sweep * i as f64 / n as f64;
        let (s, co) = t.sin_cos();
        out.push(if i == 0 {
            p1
        } else if i == n {
            p3
        } else {
            c + x * (r * co) + y * (r * s)
        });
    }
}

fn push(out: &mut Vec<Vec3>, p: Vec3) {
    if out.last().is_none_or(|q| (*q - p).length() > 1e-12) {
        out.push(p);
    }
}

impl Curve {
    /// The natural parameter range of a bounded curve.
    pub fn range(&self) -> (f64, f64) {
        match self {
            Curve::Line { .. } => (0.0, 1.0),
            Curve::Circle { .. } | Curve::Ellipse { .. } => (0.0, TAU),
            Curve::Polyline(p) => (0.0, p.len().saturating_sub(1) as f64),
            Curve::Indexed(s) => (0.0, s.len() as f64),
            Curve::BSpline(b) => b.range(),
            Curve::Composite(s) => (0.0, s.len() as f64),
            Curve::Trimmed { t1, t2, .. } => (*t1, *t2),
            Curve::Offset2D { basis, .. } | Curve::Offset3D { basis, .. } => basis.range(),
            Curve::Sampled(s) => (
                s.first().map_or(0.0, |p| p.0),
                s.last().map_or(0.0, |p| p.0),
            ),
        }
    }

    /// Internal parameters per parameter of the file: conics are kept in
    /// radians, the file gives them in its plane angle unit.
    fn param_scale(&self, angle_unit: f64) -> f64 {
        match self {
            Curve::Circle { .. } | Curve::Ellipse { .. } => angle_unit,
            Curve::Trimmed { basis, .. }
            | Curve::Offset2D { basis, .. }
            | Curve::Offset3D { basis, .. } => basis.param_scale(angle_unit),
            _ => 1.0,
        }
    }

    /// The internal parameter for a parameter of the file (ISO 10303-42):
    /// a composite curve runs through each segment over that segment's
    /// own parametric length, where internally each segment spans 1.
    pub fn from_file_param(&self, s: f64, angle_unit: f64) -> f64 {
        let Curve::Composite(segs) = self else {
            return s * self.param_scale(angle_unit);
        };
        let mut at = 0.0;
        for (i, (c, _)) in segs.iter().enumerate() {
            let (a, b) = c.range();
            let len = (b - a).abs() / c.param_scale(angle_unit);
            if s <= at + len || i + 1 == segs.len() {
                let f = if len > 0.0 { (s - at) / len } else { 0.0 };
                return (i as f64 + f.clamp(0.0, 1.0)).max(0.0);
            }
            at += len;
        }
        0.0
    }

    /// Whether the curve is closed (start = end).
    pub fn is_closed(&self, tol: &Tol) -> bool {
        let p = self.points(tol);
        match (p.first(), p.last()) {
            (Some(a), Some(b)) => p.len() > 2 && (*a - *b).length() < 1e-9,
            _ => false,
        }
    }

    /// The point at parameter `t`.
    pub fn eval(&self, t: f64) -> Vec3 {
        match self {
            Curve::Line { origin, dir } => *origin + *dir * t,
            Curve::Circle { place, radius } => circle_point(place, *radius, *radius, t),
            Curve::Ellipse { place, a, b } => circle_point(place, *a, *b, t),
            Curve::Polyline(p) => {
                if p.is_empty() {
                    return Vec3::ZERO;
                }
                let i = (t.floor().max(0.0) as usize).min(p.len().saturating_sub(2));
                let f = t - i as f64;
                p[i].lerp(*p.get(i + 1).unwrap_or(&p[i]), f)
            }
            Curve::Indexed(segs) => {
                if segs.is_empty() {
                    return Vec3::ZERO;
                }
                let i = (t.floor().max(0.0) as usize).min(segs.len() - 1);
                let f = (t - i as f64).clamp(0.0, 1.0);
                match &segs[i] {
                    Seg::Line(a, b) => a.lerp(*b, f),
                    Seg::Arc(a, m, b) => {
                        let mut pts = Vec::new();
                        let tol = Tol {
                            chord: 1e-6,
                            angle: 0.01,
                            max_circle: 4096,
                        };
                        arc3(*a, *m, *b, &tol, &mut pts);
                        let k = (f * (pts.len() - 1) as f64).round() as usize;
                        pts[k.min(pts.len() - 1)]
                    }
                }
            }
            Curve::BSpline(b) => b.eval(t),
            Curve::Composite(segs) => {
                if segs.is_empty() {
                    return Vec3::ZERO;
                }
                let i = (t.floor().max(0.0) as usize).min(segs.len() - 1);
                let f = (t - i as f64).clamp(0.0, 1.0);
                let (c, sense) = &segs[i];
                let (a, b) = c.range();
                let f = if *sense { f } else { 1.0 - f };
                c.eval(a + (b - a) * f)
            }
            Curve::Trimmed { basis, .. } => basis.eval(t),
            Curve::Offset2D { basis, distance } => {
                let p = basis.eval(t);
                let d = basis
                    .tangent(t)
                    .xy()
                    .perp()
                    .normalized()
                    .unwrap_or(Vec2::ZERO);
                p + d.to3(0.0) * *distance
            }
            Curve::Offset3D {
                basis,
                distance,
                ref_dir,
            } => {
                let p = basis.eval(t);
                let n = ref_dir
                    .cross(basis.tangent(t))
                    .normalized()
                    .unwrap_or(Vec3::ZERO);
                p + n * *distance
            }
            Curve::Sampled(s) => sampled_frame(s, t).t,
        }
    }

    /// The (unnormalised) tangent at `t`, by finite differences.
    pub fn tangent(&self, t: f64) -> Vec3 {
        if let Curve::Line { dir, .. } = self {
            return *dir;
        }
        let (a, b) = self.range();
        let h = ((b - a).abs() * 1e-6).max(1e-9);
        let (t0, t1) = ((t - h).max(a.min(b)), (t + h).min(a.max(b)));
        let d = self.eval(t1) - self.eval(t0);
        if d.length() < 1e-15 {
            return Vec3::X;
        }
        d / (t1 - t0)
    }

    /// The parameter of the point of the curve nearest to `p`.
    pub fn parameter_of(&self, p: Vec3) -> f64 {
        match self {
            Curve::Line { origin, dir } => {
                (p - *origin).dot(*dir) / dir.length_squared().max(1e-300)
            }
            Curve::Circle { place, .. } | Curve::Ellipse { place, .. } => {
                let inv = place.inverse().unwrap_or(Transform::IDENTITY);
                let q = inv.point(p);
                let (a, b) = match self {
                    Curve::Ellipse { a, b, .. } => (*a, *b),
                    _ => (1.0, 1.0),
                };
                let t = (q.y / b).atan2(q.x / a);
                if t < 0.0 { t + TAU } else { t }
            }
            _ => {
                // Search the sampled curve, then refine.
                let (a, b) = self.range();
                let n = 256;
                let mut best = (f64::INFINITY, a);
                for i in 0..=n {
                    let t = a + (b - a) * i as f64 / n as f64;
                    let d = (self.eval(t) - p).length_squared();
                    if d < best.0 {
                        best = (d, t);
                    }
                }
                let mut h = (b - a) / n as f64;
                let mut t = best.1;
                for _ in 0..40 {
                    let lo = (t - h).max(a.min(b));
                    let hi = (t + h).min(a.max(b));
                    let (dl, dh) = (
                        (self.eval(lo) - p).length_squared(),
                        (self.eval(hi) - p).length_squared(),
                    );
                    let dm = (self.eval(t) - p).length_squared();
                    if dl < dm && dl <= dh {
                        t = lo;
                    } else if dh < dm {
                        t = hi;
                    } else {
                        h *= 0.5;
                    }
                }
                t
            }
        }
    }

    /// The curve approximated by a polyline.
    pub fn points(&self, tol: &Tol) -> Vec<Vec3> {
        let (a, b) = self.range();
        self.points_between(a, b, tol)
    }

    /// The part between parameters `a` and `b` (towards `b`).
    pub fn points_between(&self, a: f64, b: f64, tol: &Tol) -> Vec<Vec3> {
        let mut out = Vec::new();
        match self {
            Curve::Line { .. } => {
                out.push(self.eval(a));
                out.push(self.eval(b));
            }
            Curve::Circle { radius, .. } => {
                let n = tol.arc_segments(*radius, b - a);
                for i in 0..=n {
                    out.push(self.eval(a + (b - a) * i as f64 / n as f64));
                }
            }
            Curve::Ellipse { a: ra, b: rb, .. } => {
                let n = tol.arc_segments(ra.max(*rb), b - a);
                for i in 0..=n {
                    out.push(self.eval(a + (b - a) * i as f64 / n as f64));
                }
            }
            Curve::Polyline(p) => {
                let forward = b >= a;
                let (lo, hi) = if forward { (a, b) } else { (b, a) };
                let mut pts = vec![self.eval(lo)];
                let mut i = lo.floor() + 1.0;
                while i < hi - 1e-12 {
                    pts.push(p[(i as usize).min(p.len() - 1)]);
                    i += 1.0;
                }
                pts.push(self.eval(hi));
                if !forward {
                    pts.reverse();
                }
                for q in pts {
                    push(&mut out, q);
                }
            }
            Curve::Indexed(segs) => {
                let forward = b >= a;
                let (lo, hi) = if forward { (a, b) } else { (b, a) };
                let mut pts = Vec::new();
                for (i, s) in segs.iter().enumerate() {
                    let (s0, s1) = (i as f64, i as f64 + 1.0);
                    if s1 <= lo + 1e-12 || s0 >= hi - 1e-12 {
                        continue;
                    }
                    let mut seg = Vec::new();
                    match s {
                        Seg::Line(p, q) => {
                            seg.push(*p);
                            seg.push(*q);
                        }
                        Seg::Arc(p, m, q) => arc3(*p, *m, *q, tol, &mut seg),
                    }
                    // Whole segments only; partial ones by interpolation.
                    let f0 = (lo - s0).max(0.0);
                    let f1 = (hi - s0).min(1.0);
                    if f0 > 1e-12 || f1 < 1.0 - 1e-12 {
                        let n = seg.len() - 1;
                        let k0 = (f0 * n as f64).floor() as usize;
                        let k1 = ((f1 * n as f64).ceil() as usize).min(n);
                        let at = |f: f64| {
                            let x = f * n as f64;
                            let k = (x.floor() as usize).min(n.saturating_sub(1));
                            seg[k].lerp(seg[(k + 1).min(n)], x - k as f64)
                        };
                        let mut part = vec![at(f0)];
                        part.extend_from_slice(&seg[(k0 + 1).min(n)..k1]);
                        part.push(at(f1));
                        seg = part;
                    }
                    for q in seg {
                        push(&mut pts, q);
                    }
                }
                if !forward {
                    pts.reverse();
                }
                out = pts;
            }
            Curve::BSpline(bs) => {
                let forward = b >= a;
                let (lo, hi) = if forward { (a, b) } else { (b, a) };
                // Distinct knots inside the range, each span subdivided.
                let mut ts = vec![lo];
                let mut spans: Vec<f64> = bs
                    .knots
                    .iter()
                    .copied()
                    .filter(|k| *k > lo + 1e-12 && *k < hi - 1e-12)
                    .collect();
                spans.dedup_by(|x, y| (*x - *y).abs() < 1e-12);
                ts.extend(spans);
                ts.push(hi);
                let mut pts = Vec::new();
                for w in ts.windows(2) {
                    let (t0, t1) = (w[0], w[1]);
                    // Subdivide until the chord error is small enough.
                    let n = adaptive_count(|t| bs.eval(t), t0, t1, tol);
                    for i in 0..n {
                        push(&mut pts, bs.eval(t0 + (t1 - t0) * i as f64 / n as f64));
                    }
                }
                push(&mut pts, bs.eval(hi));
                if !forward {
                    pts.reverse();
                }
                out = pts;
            }
            Curve::Composite(segs) => {
                let forward = b >= a;
                let (lo, hi) = if forward { (a, b) } else { (b, a) };
                let mut pts = Vec::new();
                for (i, (c, sense)) in segs.iter().enumerate() {
                    let (s0, s1) = (i as f64, i as f64 + 1.0);
                    if s1 <= lo + 1e-12 || s0 >= hi - 1e-12 {
                        continue;
                    }
                    let f0 = (lo - s0).clamp(0.0, 1.0);
                    let f1 = (hi - s0).clamp(0.0, 1.0);
                    let (ca, cb) = c.range();
                    let map = |f: f64| {
                        let f = if *sense { f } else { 1.0 - f };
                        ca + (cb - ca) * f
                    };
                    for q in c.points_between(map(f0), map(f1), tol) {
                        push(&mut pts, q);
                    }
                }
                if !forward {
                    pts.reverse();
                }
                out = pts;
            }
            Curve::Trimmed { basis, .. } => {
                out = basis.points_between(a, b, tol);
            }
            Curve::Offset2D { basis, distance } => {
                let base = basis.points_between(a, b, tol);
                out = offset_polyline(&base, *distance, Vec3::Z);
            }
            Curve::Offset3D {
                basis,
                distance,
                ref_dir,
            } => {
                let base = basis.points_between(a, b, tol);
                out = offset_polyline(&base, *distance, *ref_dir);
            }
            Curve::Sampled(s) => {
                let forward = b >= a;
                let (lo, hi) = if forward { (a, b) } else { (b, a) };
                let mut pts = vec![sampled_frame(s, lo).t];
                for (t, f) in s {
                    if *t > lo + 1e-9 && *t < hi - 1e-9 {
                        pts.push(f.t);
                    }
                }
                pts.push(sampled_frame(s, hi).t);
                if !forward {
                    pts.reverse();
                }
                for q in pts {
                    push(&mut out, q);
                }
            }
        }
        out
    }

    /// The approximate length of the curve.
    pub fn length(&self, tol: &Tol) -> f64 {
        self.points(tol)
            .windows(2)
            .map(|w| (w[1] - w[0]).length())
            .sum()
    }
}

/// The frame at `t` along a sampled curve. The position follows the
/// cubic through the two samples around `t` with their tangents (the x
/// axes of the frames), so that a point between samples stays on a curved
/// path far closer than the chord; the axes are interpolated linearly.
pub fn sampled_frame(s: &[(f64, Transform)], t: f64) -> Transform {
    if s.is_empty() {
        return Transform::IDENTITY;
    }
    let i = s.partition_point(|(u, _)| *u <= t);
    if i == 0 {
        return s[0].1;
    }
    if i >= s.len() {
        return s[s.len() - 1].1;
    }
    let (u0, f0) = &s[i - 1];
    let (u1, f1) = &s[i];
    let f = if (u1 - u0).abs() < 1e-15 {
        0.0
    } else {
        (t - u0) / (u1 - u0)
    };
    Transform {
        x: f0.x.lerp(f1.x, f).normalized().unwrap_or(f0.x),
        y: f0.y.lerp(f1.y, f).normalized().unwrap_or(f0.y),
        z: f0.z.lerp(f1.z, f).normalized().unwrap_or(f0.z),
        t: hermite(f0, f1, f),
    }
}

/// The point at `f` (0 to 1) of the cubic from `a.t` to `b.t` leaving
/// along `a.x` and arriving along `b.x`, with tangents as long as the
/// chord; the straight chord where the axes do not run along it.
fn hermite(a: &Transform, b: &Transform, f: f64) -> Vec3 {
    let chord = b.t - a.t;
    let len = chord.length();
    if len < 1e-12 || a.x.dot(chord) <= 0.0 || b.x.dot(chord) <= 0.0 {
        return a.t.lerp(b.t, f);
    }
    let (f2, f3) = (f * f, f * f * f);
    let h00 = 2.0 * f3 - 3.0 * f2 + 1.0;
    let h10 = f3 - 2.0 * f2 + f;
    let h01 = -2.0 * f3 + 3.0 * f2;
    let h11 = f3 - f2;
    a.t * h00 + a.x * (h10 * len) + b.t * h01 + b.x * (h11 * len)
}

/// Segments needed between `t0` and `t1` so that the chord error stays
/// within the tolerance (estimated from the midpoint deviations).
fn adaptive_count(f: impl Fn(f64) -> Vec3, t0: f64, t1: f64, tol: &Tol) -> usize {
    let mut n = 4usize;
    while n < 1024 {
        let mut worst: f64 = 0.0;
        let mut turn: f64 = 0.0;
        for i in 0..n {
            let a = f(t0 + (t1 - t0) * i as f64 / n as f64);
            let b = f(t0 + (t1 - t0) * (i + 1) as f64 / n as f64);
            let m = f(t0 + (t1 - t0) * (i as f64 + 0.5) / n as f64);
            let ab = b - a;
            let l = ab.length();
            let dev = if l < 1e-15 {
                (m - a).length()
            } else {
                ((m - a).cross(ab)).length() / l
            };
            worst = worst.max(dev);
            if let (Some(u), Some(v)) = ((m - a).normalized(), (b - m).normalized()) {
                turn = turn.max(u.dot(v).clamp(-1.0, 1.0).acos());
            }
        }
        if worst <= tol.chord && turn <= tol.angle {
            break;
        }
        n *= 2;
    }
    n
}

/// A polyline offset by `d` towards `up × tangent` (left in the xy plane).
fn offset_polyline(p: &[Vec3], d: f64, up: Vec3) -> Vec<Vec3> {
    if p.len() < 2 || d == 0.0 {
        return p.to_vec();
    }
    let normal = |a: Vec3, b: Vec3| up.cross(b - a).normalized().unwrap_or(Vec3::ZERO);
    let closed = (p[0] - p[p.len() - 1]).length() < 1e-9 && p.len() > 3;
    let n = p.len();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let prev = if i > 0 {
            Some(normal(p[i - 1], p[i]))
        } else if closed {
            Some(normal(p[n - 2], p[n - 1]))
        } else {
            None
        };
        let next = if i + 1 < n {
            Some(normal(p[i], p[i + 1]))
        } else if closed {
            Some(normal(p[0], p[1]))
        } else {
            None
        };
        let off = match (prev, next) {
            (Some(a), Some(b)) => {
                let m = (a + b).normalized().unwrap_or(a);
                let c = m.dot(a).max(0.2);
                m * (d / c)
            }
            (Some(a), None) | (None, Some(a)) => a * d,
            (None, None) => Vec3::ZERO,
        };
        out.push(p[i] + off);
    }
    out
}

impl Engine<'_> {
    pub(crate) fn tol(&self) -> Tol {
        Tol {
            chord: self.options.chord_tolerance,
            angle: self.options.angle_tolerance,
            max_circle: self.options.max_circle_segments,
        }
    }

    /// The points of a point list (`IfcCartesianPointList2D/3D`).
    pub fn point_list(&self, inst: &Inst) -> Result<Vec<Vec3>, GeomError> {
        let s = self.units.length;
        let mut out = Vec::new();
        for p in list(self.r.attr(inst, "CoordList")) {
            let c = list(p);
            let n = |i: usize| c.get(i).and_then(number).unwrap_or(0.0);
            let q = v3(n(0), n(1), n(2)) * s;
            if !q.is_finite() {
                return Err(GeomError::at(
                    inst.id,
                    "a coordinate is not a finite number",
                ));
            }
            out.push(q);
        }
        Ok(out)
    }

    /// A curve from its instance.
    pub fn curve(&self, inst: &Inst) -> Result<Curve, GeomError> {
        self.curve_depth(inst, 0)
    }

    pub(crate) fn curve_depth(&self, inst: &Inst, depth: u32) -> Result<Curve, GeomError> {
        if depth > 64 {
            return Err(GeomError::at(inst.id, "curves are nested too deeply"));
        }
        let r = &self.r;
        if r.is(inst, "IfcPolyline") {
            let pts = r
                .insts(inst, "Points")?
                .iter()
                .map(|p| self.point(p))
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(Curve::Polyline(pts));
        }
        if r.is(inst, "IfcIndexedPolyCurve") {
            return self.indexed_poly_curve(inst);
        }
        if r.is(inst, "IfcLine") {
            let origin = self.point(&*r.need_inst(inst, "Pnt")?)?;
            let v = r.need_inst(inst, "Dir")?;
            let d = self.direction(&*r.need_inst(&v, "Orientation")?)?;
            let m = r.opt_f64(&v, "Magnitude").unwrap_or(1.0) * self.units.length;
            return Ok(Curve::Line { origin, dir: d * m });
        }
        if r.is(inst, "IfcCircle") {
            let place = self.axis_placement(&*r.need_inst(inst, "Position")?)?;
            let radius = r.need_f64(inst, "Radius")? * self.units.length;
            return Ok(Curve::Circle { place, radius });
        }
        if r.is(inst, "IfcEllipse") {
            let place = self.axis_placement(&*r.need_inst(inst, "Position")?)?;
            let a = r.need_f64(inst, "SemiAxis1")? * self.units.length;
            let b = r.need_f64(inst, "SemiAxis2")? * self.units.length;
            return Ok(Curve::Ellipse { place, a, b });
        }
        if r.is(inst, "IfcTrimmedCurve") {
            return self.trimmed_curve(inst, depth);
        }
        if r.is(inst, "IfcCompositeCurve")
            && !r.is(inst, "IfcGradientCurve")
            && !r.is(inst, "IfcSegmentedReferenceCurve")
        {
            let all_segments = r.insts(inst, "Segments")?;
            if !all_segments.is_empty() && all_segments.iter().all(|s| r.is(s, "IfcCurveSegment")) {
                return self.alignment_curve(inst);
            }
            let mut segs = Vec::new();
            for s in r.insts(inst, "Segments")? {
                if r.is(&s, "IfcCompositeCurveSegment") {
                    let sense = boolean(r.attr(&s, "SameSense")).unwrap_or(true);
                    let parent = r.need_inst(&s, "ParentCurve")?;
                    segs.push((self.curve_depth(&parent, depth + 1)?, sense));
                } else if r.is(&s, "IfcCurveSegment") {
                    segs.push((self.curve_segment(&s)?, true));
                } else {
                    return Err(GeomError::at(
                        s.id,
                        format!("{} is not a supported segment", r.name_of(&s)),
                    ));
                }
            }
            return Ok(Curve::Composite(segs));
        }
        if r.is(inst, "IfcGradientCurve") || r.is(inst, "IfcSegmentedReferenceCurve") {
            return self.alignment_curve(inst);
        }
        if r.is(inst, "IfcCurveSegment") {
            return self.curve_segment(inst);
        }
        if r.is(inst, "IfcBSplineCurve") {
            return self.bspline_curve(inst);
        }
        if r.is(inst, "IfcOffsetCurve2D") {
            let basis = r.need_inst(inst, "BasisCurve")?;
            let distance = r.need_f64(inst, "Distance")? * self.units.length;
            return Ok(Curve::Offset2D {
                basis: Box::new(self.curve_depth(&basis, depth + 1)?),
                distance,
            });
        }
        if r.is(inst, "IfcOffsetCurve3D") {
            let basis = r.need_inst(inst, "BasisCurve")?;
            let distance = r.need_f64(inst, "Distance")? * self.units.length;
            let ref_dir = self.direction(&*r.need_inst(inst, "RefDirection")?)?;
            return Ok(Curve::Offset3D {
                basis: Box::new(self.curve_depth(&basis, depth + 1)?),
                distance,
                ref_dir,
            });
        }
        if r.is(inst, "IfcSurfaceCurve") {
            // Intersection and seam curves too: their 3D curve (the
            // curves on the surfaces only restate it).
            return self.curve_depth(&*r.need_inst(inst, "Curve3D")?, depth + 1);
        }
        if r.is(inst, "IfcPcurve") {
            return self.pcurve(inst, depth);
        }
        if r.is(inst, "IfcOffsetCurveByDistances")
            || r.is(inst, "IfcPolynomialCurve")
            || r.is(inst, "IfcClothoid")
            || r.is(inst, "IfcSpiral")
        {
            return self.alignment_curve(inst);
        }
        Err(GeomError::at(
            inst.id,
            format!("{} is not a supported curve", r.name_of(inst)),
        ))
    }

    fn indexed_poly_curve(&self, inst: &Inst) -> Result<Curve, GeomError> {
        let r = &self.r;
        let pts = self.point_list(&*r.need_inst(inst, "Points")?)?;
        let at = |i: f64| -> Result<Vec3, GeomError> {
            let k = i as usize;
            if i < 1.0 || k > pts.len() {
                return Err(GeomError::at(
                    inst.id,
                    format!("index {i} is outside the point list"),
                ));
            }
            Ok(pts[k - 1])
        };
        let segments = list(r.attr(inst, "Segments"));
        if segments.is_empty() {
            return Ok(Curve::Polyline(pts.clone()));
        }
        let mut segs = Vec::new();
        for s in segments {
            let idx: Vec<f64> = list(s).iter().filter_map(number).collect();
            let arc = type_name(s).is_some_and(|t| t.eq_ignore_ascii_case("IFCARCINDEX"));
            if arc {
                if idx.len() != 3 {
                    return Err(GeomError::at(inst.id, "an arc index needs 3 points"));
                }
                segs.push(Seg::Arc(at(idx[0])?, at(idx[1])?, at(idx[2])?));
            } else {
                for w in idx.windows(2) {
                    segs.push(Seg::Line(at(w[0])?, at(w[1])?));
                }
            }
        }
        Ok(Curve::Indexed(segs))
    }

    fn trimmed_curve(&self, inst: &Inst, depth: u32) -> Result<Curve, GeomError> {
        let r = &self.r;
        let basis = self.curve_depth(&*r.need_inst(inst, "BasisCurve")?, depth + 1)?;
        let sense = boolean(r.attr(inst, "SenseAgreement")).unwrap_or(true);
        let prefer_param = item(r.attr(inst, "MasterRepresentation")) == Some("PARAMETER");
        let conic = matches!(basis, Curve::Circle { .. } | Curve::Ellipse { .. });
        let trim = |name: &str| -> Result<f64, GeomError> {
            let mut param = None;
            let mut cart = None;
            for v in list(r.attr(inst, name)) {
                if let Some(id) = crate::access::reference(v) {
                    cart = Some(self.point_id(id)?);
                } else if let Some(x) = number(v) {
                    // Angles of conics are in the plane angle unit; others
                    // are lengths (lines) or plain parameters.
                    param = Some(if conic { x * self.units.angle } else { x });
                }
            }
            match (param, cart) {
                (Some(p), Some(_)) if prefer_param => Ok(p),
                (_, Some(c)) => Ok(basis.parameter_of(c)),
                (Some(p), None) => Ok(p),
                (None, None) => Err(GeomError::at(inst.id, format!("{name} gives no trimming"))),
            }
        };
        let (mut t1, mut t2) = (trim("Trim1")?, trim("Trim2")?);
        // Polylines go one parameter per segment (ISO 10303-42); values
        // beyond the last segment were meant as lengths along the line.
        if let Curve::Polyline(p) = &basis {
            let n = p.len().saturating_sub(1) as f64;
            let outside = |t: f64| !(-1e-9..=n + 1e-9).contains(&t);
            if outside(t1) || outside(t2) {
                let at_length = |l: f64| -> f64 {
                    let mut walked = 0.0;
                    for (i, w) in p.windows(2).enumerate() {
                        let d = (w[1] - w[0]).length();
                        if l <= walked + d || i + 2 == p.len() {
                            return i as f64
                                + if d > 0.0 {
                                    ((l - walked) / d).clamp(0.0, 1.0)
                                } else {
                                    0.0
                                };
                        }
                        walked += d;
                    }
                    0.0
                };
                t1 = at_length(t1);
                t2 = at_length(t2);
            }
        }
        if conic {
            // Conics are periodic: go the right way round.
            if sense {
                while t2 <= t1 + 1e-12 {
                    t2 += TAU;
                }
            } else {
                while t2 >= t1 - 1e-12 {
                    t2 -= TAU;
                }
            }
            if (t2 - t1).abs() > TAU + 1e-9 {
                t2 = t1 + TAU * (t2 - t1).signum();
            }
        } else if !sense && t1 < t2 {
            // Against the basis' direction: from the higher trim down to
            // the lower one (a curve that is not periodic cannot go round
            // from `t1` down to a higher `t2`).
            std::mem::swap(&mut t1, &mut t2);
        }
        Ok(Curve::Trimmed {
            basis: Box::new(basis),
            t1,
            t2,
            sense,
        })
    }

    fn bspline_curve(&self, inst: &Inst) -> Result<Curve, GeomError> {
        let r = &self.r;
        let degree = r.need_f64(inst, "Degree")? as usize;
        let points = r
            .insts(inst, "ControlPointsList")?
            .iter()
            .map(|p| self.point(p))
            .collect::<Result<Vec<_>, _>>()?;
        if degree == 0 || points.len() <= degree {
            return Err(GeomError::at(
                inst.id,
                "a B-spline needs more control points than its degree",
            ));
        }
        let weights = if r.has_attr(inst, "WeightsData") {
            let w: Vec<f64> = list(r.attr(inst, "WeightsData"))
                .iter()
                .filter_map(number)
                .collect();
            (w.len() == points.len()).then_some(w)
        } else {
            None
        };
        let knots = if r.has_attr(inst, "Knots") {
            let mult: Vec<usize> = list(r.attr(inst, "KnotMultiplicities"))
                .iter()
                .filter_map(number)
                .map(|m| m as usize)
                .collect();
            let k: Vec<f64> = list(r.attr(inst, "Knots"))
                .iter()
                .filter_map(number)
                .collect();
            let mut knots = Vec::new();
            for (k, m) in k.iter().zip(&mult) {
                for _ in 0..*m {
                    knots.push(*k);
                }
            }
            knots
        } else if r.is(inst, "IfcBezierCurve") {
            bezier_knots(points.len(), degree)
        } else {
            uniform_knots(points.len(), degree)
        };
        if knots.len() != points.len() + degree + 1 {
            return Err(GeomError::at(
                inst.id,
                "the knots do not match the control points",
            ));
        }
        Ok(Curve::BSpline(BSpline {
            degree,
            points,
            weights,
            knots,
        }))
    }

    /// The points of a 2D curve approximated by a polyline.
    pub(crate) fn curve_points_2d(&self, inst: &Inst) -> Result<Vec<Vec2>, GeomError> {
        let c = self.curve(inst)?;
        Ok(c.points(&self.tol()).into_iter().map(Vec3::xy).collect())
    }
}

/// A clamped uniform knot vector.
/// The knots of a Bézier curve (IFC2x3 `IfcBezierCurve`, ISO 10303-42):
/// pieces of `degree + 1` control points sharing their ends, each over one
/// unit of parameter. A count that makes no whole pieces is read as one
/// clamped curve.
pub fn bezier_knots(n: usize, degree: usize) -> Vec<f64> {
    if degree == 0 || n <= degree || (n - 1) % degree != 0 {
        return uniform_knots(n, degree);
    }
    let pieces = (n - 1) / degree;
    let mut k = vec![0.0; degree + 1];
    for i in 1..pieces {
        k.extend(std::iter::repeat_n(i as f64, degree));
    }
    k.extend(std::iter::repeat_n(pieces as f64, degree + 1));
    k
}

pub fn uniform_knots(n: usize, degree: usize) -> Vec<f64> {
    let mut k = vec![0.0; degree + 1];
    let inner = n - degree - 1;
    for i in 1..=inner {
        k.push(i as f64);
    }
    k.extend(std::iter::repeat_n((inner + 1) as f64, degree + 1));
    k
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOL: Tol = Tol {
        chord: 1e-4,
        angle: 0.1,
        max_circle: 1024,
    };

    #[test]
    fn arc_through_three_points() {
        let mut pts = Vec::new();
        arc3(
            v3(1.0, 0.0, 0.0),
            v3(0.0, 1.0, 0.0),
            v3(-1.0, 0.0, 0.0),
            &TOL,
            &mut pts,
        );
        for p in &pts {
            assert!((p.length() - 1.0).abs() < 1e-9);
            assert!(p.y >= -1e-12, "upper half: {p:?}");
        }
        // Clockwise through the lower half.
        let mut pts = Vec::new();
        arc3(
            v3(1.0, 0.0, 0.0),
            v3(0.0, -1.0, 0.0),
            v3(-1.0, 0.0, 0.0),
            &TOL,
            &mut pts,
        );
        assert!(pts.iter().all(|p| p.y <= 1e-12));
    }

    #[test]
    fn bezier_pieces_share_their_ends() {
        assert_eq!(
            bezier_knots(7, 3),
            vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 2.0, 2.0, 2.0, 2.0]
        );
        // Two cubic pieces: the curve passes through the shared point.
        let b = BSpline {
            degree: 3,
            points: (0..7).map(|i| v3(i as f64, (i % 3) as f64, 0.0)).collect(),
            weights: None,
            knots: bezier_knots(7, 3),
        };
        assert!((b.eval(1.0) - v3(3.0, 0.0, 0.0)).length() < 1e-12);
    }

    #[test]
    fn bspline_is_a_quarter_circle_when_rational() {
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let b = BSpline {
            degree: 2,
            points: vec![v3(1.0, 0.0, 0.0), v3(1.0, 1.0, 0.0), v3(0.0, 1.0, 0.0)],
            weights: Some(vec![1.0, w, 1.0]),
            knots: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        };
        for i in 0..=10 {
            let p = b.eval(i as f64 / 10.0);
            assert!((p.length() - 1.0).abs() < 1e-12);
        }
    }

    #[test]
    fn composite_and_reverse() {
        let a = Curve::Polyline(vec![v3(0.0, 0.0, 0.0), v3(1.0, 0.0, 0.0)]);
        let b = Curve::Polyline(vec![v3(1.0, 1.0, 0.0), v3(1.0, 0.0, 0.0)]);
        let c = Curve::Composite(vec![(a, true), (b, false)]);
        let p = c.points(&TOL);
        assert_eq!(
            p,
            vec![v3(0.0, 0.0, 0.0), v3(1.0, 0.0, 0.0), v3(1.0, 1.0, 0.0)]
        );
    }
}
