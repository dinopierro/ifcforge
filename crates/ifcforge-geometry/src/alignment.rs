// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! IFC4.3 alignments: curve segments with their transition curves
//! (clothoids, polynomial, sine and cosine spirals), gradient and segmented
//! reference curves, offset curves, positions along curves, linear
//! placements and solids swept along them.
//!
//! Alignment curves become [`Curve::Sampled`]: frames along the curve
//! parameterised by the distance along the horizontal curve, each with x
//! along the tangent, y to the left (horizontal) and z up (in the vertical
//! plane of the tangent).

use std::f64::consts::TAU;
use std::rc::Rc;

use crate::access::{Inst, list, number, type_name};
use crate::curve::{Curve, sampled_frame};
use crate::math::{Transform, Vec3, v3};
use crate::mesh::Mesh;
use crate::placement::build_axes;
use crate::profile::Profile;
use crate::solid::{Ring3, loft, place_profile, sweep_frames};
use crate::{Engine, GeomError};

/// 5-point Gauss-Legendre nodes and weights on [-1, 1].
const GL: [(f64, f64); 5] = [
    (0.0, 0.568_888_888_888_888_9),
    (-0.538_469_310_105_683_1, 0.478_628_670_499_366_5),
    (0.538_469_310_105_683_1, 0.478_628_670_499_366_5),
    (-0.906_179_845_938_664, 0.236_926_885_056_189_1),
    (0.906_179_845_938_664, 0.236_926_885_056_189_1),
];

/// A heading function along the arc length.
type Heading = Box<dyn Fn(f64) -> f64>;

/// A frame with x along `tangent`, z up in its vertical plane, y left.
pub(crate) fn frame_of(point: Vec3, tangent: Vec3) -> Transform {
    let x = tangent.normalized().unwrap_or(Vec3::X);
    let z = (Vec3::Z - x * x.z)
        .normalized()
        .unwrap_or_else(|| x.any_perpendicular());
    Transform {
        x,
        y: z.cross(x),
        z,
        t: point,
    }
}

/// `∫ (cos θ, sin θ)` from `a` to `b`, accurate for headings that turn.
fn integrate(theta: &dyn Fn(f64) -> f64, a: f64, b: f64) -> (f64, f64) {
    if (b - a).abs() < 1e-15 {
        return (0.0, 0.0);
    }
    let turn = (theta(b) - theta(a)).abs() + (theta((a + b) / 2.0) - theta(a)).abs();
    let n =
        ((turn / 0.05).ceil() as usize + ((b - a).abs() / 5.0).ceil() as usize).clamp(1, 100_000);
    let h = (b - a) / n as f64;
    let (mut x, mut y) = (0.0, 0.0);
    for i in 0..n {
        let m = a + h * (i as f64 + 0.5);
        for (t, w) in GL {
            let th = theta(m + t * h / 2.0);
            x += w * th.cos() * h / 2.0;
            y += w * th.sin() * h / 2.0;
        }
    }
    (x, y)
}

/// Terms of a polynomial spiral: heading `Σ sign(Aᵢ) sⁱ⁺¹ / ((i+1)|Aᵢ|ⁱ⁺¹)`
/// plus `s / A₀`.
fn polynomial_heading(a0: Option<f64>, terms: Vec<(usize, f64)>) -> Heading {
    Box::new(move |s| {
        let mut th = a0.filter(|a| *a != 0.0).map_or(0.0, |a| s / a);
        for (i, a) in &terms {
            if *a != 0.0 {
                let k = (*i + 1) as i32;
                th += a.signum() * s.powi(k) / (k as f64 * a.abs().powi(k));
            }
        }
        th
    })
}

/// A parent curve of a curve segment, evaluated by its measure.
enum Parent {
    Line { p: Vec3, d: Vec3 },
    Circle { place: Transform, r: f64 },
    Spiral { place: Transform, theta: Heading },
    Polynomial { place: Transform, c: [Vec<f64>; 3] },
    Other(Curve),
}

impl Parent {
    /// Point and unit tangent at measure `s`.
    fn eval(&self, s: f64) -> (Vec3, Vec3) {
        match self {
            Parent::Line { p, d } => (*p + *d * s, *d),
            Parent::Circle { place, r } => {
                let a = s / r;
                let (sn, cs) = a.sin_cos();
                (
                    place.point(v3(r * cs, r * sn, 0.0)),
                    place
                        .vector(v3(-sn, cs, 0.0))
                        .normalized()
                        .unwrap_or(Vec3::X),
                )
            }
            Parent::Spiral { place, theta } => {
                let (x, y) = integrate(theta.as_ref(), 0.0, s);
                let th = theta(s);
                (
                    place.point(v3(x, y, 0.0)),
                    place
                        .vector(v3(th.cos(), th.sin(), 0.0))
                        .normalized()
                        .unwrap_or(Vec3::X),
                )
            }
            Parent::Polynomial { place, c } => {
                let ev = |k: &Vec<f64>, u: f64| k.iter().rev().fold(0.0, |acc, a| acc * u + a);
                let dv = |k: &Vec<f64>, u: f64| {
                    k.iter()
                        .enumerate()
                        .skip(1)
                        .map(|(i, a)| i as f64 * a * u.powi(i as i32 - 1))
                        .sum::<f64>()
                };
                let p = v3(ev(&c[0], s), ev(&c[1], s), ev(&c[2], s));
                let d = v3(dv(&c[0], s), dv(&c[1], s), dv(&c[2], s));
                (
                    place.point(p),
                    place.vector(d).normalized().unwrap_or(place.x),
                )
            }
            Parent::Other(c) => (c.eval(s), c.tangent(s).normalized().unwrap_or(Vec3::X)),
        }
    }

    /// Samples between `s0` and `s1` within the tolerances.
    fn samples(&self, s0: f64, s1: f64, tol: &crate::curve::Tol) -> Vec<f64> {
        let len = (s1 - s0).abs();
        let n = match self {
            Parent::Line { .. } => 1,
            Parent::Circle { r, .. } => tol.arc_segments(*r, len / r),
            Parent::Spiral { theta, .. } => {
                // Turning and curvature decide the steps.
                let k = 16usize;
                let mut turn: f64 = 0.0;
                let mut kmax: f64 = 0.0;
                for i in 0..k {
                    let a = s0 + (s1 - s0) * i as f64 / k as f64;
                    let b = s0 + (s1 - s0) * (i + 1) as f64 / k as f64;
                    let d = (theta(b) - theta(a)).abs();
                    turn += d;
                    if (b - a).abs() > 0.0 {
                        kmax = kmax.max(d / (b - a).abs());
                    }
                }
                let by_angle = (turn / tol.angle.max(1e-3)).ceil() as usize;
                let by_chord = if kmax > 0.0 {
                    (len / (8.0 * tol.chord / kmax).sqrt()).ceil() as usize
                } else {
                    1
                };
                by_angle.max(by_chord)
            }
            Parent::Polynomial { .. } | Parent::Other(_) => {
                // Turning of the tangent and length decide the steps.
                let k = 64usize;
                let mut turn: f64 = 0.0;
                let mut kmax: f64 = 0.0;
                let mut arc = 0.0;
                for i in 0..k {
                    let a = s0 + (s1 - s0) * i as f64 / k as f64;
                    let b = s0 + (s1 - s0) * (i + 1) as f64 / k as f64;
                    let ((pa, ta), (pb, tb)) = (self.eval(a), self.eval(b));
                    let d = ta.dot(tb).clamp(-1.0, 1.0).acos();
                    let l = (pb - pa).length();
                    turn += d;
                    arc += l;
                    if l > 0.0 {
                        kmax = kmax.max(d / l);
                    }
                }
                let by_angle = (turn / tol.angle.max(1e-3)).ceil() as usize;
                let by_chord = if kmax > 0.0 {
                    (arc / (8.0 * tol.chord / kmax).sqrt()).ceil() as usize
                } else {
                    1
                };
                by_angle.max(by_chord).max((len / 0.5).ceil() as usize)
            }
        };
        let n = n.clamp(1, 1 << 16);
        (0..=n)
            .map(|i| s0 + (s1 - s0) * i as f64 / n as f64)
            .collect()
    }
}

/// The value of a curve measure (`IfcLengthMeasure` or
/// `IfcParameterValue`), and whether it is a length.
fn measure(v: &ifcforge_model::Value) -> (Option<f64>, bool) {
    let is_param = type_name(v).is_some_and(|t| t.eq_ignore_ascii_case("IFCPARAMETERVALUE"));
    (number(v), !is_param)
}

impl Engine<'_> {
    fn parent(&self, inst: &Inst, length: f64) -> Result<Parent, GeomError> {
        let r = &self.r;
        let place = || -> Result<Transform, GeomError> { self.opt_placement(inst, "Position") };
        if r.is(inst, "IfcLine") {
            let p = self.point(&*r.need_inst(inst, "Pnt")?)?;
            let v = r.need_inst(inst, "Dir")?;
            let d = self.direction(&*r.need_inst(&v, "Orientation")?)?;
            return Ok(Parent::Line { p, d });
        }
        if r.is(inst, "IfcCircle") {
            let r0 = r.need_f64(inst, "Radius")? * self.units.length;
            if r0 <= 0.0 {
                return Err(GeomError::at(inst.id, "the radius is not positive"));
            }
            return Ok(Parent::Circle {
                place: place()?,
                r: r0,
            });
        }
        let s = self.units.length;
        let opt = |name: &str| r.opt_f64(inst, name).map(|v| v * s);
        if r.is(inst, "IfcClothoid") {
            let a = r.need_f64(inst, "ClothoidConstant")? * s;
            return Ok(Parent::Spiral {
                place: place()?,
                theta: polynomial_heading(None, vec![(1, a)]),
            });
        }
        if r.is(inst, "IfcSecondOrderPolynomialSpiral")
            || r.is(inst, "IfcSeventhOrderPolynomialSpiral")
            || r.is(inst, "IfcThirdOrderPolynomialSpiral")
        {
            let names = [
                (1, "LinearTerm"),
                (2, "QuadraticTerm"),
                (3, "CubicTerm"),
                (4, "QuarticTerm"),
                (5, "QuinticTerm"),
                (6, "SexticTerm"),
                (7, "SepticTerm"),
            ];
            let terms = names
                .iter()
                .filter_map(|(i, n)| opt(n).map(|a| (*i, a)))
                .collect();
            return Ok(Parent::Spiral {
                place: place()?,
                theta: polynomial_heading(opt("ConstantTerm"), terms),
            });
        }
        if r.is(inst, "IfcSineSpiral") {
            let (a0, a1) = (opt("ConstantTerm"), opt("LinearTerm"));
            let a2 = r.need_f64(inst, "SineTerm")? * s;
            let l = length.abs().max(1e-12);
            return Ok(Parent::Spiral {
                place: place()?,
                theta: Box::new(move |s| {
                    let mut th = a0.filter(|a| *a != 0.0).map_or(0.0, |a| s / a);
                    if let Some(a1) = a1.filter(|a| *a != 0.0) {
                        th += 0.5 * a1.signum() * (s / a1).powi(2);
                    }
                    th - l / (TAU * a2) * ((TAU / l * s).cos() - 1.0)
                }),
            });
        }
        if r.is(inst, "IfcCosineSpiral") {
            let a0 = opt("ConstantTerm");
            let a1 = r.need_f64(inst, "CosineTerm")? * s;
            let l = length.abs().max(1e-12);
            return Ok(Parent::Spiral {
                place: place()?,
                theta: Box::new(move |s| {
                    let th = a0.filter(|a| *a != 0.0).map_or(0.0, |a| s / a);
                    th + l / (std::f64::consts::PI * a1) * (std::f64::consts::PI / l * s).sin()
                }),
            });
        }
        if r.is(inst, "IfcPolynomialCurve") {
            let co = |name: &str| -> Vec<f64> {
                list(r.attr(inst, name))
                    .iter()
                    .filter_map(number)
                    .enumerate()
                    // Coefficient i has the unit length^(1-i).
                    .map(|(i, a)| a * s.powi(1 - i as i32))
                    .collect()
            };
            return Ok(Parent::Polynomial {
                place: place()?,
                c: [
                    co("CoefficientsX"),
                    co("CoefficientsY"),
                    co("CoefficientsZ"),
                ],
            });
        }
        Ok(Parent::Other(self.curve(inst)?))
    }

    /// Frames along a curve segment, by distance from its start (0 to
    /// |length|), placed by the segment's `Placement`.
    pub(crate) fn segment_frames(&self, seg: &Inst) -> Result<Vec<(f64, Transform)>, GeomError> {
        let r = &self.r;
        let (start, start_len) = measure(r.attr(seg, "SegmentStart"));
        let (length, len_len) = measure(r.attr(seg, "SegmentLength"));
        let (Some(start), Some(length)) = (start, length) else {
            return Err(GeomError::at(
                seg.id,
                "the segment start or length is not set",
            ));
        };
        let k = self.units.length;
        let (start, length) = (
            if start_len { start * k } else { start },
            if len_len { length * k } else { length },
        );
        let parent_inst = r.need_inst(seg, "ParentCurve")?;
        let parent = self.parent(&parent_inst, length)?;
        // Parameters of circles given as angles.
        let (start, length) = match (&parent, start_len, len_len) {
            (Parent::Circle { r, .. }, false, false) => {
                (start * self.units.angle * r, length * self.units.angle * r)
            }
            _ => (start, length),
        };
        let placement = self.axis_placement(&*r.need_inst(seg, "Placement")?)?;
        let sense = if length < 0.0 { -1.0 } else { 1.0 };
        // The placement takes the start point and the direction of travel,
        // backwards along the parent curve when the length is negative.
        let (p0, t0) = parent.eval(start);
        let t0 = t0 * sense;
        let f0 = Transform {
            x: t0,
            y: Vec3::Z.cross(t0).normalized().unwrap_or(Vec3::Y),
            z: Vec3::Z,
            t: p0,
        };
        let f0 = if f0.y.length() < 0.5 {
            frame_of(p0, t0)
        } else {
            f0
        };
        let to_place = placement.then_after(&f0.inverse().unwrap_or(Transform::IDENTITY));
        let mut out = Vec::new();
        // Placements along alignments need more than display accuracy:
        // 0.1 mm between the curve and its samples.
        let mut tol = self.tol();
        tol.chord = tol.chord.min(1e-4);
        tol.max_circle = 1 << 20;
        for s in parent.samples(start, start + length, &tol) {
            let (p, t) = parent.eval(s);
            let p = to_place.point(p);
            let t = to_place.vector(t) * sense;
            out.push(((s - start).abs(), frame_of(p, t)));
        }
        Ok(out)
    }

    /// `IfcCurveSegment` alone.
    pub(crate) fn curve_segment(&self, inst: &Inst) -> Result<Curve, GeomError> {
        Ok(Curve::Sampled(self.segment_frames(inst)?))
    }

    /// Segments joined by distance (a composite curve of curve segments).
    fn joined_segments(&self, segs: &[Rc<Inst>]) -> Result<Vec<(f64, Transform)>, GeomError> {
        let mut out: Vec<(f64, Transform)> = Vec::new();
        let mut offset = 0.0;
        for s in segs {
            if !self.r.is(s, "IfcCurveSegment") {
                return Err(GeomError::at(
                    s.id,
                    "only curve segments can be joined by distance",
                ));
            }
            let frames = self.segment_frames(s)?;
            let len = frames.last().map_or(0.0, |f| f.0);
            for (i, (d, f)) in frames.into_iter().enumerate() {
                if i == 0 && !out.is_empty() {
                    // Keep the end of the previous segment, unless it moved.
                    let last = out[out.len() - 1].1.t;
                    if (last - f.t).length() < 1e-6 {
                        continue;
                    }
                }
                out.push((offset + d, f));
            }
            offset += len;
        }
        Ok(out)
    }

    /// Alignment curves (cached: many placements use the same one).
    pub(crate) fn alignment_curve(&self, inst: &Inst) -> Result<Curve, GeomError> {
        if let Some(c) = self.curves.borrow().get(&inst.id) {
            return Ok((**c).clone());
        }
        let c = self.alignment_curve_uncached(inst)?;
        self.curves.borrow_mut().insert(inst.id, Rc::new(c.clone()));
        Ok(c)
    }

    fn alignment_curve_uncached(&self, inst: &Inst) -> Result<Curve, GeomError> {
        let r = &self.r;
        if r.is(inst, "IfcGradientCurve") {
            let base = self.alignment_base(&*r.need_inst(inst, "BaseCurve")?)?;
            let vertical = self.joined_segments(&r.insts(inst, "Segments")?)?;
            // Elevation by distance along the horizontal curve: the
            // vertical segments live in (distance, elevation).
            // Where the elevation jumps between segments, the end of one
            // and the start of the next meet at the same distance, in
            // curve order: the earlier segment governs up to the jump.
            let mut profile: Vec<(f64, f64)> = Vec::with_capacity(vertical.len());
            for (_, f) in &vertical {
                let mut x = f.t.x;
                if let Some(&(px, _)) = profile.last()
                    && x < px + 1e-6
                    && x > px - 1e-6
                {
                    x = px;
                }
                profile.push((x, f.t.y));
            }
            // Stable: points at the same distance keep the curve order.
            profile.sort_by(|a, b| a.0.total_cmp(&b.0));
            let z = |d: f64| -> f64 {
                if profile.is_empty() {
                    return 0.0;
                }
                let i = profile.partition_point(|p| p.0 <= d);
                if i == 0 {
                    return profile[0].1;
                }
                if i >= profile.len() {
                    return profile[profile.len() - 1].1;
                }
                let (a, b) = (profile[i - 1], profile[i]);
                if (b.0 - a.0).abs() < 1e-12 {
                    b.1
                } else {
                    a.1 + (b.1 - a.1) * (d - a.0) / (b.0 - a.0)
                }
            };
            let mut ds: Vec<f64> = base.iter().map(|p| p.0).collect();
            let (lo, hi) = (
                ds.first().copied().unwrap_or(0.0),
                ds.last().copied().unwrap_or(0.0),
            );
            ds.extend(profile.iter().map(|p| p.0).filter(|d| *d > lo && *d < hi));
            ds.sort_by(f64::total_cmp);
            ds.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
            let out = ds
                .iter()
                .map(|&d| {
                    let f = sampled_frame(&base, d);
                    // One-sided at the ends of the profile, where the
                    // elevation stops changing.
                    let h = 1e-3;
                    let (plo, phi) = (
                        profile.first().map_or(d, |p| p.0),
                        profile.last().map_or(d, |p| p.0),
                    );
                    let (d0, d1) = ((d - h).max(plo).min(d), (d + h).min(phi).max(d));
                    let slope = if d1 - d0 > 1e-9 {
                        (z(d1) - z(d0)) / (d1 - d0)
                    } else {
                        0.0
                    };
                    let t = f.x + Vec3::Z * slope;
                    (d, frame_of(v3(f.t.x, f.t.y, z(d)), t))
                })
                .collect();
            return Ok(Curve::Sampled(out));
        }
        if r.is(inst, "IfcSegmentedReferenceCurve") {
            return self.segmented_reference(inst);
        }
        if r.is(inst, "IfcCompositeCurve") {
            return Ok(Curve::Sampled(
                self.joined_segments(&r.insts(inst, "Segments")?)?,
            ));
        }
        if r.is(inst, "IfcOffsetCurveByDistances") {
            return self.offset_by_distances(inst);
        }
        Err(GeomError::at(
            inst.id,
            format!(
                "{} is unbounded: it can only be the parent of a segment",
                r.name_of(inst)
            ),
        ))
    }

    /// The frames of a base curve, by distance.
    fn alignment_base(&self, inst: &Inst) -> Result<Vec<(f64, Transform)>, GeomError> {
        match self.curve(inst)? {
            Curve::Sampled(s) => Ok(s),
            c => Ok(by_distance(&c, &self.tol())),
        }
    }

    /// Cant: the frames of the base curve rolled about the tangent and
    /// raised by the deviating elevation, both interpolated linearly
    /// between the placements of the segments.
    fn segmented_reference(&self, inst: &Inst) -> Result<Curve, GeomError> {
        let r = &self.r;
        let base = self.alignment_base(&*r.need_inst(inst, "BaseCurve")?)?;
        let mut keys: Vec<(f64, f64, f64)> = Vec::new();
        for s in r.insts(inst, "Segments")? {
            let p = self.axis_placement(&*r.need_inst(&s, "Placement")?)?;
            let roll = (-p.z.y).atan2(p.z.z);
            keys.push((p.t.x, p.t.z, roll));
        }
        if let Some(end) = r.attr_inst(inst, "EndPoint")? {
            if let Ok(p) = self.axis_placement(&end) {
                keys.push((p.t.x, p.t.z, (-p.z.y).atan2(p.z.z)));
            }
        }
        keys.sort_by(|a, b| a.0.total_cmp(&b.0));
        let at = |d: f64| -> (f64, f64) {
            if keys.is_empty() {
                return (0.0, 0.0);
            }
            let i = keys.partition_point(|k| k.0 <= d);
            if i == 0 {
                return (keys[0].1, keys[0].2);
            }
            if i >= keys.len() {
                let k = keys[keys.len() - 1];
                return (k.1, k.2);
            }
            let (a, b) = (keys[i - 1], keys[i]);
            let f = if (b.0 - a.0).abs() < 1e-12 {
                0.0
            } else {
                (d - a.0) / (b.0 - a.0)
            };
            (a.1 + (b.1 - a.1) * f, a.2 + (b.2 - a.2) * f)
        };
        let out = base
            .into_iter()
            .map(|(d, f)| {
                let (dev, roll) = at(d);
                let rot = Transform::rotation(f.x, roll);
                let y = rot.vector(f.y);
                let z = rot.vector(f.z);
                (
                    d,
                    Transform {
                        x: f.x,
                        y,
                        z,
                        t: f.t + z * dev,
                    },
                )
            })
            .collect();
        Ok(Curve::Sampled(out))
    }

    fn offset_by_distances(&self, inst: &Inst) -> Result<Curve, GeomError> {
        let r = &self.r;
        let mut keys = Vec::new();
        for o in r.insts(inst, "OffsetValues")? {
            let (d, _) = measure(r.attr(&o, "DistanceAlong"));
            let k = self.units.length;
            keys.push((
                d.unwrap_or(0.0) * k,
                r.opt_f64(&o, "OffsetLateral").unwrap_or(0.0) * k,
                r.opt_f64(&o, "OffsetVertical").unwrap_or(0.0) * k,
            ));
        }
        keys.sort_by(|a, b| a.0.total_cmp(&b.0));
        let base = match self.curve(&*r.need_inst(inst, "BasisCurve")?)? {
            Curve::Sampled(s) => s,
            // An unbounded line: over the distances the offsets are given at.
            Curve::Line { origin, dir } if keys.len() >= 2 => {
                let len = dir.length().max(1e-300);
                let (d0, d1) = (keys[0].0, keys[keys.len() - 1].0);
                let a = origin + dir * (d0 / len);
                let b = origin + dir * (d1 / len);
                by_distance(&Curve::Polyline(vec![a, b]), &self.tol())
                    .into_iter()
                    .map(|(d, f)| (d + d0, f))
                    .collect()
            }
            c => by_distance(&c, &self.tol()),
        };
        let at = |d: f64| -> (f64, f64) {
            if keys.is_empty() {
                return (0.0, 0.0);
            }
            let i = keys.partition_point(|k| k.0 <= d);
            if i == 0 {
                return (keys[0].1, keys[0].2);
            }
            if i >= keys.len() {
                let k = keys[keys.len() - 1];
                return (k.1, k.2);
            }
            let (a, b) = (keys[i - 1], keys[i]);
            let f = if (b.0 - a.0).abs() < 1e-12 {
                0.0
            } else {
                (d - a.0) / (b.0 - a.0)
            };
            (a.1 + (b.1 - a.1) * f, a.2 + (b.2 - a.2) * f)
        };
        let out = base
            .into_iter()
            .map(|(d, f)| {
                let (lat, ver) = at(d);
                let mut g = f;
                g.t = f.t + f.y * lat + f.z * ver;
                (d, g)
            })
            .collect();
        Ok(Curve::Sampled(out))
    }

    /// The frame at a distance along a curve, with the offsets applied
    /// (`IfcPointByDistanceExpression`).
    pub(crate) fn distance_expression(&self, inst: &Inst) -> Result<Transform, GeomError> {
        let r = &self.r;
        let curve = self.curve(&*r.need_inst(inst, "BasisCurve")?)?;
        let (d, is_len) = measure(r.attr(inst, "DistanceAlong"));
        let d = d.ok_or_else(|| GeomError::at(inst.id, "DistanceAlong is not set"))?;
        let k = self.units.length;
        let f = match &curve {
            Curve::Sampled(s) => sampled_frame(s, if is_len { d * k } else { d }),
            c if is_len => sampled_frame(&by_distance(c, &self.tol()), d * k),
            c => frame_of(c.eval(d), c.tangent(d)),
        };
        let lat = r.opt_f64(inst, "OffsetLateral").unwrap_or(0.0) * k;
        let ver = r.opt_f64(inst, "OffsetVertical").unwrap_or(0.0) * k;
        let lon = r.opt_f64(inst, "OffsetLongitudinal").unwrap_or(0.0) * k;
        let mut g = f;
        g.t = f.t + f.y * lat + f.z * ver + f.x * lon;
        Ok(g)
    }

    /// `IfcAxis2PlacementLinear`: axes relative to the curve frame.
    pub(crate) fn linear_axis_placement(&self, inst: &Inst) -> Result<Transform, GeomError> {
        let r = &self.r;
        let loc = r.need_inst(inst, "Location")?;
        if !r.is(&loc, "IfcPointByDistanceExpression") {
            return Err(GeomError::at(
                loc.id,
                "a linear placement needs a point by distance",
            ));
        }
        let f = self.distance_expression(&loc)?;
        let axis = self.opt_direction(inst, "Axis")?;
        let refd = self.opt_direction(inst, "RefDirection")?;
        let (x, y, z) = build_axes(axis, refd);
        let local = Transform {
            x,
            y,
            z,
            t: Vec3::ZERO,
        };
        Ok(f.then_after(&local))
    }

    /// `IfcLinearPlacement` (relative to its `PlacementRelTo`).
    pub(crate) fn linear_placement(&self, inst: &Inst) -> Result<Transform, GeomError> {
        let r = &self.r;
        match r.attr_inst(inst, "RelativePlacement")? {
            Some(p) => match self.axis_placement(&p) {
                Ok(t) => Ok(t),
                Err(e) => match r.attr_inst(inst, "CartesianPosition")? {
                    // The fallback the file offers.
                    Some(c) => self.axis_placement(&c),
                    None => Err(e),
                },
            },
            None => Err(GeomError::at(inst.id, "RelativePlacement is not set")),
        }
    }

    /// `IfcSectionedSolidHorizontal`: sections along the directrix,
    /// interpolated between their positions.
    pub(crate) fn sectioned_solid(&self, inst: &Inst) -> Result<Mesh, GeomError> {
        let r = &self.r;
        if r.is(inst, "IfcSectionedSpine") {
            return self.sectioned_spine(inst);
        }
        // A sectioned surface sweeps its (usually open) profiles the same
        // way, without end caps.
        let surface = r.is(inst, "IfcSectionedSurface");
        if !surface && !r.is(inst, "IfcSectionedSolidHorizontal") {
            return Err(GeomError::at(
                inst.id,
                format!("{} is not supported yet", r.name_of(inst)),
            ));
        }
        let directrix = match self.curve(&*r.need_inst(inst, "Directrix")?)? {
            Curve::Sampled(s) => s,
            c => by_distance(&c, &self.tol()),
        };
        let profiles = r
            .insts(inst, "CrossSections")?
            .iter()
            .map(|p| self.profile(p))
            .collect::<Result<Vec<_>, _>>()?;
        // (distance, lateral, vertical, local axes) of each position.
        let mut stations = Vec::new();
        for p in r.insts(inst, "CrossSectionPositions")? {
            let loc = r.need_inst(&p, "Location")?;
            let (d, is_len) = measure(r.attr(&loc, "DistanceAlong"));
            let k = self.units.length;
            let d = d.unwrap_or(0.0) * if is_len { k } else { 1.0 };
            let lat = r.opt_f64(&loc, "OffsetLateral").unwrap_or(0.0) * k;
            let ver = r.opt_f64(&loc, "OffsetVertical").unwrap_or(0.0) * k;
            let (x, y, z) = build_axes(
                self.opt_direction(&p, "Axis")?,
                self.opt_direction(&p, "RefDirection")?,
            );
            stations.push((
                d,
                lat,
                ver,
                Transform {
                    x,
                    y,
                    z,
                    t: Vec3::ZERO,
                },
            ));
        }
        if stations.len() != profiles.len() || stations.len() < 2 {
            return Err(GeomError::at(
                inst.id,
                "sections and positions do not pair up",
            ));
        }
        // Profile x = Axis × RefDirection (left), y = Axis (up), normal
        // along the curve.
        let to_profile = Transform {
            x: Vec3::Y,
            y: Vec3::Z,
            z: Vec3::X,
            t: Vec3::ZERO,
        };
        let mut mesh = Mesh::default();
        for i in 0..stations.len() - 1 {
            let (a, b) = (&stations[i], &stations[i + 1]);
            let (pa, pb) = (&profiles[i], &profiles[i + 1]);
            let same = same_shape(pa, pb);
            let mut ds = vec![a.0];
            ds.extend(
                directrix
                    .iter()
                    .map(|f| f.0)
                    .filter(|d| *d > a.0 + 1e-9 && *d < b.0 - 1e-9),
            );
            ds.push(b.0);
            let mut sections = Vec::with_capacity(ds.len());
            let mut lines = Vec::with_capacity(ds.len());
            for d in ds {
                let f = if (b.0 - a.0).abs() < 1e-12 {
                    0.0
                } else {
                    (d - a.0) / (b.0 - a.0)
                };
                let base = sampled_frame(&directrix, d);
                let mut frame = base;
                frame.t =
                    base.t + base.y * (a.1 + (b.1 - a.1) * f) + base.z * (a.2 + (b.2 - a.2) * f);
                let local = lerp_axes(&a.3, &b.3, f);
                let t = frame.then_after(&local).then_after(&to_profile);
                let p = if same {
                    lerp_profile(pa, pb, f)
                } else {
                    pa.clone()
                };
                sections.push(place_profile(&p, &t));
                lines.push(place_lines(&p, &t));
            }
            if surface {
                mesh.append(&loft(&sections, false));
            } else {
                // Caps only at the ends of the whole solid.
                mesh.append(&cap_ends(&sections, i == 0, i == stations.len() - 2));
            }
            mesh.append(&loft_lines(&lines));
        }
        if surface {
            return Ok(mesh);
        }
        mesh.orient_outward();
        Ok(mesh)
    }

    /// `IfcSectionedSpine`: cross sections placed in 3D, joined by straight
    /// lofts from one to the next (the spine only orders them).
    fn sectioned_spine(&self, inst: &Inst) -> Result<Mesh, GeomError> {
        let r = &self.r;
        let profiles = r
            .insts(inst, "CrossSections")?
            .iter()
            .map(|p| self.profile(p))
            .collect::<Result<Vec<_>, _>>()?;
        let places = r
            .insts(inst, "CrossSectionPositions")?
            .iter()
            .map(|p| self.axis_placement(p))
            .collect::<Result<Vec<_>, _>>()?;
        if places.len() != profiles.len() || places.len() < 2 {
            return Err(GeomError::at(
                inst.id,
                "sections and positions do not pair up",
            ));
        }
        let mut mesh = Mesh::default();
        let last = places.len() - 2;
        for i in 0..=last {
            let (pa, pb) = (&profiles[i], &profiles[i + 1]);
            if !same_shape(pa, pb) {
                return Err(GeomError::at(
                    inst.id,
                    format!(
                        "cross sections {} and {} have different shapes",
                        i + 1,
                        i + 2
                    ),
                ));
            }
            let sections = [
                place_profile(pa, &places[i]),
                place_profile(pb, &places[i + 1]),
            ];
            mesh.append(&cap_ends(&sections, i == 0, i == last));
            mesh.append(&loft_lines(&[
                place_lines(pa, &places[i]),
                place_lines(pb, &places[i + 1]),
            ]));
        }
        mesh.orient_outward();
        Ok(mesh)
    }

    /// Sweeps along a directrix that carries its own frames (alignment
    /// curves): `IfcDirectrixCurveSweptAreaSolid` subtypes without a fixed
    /// reference follow the frames, the derived reference adds the roll.
    pub(crate) fn directrix_sweep(
        &self,
        inst: &Inst,
        profile: &Profile,
        directrix: &Curve,
        start: f64,
        end: f64,
    ) -> Result<Mesh, GeomError> {
        let r = &self.r;
        let frames: Vec<Transform> = match directrix {
            Curve::Sampled(s) => {
                let mut ds = vec![start];
                ds.extend(
                    s.iter()
                        .map(|f| f.0)
                        .filter(|d| *d > start.min(end) + 1e-9 && *d < start.max(end) - 1e-9),
                );
                ds.push(end);
                if end < start {
                    ds[1..].sort_by(|a, b| b.total_cmp(a));
                }
                let fixed = if r.has_attr(inst, "FixedReference") {
                    r.attr_inst(inst, "FixedReference")?
                        .map(|d| self.direction(&d))
                        .transpose()?
                } else {
                    None
                };
                let first = sampled_frame(s, start);
                ds.iter()
                    .map(|&d| {
                        let f = sampled_frame(s, d);
                        let x = match fixed {
                            Some(v) => {
                                // The roll relative to the start is added.
                                let roll = roll_of(&f) - roll_of(&first);
                                let base = (v - f.x * v.dot(f.x)).normalized().unwrap_or(f.y);
                                Transform::rotation(f.x, roll).vector(base)
                            }
                            None => f.y,
                        };
                        let y = f.x.cross(x);
                        Transform {
                            x,
                            y,
                            z: f.x,
                            t: f.t,
                        }
                    })
                    .collect()
            }
            c => {
                let pts = c.points_between(start, end, &self.tol());
                sweep_frames(&pts, crate::solid::transported(None))
            }
        };
        if frames.len() < 2 {
            return Err(GeomError::at(inst.id, "the directrix is too short"));
        }
        let sections: Vec<Vec<Ring3>> = frames.iter().map(|f| place_profile(profile, f)).collect();
        let mut m = loft(&sections, !profile.regions.is_empty());
        m.orient_outward();
        Ok(m)
    }
}

/// The roll of a frame: the angle of its z axis from the vertical plane.
fn roll_of(f: &Transform) -> f64 {
    let up = (Vec3::Z - f.x * f.x.z).normalized().unwrap_or(Vec3::Z);
    let side = f.x.cross(up);
    (-f.z.dot(side)).atan2(f.z.dot(up))
}

/// Frames by arc length along any bounded curve.
pub(crate) fn by_distance(c: &Curve, tol: &crate::curve::Tol) -> Vec<(f64, Transform)> {
    let pts = c.points(tol);
    let mut out = Vec::with_capacity(pts.len());
    let mut d = 0.0;
    for i in 0..pts.len() {
        if i > 0 {
            d += (pts[i] - pts[i - 1]).length();
        }
        let t = if i + 1 < pts.len() {
            pts[i + 1] - pts[i]
        } else if i > 0 {
            pts[i] - pts[i - 1]
        } else {
            Vec3::X
        };
        out.push((d, frame_of(pts[i], t)));
    }
    out
}

/// The open lines of a profile, placed by `t`.
fn place_lines(p: &Profile, t: &Transform) -> Vec<Vec<Vec3>> {
    p.open
        .iter()
        .map(|l| l.iter().map(|q| t.point(q.to3(0.0))).collect())
        .collect()
}

/// Strips of triangles between the matching open lines of consecutive
/// sections (lines whose point counts differ are skipped).
fn loft_lines(sections: &[Vec<Vec<Vec3>>]) -> Mesh {
    let mut m = Mesh::default();
    for w in sections.windows(2) {
        for (a, b) in w[0].iter().zip(&w[1]) {
            if a.len() != b.len() {
                continue;
            }
            for k in 0..a.len().saturating_sub(1) {
                let (i0, i1, i2, i3) = (
                    m.push(a[k]),
                    m.push(a[k + 1]),
                    m.push(b[k + 1]),
                    m.push(b[k]),
                );
                for t in [[i0, i1, i2], [i0, i2, i3]] {
                    let [p, q, r] = t.map(|i| m.positions[i as usize]);
                    if (q - p).cross(r - p).length_squared() > 0.0 {
                        m.triangles.push(t);
                    }
                }
            }
        }
    }
    m
}

fn same_shape(a: &Profile, b: &Profile) -> bool {
    a.open.len() == b.open.len()
        && a.open.iter().zip(&b.open).all(|(x, y)| x.len() == y.len())
        && a.regions.len() == b.regions.len()
        && a.regions.iter().zip(&b.regions).all(|(x, y)| {
            x.outer.len() == y.outer.len()
                && x.holes.len() == y.holes.len()
                && x.holes
                    .iter()
                    .zip(&y.holes)
                    .all(|(p, q)| p.len() == q.len())
        })
}

fn lerp_profile(a: &Profile, b: &Profile, f: f64) -> Profile {
    let mut p = a.clone();
    for (la, lb) in p.open.iter_mut().zip(&b.open) {
        for (x, y) in la.iter_mut().zip(lb) {
            *x = x.lerp(*y, f);
        }
    }
    for (ra, rb) in p.regions.iter_mut().zip(&b.regions) {
        for (x, y) in ra.outer.iter_mut().zip(&rb.outer) {
            *x = x.lerp(*y, f);
        }
        for (hx, hy) in ra.holes.iter_mut().zip(&rb.holes) {
            for (x, y) in hx.iter_mut().zip(hy) {
                *x = x.lerp(*y, f);
            }
        }
    }
    p
}

fn lerp_axes(a: &Transform, b: &Transform, f: f64) -> Transform {
    let z = a.z.lerp(b.z, f).normalized().unwrap_or(a.z);
    let x = a.x.lerp(b.x, f);
    let x = (x - z * x.dot(z)).normalized().unwrap_or(a.x);
    Transform {
        x,
        y: z.cross(x),
        z,
        t: Vec3::ZERO,
    }
}

/// A loft with caps only at the requested ends.
fn cap_ends(sections: &[Vec<Ring3>], first: bool, last: bool) -> Mesh {
    let mut m = loft(sections, false);
    if first {
        if let Some(s) = sections.first() {
            for r in s {
                let outer: Vec<Vec3> = r.outer.iter().rev().copied().collect();
                let holes: Vec<Vec<Vec3>> = r
                    .holes
                    .iter()
                    .map(|h| h.iter().rev().copied().collect())
                    .collect();
                m.add_polygon(&outer, &holes);
            }
        }
    }
    if last {
        if let Some(s) = sections.last() {
            for r in s {
                m.add_polygon(&r.outer, &r.holes);
            }
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clothoid_matches_its_series() {
        // A = 100, s = 50: x ≈ s - s⁵/(40A⁴), y ≈ s³/(6A²) - s⁷/(336A⁶).
        let th = polynomial_heading(None, vec![(1, 100.0)]);
        let (x, y) = integrate(th.as_ref(), 0.0, 50.0);
        let a: f64 = 100.0;
        let s: f64 = 50.0;
        let ex = s - s.powi(5) / (40.0 * a.powi(4)) + s.powi(9) / (3456.0 * a.powi(8))
            - s.powi(13) / (599_040.0 * a.powi(12));
        let ey = s.powi(3) / (6.0 * a * a) - s.powi(7) / (336.0 * a.powi(6))
            + s.powi(11) / (42240.0 * a.powi(10));
        assert!(
            (x - ex).abs() < 1e-8 && (y - ey).abs() < 1e-8,
            "{x} {y} / {ex} {ey}"
        );
        // Negative constants turn clockwise.
        let th = polynomial_heading(None, vec![(1, -100.0)]);
        assert!(integrate(th.as_ref(), 0.0, 50.0).1 < 0.0);
    }

    #[test]
    fn circle_segment_is_re_anchored() {
        // A quarter circle of radius 10 from (0,0) heading +x turns left.
        let parent = Parent::Circle {
            place: Transform::IDENTITY,
            r: 10.0,
        };
        let (p0, t0) = parent.eval(0.0);
        let f0 = frame_of(p0, t0);
        let to = f0.inverse().unwrap();
        let (p1, _) = parent.eval(10.0 * std::f64::consts::FRAC_PI_2);
        let q = to.point(p1);
        assert!((q - v3(10.0, 10.0, 0.0)).length() < 1e-9, "{q:?}");
    }
}
