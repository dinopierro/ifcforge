// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Profiles (`IfcProfileDef` and its subtypes) as 2D regions: outer
//! boundaries anticlockwise, holes clockwise, without a repeated closing
//! point; open profiles as polylines.
//!
//! Parameterised profiles are centred on the centre of their bounding box,
//! as the IFC specification defines them, then placed by `Position`.

use std::f64::consts::{FRAC_PI_2, TAU};

use crate::access::{Inst, boolean, list, number};
use crate::curve::Tol;
use crate::math::{Transform, Vec2, v2};
use crate::{Engine, GeomError};

/// A region bounded by an outer loop, minus holes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Region {
    pub outer: Vec<Vec2>,
    pub holes: Vec<Vec<Vec2>>,
}

/// A profile: closed regions, or open curves (for surfaces).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Profile {
    pub regions: Vec<Region>,
    pub open: Vec<Vec<Vec2>>,
}

impl Profile {
    fn region(outer: Vec<Vec2>, holes: Vec<Vec<Vec2>>) -> Profile {
        let mut r = Region { outer, holes };
        r.normalize();
        Profile {
            regions: vec![r],
            open: vec![],
        }
    }

    pub fn transform(&mut self, t: &Transform) {
        let f = |p: &mut Vec2| {
            let q = t.point(p.to3(0.0));
            *p = v2(q.x, q.y);
        };
        let mirrored = t.determinant() < 0.0;
        for r in &mut self.regions {
            r.outer.iter_mut().for_each(f);
            r.holes.iter_mut().flatten().for_each(f);
            if mirrored {
                r.normalize();
            }
        }
        self.open.iter_mut().flatten().for_each(f);
    }

    /// The area of the closed regions.
    pub fn area(&self) -> f64 {
        self.regions
            .iter()
            .map(|r| signed_area(&r.outer) + r.holes.iter().map(|h| signed_area(h)).sum::<f64>())
            .sum()
    }
}

impl Region {
    /// Outer anticlockwise, holes clockwise, no closing duplicate.
    pub fn normalize(&mut self) {
        remove_spikes(&mut self.outer);
        if signed_area(&self.outer) < 0.0 {
            self.outer.reverse();
        }
        for h in &mut self.holes {
            remove_spikes(h);
            if signed_area(h) > 0.0 {
                h.reverse();
            }
        }
        self.holes.retain(|h| h.len() >= 3);
    }
}

/// The signed area (positive when anticlockwise).
pub fn signed_area(p: &[Vec2]) -> f64 {
    let n = p.len();
    if n < 3 {
        return 0.0;
    }
    let mut a = 0.0;
    for i in 0..n {
        a += p[i].cross(p[(i + 1) % n]);
    }
    a * 0.5
}

/// Removes repeated points and the closing duplicate.
pub fn clean(p: &mut Vec<Vec2>) {
    p.dedup_by(|a, b| (*a - *b).length() < 1e-9);
    while p.len() > 1 && (p[0] - p[p.len() - 1]).length() < 1e-9 {
        p.pop();
    }
}

/// Removes spikes: corners where the outline turns back along itself,
/// which enclose nothing but would be swept into faces without volume.
pub fn remove_spikes(p: &mut Vec<Vec2>) {
    clean(p);
    // Each removal may make a new spike of its neighbours: until none.
    let mut i = 0;
    let mut steady = 0;
    while p.len() >= 3 && steady < p.len() {
        let n = p.len();
        let (prev, cur, next) = (p[(i + n - 1) % n], p[i % n], p[(i + 1) % n]);
        let (d1, d2) = (cur - prev, next - cur);
        let back = d1.dot(d2) < 0.0 && d1.cross(d2).abs() <= 1e-9 * d1.length() * d2.length();
        if back {
            p.remove(i % n);
            i = i.saturating_sub(1);
            steady = 0;
            p.dedup_by(|a, b| (*a - *b).length() < 1e-9);
            while p.len() > 1 && (p[0] - p[p.len() - 1]).length() < 1e-9 {
                p.pop();
            }
        } else {
            i = (i + 1) % n;
            steady += 1;
        }
    }
}

/// A closed polygon with rounded corners: `radius[i]` at vertex `i`.
pub fn rounded(vertices: &[(Vec2, f64)], tol: &Tol) -> Vec<Vec2> {
    let n = vertices.len();
    let mut out = Vec::new();
    for i in 0..n {
        let (prev, _) = vertices[(i + n - 1) % n];
        let (cur, r) = vertices[i];
        let (next, _) = vertices[(i + 1) % n];
        let (Some(u), Some(v)) = ((prev - cur).normalized(), (next - cur).normalized()) else {
            out.push(cur);
            continue;
        };
        let cos = u.dot(v).clamp(-1.0, 1.0);
        let half = cos.acos() / 2.0;
        if r <= 0.0 || half < 1e-6 {
            out.push(cur);
            continue;
        }
        if (half - FRAC_PI_2).abs() < 1e-9 {
            // Straight: no corner to round.
            out.push(cur);
            continue;
        }
        let mut d = r / half.tan();
        let limit = (prev - cur).length().min((next - cur).length()) * 0.5;
        let mut r = r;
        if d > limit {
            // Keep the fillet within its edges.
            r *= limit / d;
            d = limit;
        }
        let a = cur + u * d;
        let b = cur + v * d;
        let centre = cur + (u + v).normalized().unwrap_or(u) * (r / half.sin());
        let (sa, sb) = (a - centre, b - centre);
        let mut sweep = sa.cross(sb).atan2(sa.dot(sb));
        if sweep.abs() < 1e-12 {
            out.push(a);
            continue;
        }
        if sweep > std::f64::consts::PI {
            sweep -= TAU;
        }
        let k = tol.arc_segments(r, sweep);
        let a0 = sa.y.atan2(sa.x);
        for j in 0..=k {
            let t = a0 + sweep * j as f64 / k as f64;
            out.push(centre + v2(t.cos(), t.sin()) * r);
        }
    }
    out
}

/// A circle (or ellipse) as a polygon.
fn ellipse(a: f64, b: f64, tol: &Tol) -> Vec<Vec2> {
    let n = tol.arc_segments(a.max(b), TAU).max(8);
    (0..n)
        .map(|i| {
            let t = TAU * i as f64 / n as f64;
            v2(a * t.cos(), b * t.sin())
        })
        .collect()
}

fn rect(w: f64, h: f64) -> Vec<Vec2> {
    let (x, y) = (w / 2.0, h / 2.0);
    vec![v2(-x, -y), v2(x, -y), v2(x, y), v2(-x, y)]
}

/// The polygon of an outer and inner offset of an open polyline.
fn thicken(p: &[Vec2], t: f64) -> Vec<Vec2> {
    if p.len() < 2 {
        return vec![];
    }
    let side = |d: f64| -> Vec<Vec2> {
        let n = p.len();
        (0..n)
            .map(|i| {
                let a = if i > 0 {
                    (p[i] - p[i - 1]).normalized()
                } else {
                    None
                };
                let b = if i + 1 < n {
                    (p[i + 1] - p[i]).normalized()
                } else {
                    None
                };
                let off = match (a, b) {
                    (Some(a), Some(b)) => {
                        let m = (a.perp() + b.perp()).normalized().unwrap_or(a.perp());
                        m * (d / m.dot(a.perp()).max(0.2))
                    }
                    (Some(a), None) | (None, Some(a)) => a.perp() * d,
                    _ => Vec2::ZERO,
                };
                p[i] + off
            })
            .collect()
    };
    let mut out = side(t / 2.0);
    let mut back = side(-t / 2.0);
    back.reverse();
    out.extend(back);
    out
}

impl Engine<'_> {
    /// A profile in metres, placed by its `Position`.
    pub fn profile(&self, inst: &Inst) -> Result<Profile, GeomError> {
        self.profile_depth(inst, 0)
    }

    fn profile_depth(&self, inst: &Inst, depth: u32) -> Result<Profile, GeomError> {
        if depth > 32 {
            return Err(GeomError::at(inst.id, "profiles are nested too deeply"));
        }
        let r = &self.r;
        let mut p = self.profile_shape(inst, depth)?;
        if r.has_attr(inst, "Position") {
            if let Some(pos) = r.attr_inst(inst, "Position")? {
                p.transform(&self.axis_placement(&pos)?);
            }
        }
        if p.regions.is_empty() && p.open.is_empty() {
            return Err(GeomError::at(inst.id, "the profile is empty"));
        }
        Ok(p)
    }

    fn len(&self, inst: &Inst, name: &str) -> Result<f64, GeomError> {
        let v = self.r.need_f64(inst, name)? * self.units.length;
        if v < 0.0 {
            return Err(GeomError::at(inst.id, format!("{name} is negative")));
        }
        Ok(v)
    }

    fn opt_len(&self, inst: &Inst, name: &str) -> f64 {
        self.r
            .opt_f64(inst, name)
            .map_or(0.0, |v| (v * self.units.length).max(0.0))
    }

    fn opt_angle(&self, inst: &Inst, name: &str) -> f64 {
        self.r
            .opt_f64(inst, name)
            .map_or(0.0, |v| v * self.units.angle)
    }

    fn profile_shape(&self, inst: &Inst, depth: u32) -> Result<Profile, GeomError> {
        let r = &self.r;
        let tol = self.tol();
        let name = r.name_of(inst);
        if r.is(inst, "IfcArbitraryClosedProfileDef") {
            let outer = self.curve_points_2d(&*r.need_inst(inst, "OuterCurve")?)?;
            let mut holes = Vec::new();
            if r.is(inst, "IfcArbitraryProfileDefWithVoids") {
                for c in r.insts(inst, "InnerCurves")? {
                    holes.push(self.curve_points_2d(&c)?);
                }
            }
            if outer.len() < 3 {
                return Err(GeomError::at(
                    inst.id,
                    "the outer curve has fewer than 3 points",
                ));
            }
            return Ok(Profile::region(outer, holes));
        }
        if r.is(inst, "IfcCenterLineProfileDef") {
            let line = self.curve_points_2d(&*r.need_inst(inst, "Curve")?)?;
            let t = self.len(inst, "Thickness")?;
            return Ok(Profile::region(thicken(&line, t), vec![]));
        }
        if r.is(inst, "IfcArbitraryOpenProfileDef") {
            let line = self.curve_points_2d(&*r.need_inst(inst, "Curve")?)?;
            return Ok(Profile {
                regions: vec![],
                open: vec![line],
            });
        }
        if r.is(inst, "IfcOpenCrossProfileDef") {
            return self.open_cross_profile(inst);
        }
        if r.is(inst, "IfcDerivedProfileDef") {
            let parent = r.need_inst(inst, "ParentProfile")?;
            let mut p = self.profile_depth(&parent, depth + 1)?;
            let op = if r.is(inst, "IfcMirroredProfileDef") {
                // The operator is derived: a mirror about the y axis.
                Transform::scale(-1.0, 1.0, 1.0)
            } else {
                self.transformation_operator(&*r.need_inst(inst, "Operator")?)?
            };
            p.transform(&op);
            return Ok(p);
        }
        if r.is(inst, "IfcCompositeProfileDef") {
            let mut p = Profile::default();
            for c in r.insts(inst, "Profiles")? {
                let q = self.profile_depth(&c, depth + 1)?;
                p.regions.extend(q.regions);
                p.open.extend(q.open);
            }
            return Ok(p);
        }
        if r.is(inst, "IfcRectangleHollowProfileDef") {
            let (w, h) = (self.len(inst, "XDim")?, self.len(inst, "YDim")?);
            let t = self.len(inst, "WallThickness")?;
            let ro = self.opt_len(inst, "OuterFilletRadius");
            let ri = self.opt_len(inst, "InnerFilletRadius");
            let corners = |p: Vec<Vec2>, r: f64| {
                rounded(&p.into_iter().map(|q| (q, r)).collect::<Vec<_>>(), &tol)
            };
            let outer = corners(rect(w, h), ro);
            let inner = if 2.0 * t < w && 2.0 * t < h {
                vec![corners(rect(w - 2.0 * t, h - 2.0 * t), ri)]
            } else {
                vec![]
            };
            return Ok(Profile::region(outer, inner));
        }
        if r.is(inst, "IfcRoundedRectangleProfileDef") {
            let (w, h) = (self.len(inst, "XDim")?, self.len(inst, "YDim")?);
            let rr = self.opt_len(inst, "RoundingRadius");
            let v: Vec<_> = rect(w, h).into_iter().map(|q| (q, rr)).collect();
            return Ok(Profile::region(rounded(&v, &tol), vec![]));
        }
        if r.is(inst, "IfcRectangleProfileDef") {
            let (w, h) = (self.len(inst, "XDim")?, self.len(inst, "YDim")?);
            return Ok(Profile::region(rect(w, h), vec![]));
        }
        if r.is(inst, "IfcCircleHollowProfileDef") {
            let rad = self.len(inst, "Radius")?;
            let t = self.len(inst, "WallThickness")?;
            let holes = if t < rad {
                vec![ellipse(rad - t, rad - t, &tol)]
            } else {
                vec![]
            };
            return Ok(Profile::region(ellipse(rad, rad, &tol), holes));
        }
        if r.is(inst, "IfcCircleProfileDef") {
            let rad = self.len(inst, "Radius")?;
            return Ok(Profile::region(ellipse(rad, rad, &tol), vec![]));
        }
        if r.is(inst, "IfcEllipseProfileDef") {
            let a = self.len(inst, "SemiAxis1")?;
            let b = self.len(inst, "SemiAxis2")?;
            return Ok(Profile::region(ellipse(a, b, &tol), vec![]));
        }
        if r.is(inst, "IfcTrapeziumProfileDef") {
            let b = self.len(inst, "BottomXDim")?;
            let t = self.len(inst, "TopXDim")?;
            let h = self.len(inst, "YDim")?;
            let off = r.need_f64(inst, "TopXOffset")? * self.units.length;
            // Centred on its bounding box (ISO 16739, IfcTrapeziumProfileDef).
            let lo = (-b / 2.0).min(-b / 2.0 + off);
            let hi = (b / 2.0).max(-b / 2.0 + off + t);
            let c = (lo + hi) / 2.0;
            let pts = vec![
                v2(-b / 2.0 - c, -h / 2.0),
                v2(b / 2.0 - c, -h / 2.0),
                v2(-b / 2.0 + off + t - c, h / 2.0),
                v2(-b / 2.0 + off - c, h / 2.0),
            ];
            return Ok(Profile::region(pts, vec![]));
        }
        if r.is(inst, "IfcAsymmetricIShapeProfileDef") {
            return self.asymmetric_i(inst, &tol);
        }
        if r.is(inst, "IfcIShapeProfileDef") {
            let w = self.len(inst, "OverallWidth")?;
            let d = self.len(inst, "OverallDepth")?;
            let tw = self.len(inst, "WebThickness")?;
            let tf = self.len(inst, "FlangeThickness")?;
            let rf = self.opt_len(inst, "FilletRadius");
            let re = self.opt_len(inst, "FlangeEdgeRadius");
            let slope = self.opt_angle(inst, "FlangeSlope");
            return Ok(Profile::region(
                i_shape(w, w, d, tw, tf, tf, rf, rf, re, re, slope, slope, &tol),
                vec![],
            ));
        }
        if r.is(inst, "IfcLShapeProfileDef") {
            let d = self.len(inst, "Depth")?;
            let w = r
                .opt_f64(inst, "Width")
                .map_or(d, |v| v * self.units.length);
            let t = self.len(inst, "Thickness")?;
            let rf = self.opt_len(inst, "FilletRadius");
            let re = self.opt_len(inst, "EdgeRadius");
            let s = self.opt_angle(inst, "LegSlope").tan();
            // The inner faces of the legs slope towards the corner; the
            // thickness is given at the tips.
            let (x, y) = (w / 2.0, d / 2.0);
            let root_x = t + (w - t) * s;
            let root_y = t + (d - t) * s;
            let v = vec![
                (v2(-x, -y), 0.0),
                (v2(x, -y), 0.0),
                (v2(x, -y + t), re),
                (v2(-x + root_y, -y + root_x), rf),
                (v2(-x + t, y), re),
                (v2(-x, y), 0.0),
            ];
            return Ok(Profile::region(rounded(&v, &tol), vec![]));
        }
        if r.is(inst, "IfcCraneRailAShapeProfileDef") || r.is(inst, "IfcCraneRailFShapeProfileDef")
        {
            // IFC2x3 crane rails (DIN 536 types A and F), as drawn in the
            // standard: a head whose sides fall HeadDepth3 from the top,
            // then narrow to the web at HeadDepth2; a base whose edges
            // rise BaseDepth1 (type A: to BaseDepth3 at BaseWidth4), then
            // widen from the web at BaseDepth2. Radius rounds the head.
            let a = r.is(inst, "IfcCraneRailAShapeProfileDef");
            let h = self.len(inst, "OverallHeight")?;
            let head = self.len(inst, "HeadWidth")?;
            let (h2, h3) = (self.len(inst, "HeadDepth2")?, self.len(inst, "HeadDepth3")?);
            let web = self.len(inst, "WebThickness")?;
            let (s1, s2) = (self.len(inst, "BaseDepth1")?, self.len(inst, "BaseDepth2")?);
            let rad = self.opt_len(inst, "Radius");
            let base = if a {
                self.len(inst, "BaseWidth2")?
            } else {
                head
            };
            let y = h / 2.0;
            let mut right = vec![(v2(base / 2.0, -y), 0.0), (v2(base / 2.0, -y + s1), 0.0)];
            if a {
                let b4 = self.len(inst, "BaseWidth4")?;
                let s3 = self.len(inst, "BaseDepth3")?;
                right.push((v2(b4 / 2.0, -y + s3), 0.0));
            }
            right.extend([
                (v2(web / 2.0, -y + s2), 0.0),
                (v2(web / 2.0, y - h2), 0.0),
                (v2(head / 2.0, y - h3), 0.0),
                (v2(head / 2.0, y), rad),
            ]);
            let mut v = right.clone();
            v.extend(right.iter().rev().map(|(p, r)| (v2(-p.x, p.y), *r)));
            return Ok(Profile::region(rounded(&v, &tol), vec![]));
        }
        if r.is(inst, "IfcTShapeProfileDef") {
            let d = self.len(inst, "Depth")?;
            let w = self.len(inst, "FlangeWidth")?;
            let tw = self.len(inst, "WebThickness")?;
            let tf = self.len(inst, "FlangeThickness")?;
            let rf = self.opt_len(inst, "FilletRadius");
            let fe = self.opt_len(inst, "FlangeEdgeRadius");
            let we = self.opt_len(inst, "WebEdgeRadius");
            let ws = self.opt_angle(inst, "WebSlope").tan();
            let fs = self.opt_angle(inst, "FlangeSlope").tan();
            let (x, y) = (w / 2.0, d / 2.0);
            // Web thickness at mid-depth of the web, flange at mid-outstand.
            let web_len = d - tf;
            let tw_bot = (tw - web_len * ws).max(0.0);
            let tw_top = tw + web_len * ws;
            let out = (w - tw) / 2.0;
            let tf_tip = (tf - out / 2.0 * fs).max(0.0);
            let tf_root = tf + out / 2.0 * fs;
            let v = vec![
                (v2(-tw_bot / 2.0, -y), we),
                (v2(tw_bot / 2.0, -y), we),
                (v2(tw_top / 2.0, y - tf_root), rf),
                (v2(x, y - tf_tip), fe),
                (v2(x, y), 0.0),
                (v2(-x, y), 0.0),
                (v2(-x, y - tf_tip), fe),
                (v2(-tw_top / 2.0, y - tf_root), rf),
            ];
            return Ok(Profile::region(rounded(&v, &tol), vec![]));
        }
        if r.is(inst, "IfcUShapeProfileDef") {
            let d = self.len(inst, "Depth")?;
            let w = self.len(inst, "FlangeWidth")?;
            let tw = self.len(inst, "WebThickness")?;
            let tf = self.len(inst, "FlangeThickness")?;
            let rf = self.opt_len(inst, "FilletRadius");
            let re = self.opt_len(inst, "EdgeRadius");
            let s = self.opt_angle(inst, "FlangeSlope").tan();
            let (x, y) = (w / 2.0, d / 2.0);
            let out = w - tw;
            let tip = (tf - out / 2.0 * s).max(0.0);
            let root = tf + out / 2.0 * s;
            let v = vec![
                (v2(-x, -y), 0.0),
                (v2(x, -y), 0.0),
                (v2(x, -y + tip), re),
                (v2(-x + tw, -y + root), rf),
                (v2(-x + tw, y - root), rf),
                (v2(x, y - tip), re),
                (v2(x, y), 0.0),
                (v2(-x, y), 0.0),
            ];
            return Ok(Profile::region(rounded(&v, &tol), vec![]));
        }
        if r.is(inst, "IfcCShapeProfileDef") {
            let d = self.len(inst, "Depth")?;
            let w = self.len(inst, "Width")?;
            let t = self.len(inst, "WallThickness")?;
            let g = self.len(inst, "Girth")?;
            let ri = self.opt_len(inst, "InternalFilletRadius");
            let ro = if ri > 0.0 { ri + t } else { 0.0 };
            let (x, y) = (w / 2.0, d / 2.0);
            let v = vec![
                (v2(-x, -y), ro),
                (v2(x, -y), ro),
                (v2(x, -y + g), 0.0),
                (v2(x - t, -y + g), 0.0),
                (v2(x - t, -y + t), ri),
                (v2(-x + t, -y + t), ri),
                (v2(-x + t, y - t), ri),
                (v2(x - t, y - t), ri),
                (v2(x - t, y - g), 0.0),
                (v2(x, y - g), 0.0),
                (v2(x, y), ro),
                (v2(-x, y), ro),
            ];
            return Ok(Profile::region(rounded(&v, &tol), vec![]));
        }
        if r.is(inst, "IfcZShapeProfileDef") {
            let d = self.len(inst, "Depth")?;
            let w = self.len(inst, "FlangeWidth")?;
            let tw = self.len(inst, "WebThickness")?;
            let tf = self.len(inst, "FlangeThickness")?;
            let rf = self.opt_len(inst, "FilletRadius");
            let re = self.opt_len(inst, "EdgeRadius");
            let y = d / 2.0;
            let h = tw / 2.0;
            let v = vec![
                (v2(-h, -y), 0.0),
                (v2(w - h, -y), 0.0),
                (v2(w - h, -y + tf), re),
                (v2(h, -y + tf), rf),
                (v2(h, y), 0.0),
                (v2(-w + h, y), 0.0),
                (v2(-w + h, y - tf), re),
                (v2(-h, y - tf), rf),
            ];
            return Ok(Profile::region(rounded(&v, &tol), vec![]));
        }
        Err(GeomError::at(
            inst.id,
            format!("{name} is not a supported profile"),
        ))
    }

    fn asymmetric_i(&self, inst: &Inst, tol: &Tol) -> Result<Profile, GeomError> {
        let r = &self.r;
        // IFC2x3 names the bottom flange width OverallWidth.
        let wb = if r.has_attr(inst, "BottomFlangeWidth") {
            self.len(inst, "BottomFlangeWidth")?
        } else {
            self.len(inst, "OverallWidth")?
        };
        let d = self.len(inst, "OverallDepth")?;
        let tw = self.len(inst, "WebThickness")?;
        let tfb = if r.has_attr(inst, "BottomFlangeThickness") {
            self.len(inst, "BottomFlangeThickness")?
        } else {
            self.len(inst, "FlangeThickness")?
        };
        let rfb = if r.has_attr(inst, "BottomFlangeFilletRadius") {
            self.opt_len(inst, "BottomFlangeFilletRadius")
        } else {
            self.opt_len(inst, "FilletRadius")
        };
        let wt = self.len(inst, "TopFlangeWidth")?;
        let tft = r
            .opt_f64(inst, "TopFlangeThickness")
            .map_or(tfb, |v| v * self.units.length);
        let rft = r
            .opt_f64(inst, "TopFlangeFilletRadius")
            .map_or(rfb, |v| v * self.units.length);
        let reb = self.opt_len(inst, "BottomFlangeEdgeRadius");
        let ret = self.opt_len(inst, "TopFlangeEdgeRadius");
        let sb = self.opt_angle(inst, "BottomFlangeSlope");
        let st = self.opt_angle(inst, "TopFlangeSlope");
        Ok(Profile::region(
            i_shape(wb, wt, d, tw, tfb, tft, rfb, rft, reb, ret, sb, st, tol),
            vec![],
        ))
    }

    /// `IfcOpenCrossProfileDef` (IFC4.3): an open polyline of widths and
    /// slopes, from the origin (or the offset point).
    fn open_cross_profile(&self, inst: &Inst) -> Result<Profile, GeomError> {
        let r = &self.r;
        let horizontal = boolean(r.attr(inst, "HorizontalWidths")).unwrap_or(true);
        let widths: Vec<f64> = list(r.attr(inst, "Widths"))
            .iter()
            .filter_map(number)
            .collect();
        let slopes: Vec<f64> = list(r.attr(inst, "Slopes"))
            .iter()
            .filter_map(number)
            .collect();
        if widths.len() != slopes.len() {
            return Err(GeomError::at(inst.id, "Widths and Slopes differ in length"));
        }
        let mut p = Vec2::ZERO;
        if let Some(o) = r.attr_inst(inst, "OffsetPoint")? {
            let q = self.point(&o)?;
            p = v2(q.x, q.y);
        }
        let mut pts = vec![p];
        for (w, s) in widths.iter().zip(&slopes) {
            let w = w * self.units.length;
            let s = s * self.units.angle;
            let step = if horizontal {
                v2(w, w * s.tan())
            } else {
                v2(w * s.cos(), w * s.sin())
            };
            p += step;
            pts.push(p);
        }
        Ok(Profile {
            regions: vec![],
            open: vec![pts],
        })
    }
}

/// An I shape with possibly different flanges, centred on its bounding
/// box. Flange thicknesses are measured at half the outstand when the
/// flanges slope.
#[allow(clippy::too_many_arguments)]
fn i_shape(
    wb: f64,
    wt: f64,
    d: f64,
    tw: f64,
    tfb: f64,
    tft: f64,
    rfb: f64,
    rft: f64,
    reb: f64,
    ret: f64,
    sb: f64,
    st: f64,
    tol: &Tol,
) -> Vec<Vec2> {
    let y = d / 2.0;
    let h = tw / 2.0;
    let (xb, xt) = (wb / 2.0, wt / 2.0);
    let (ob, ot) = ((wb - tw) / 2.0, (wt - tw) / 2.0);
    let (bt, br) = (
        (tfb - ob / 2.0 * sb.tan()).max(0.0),
        tfb + ob / 2.0 * sb.tan(),
    );
    let (tt, tr) = (
        (tft - ot / 2.0 * st.tan()).max(0.0),
        tft + ot / 2.0 * st.tan(),
    );
    let v = vec![
        (v2(-xb, -y), 0.0),
        (v2(xb, -y), 0.0),
        (v2(xb, -y + bt), reb),
        (v2(h, -y + br), rfb),
        (v2(h, y - tr), rft),
        (v2(xt, y - tt), ret),
        (v2(xt, y), 0.0),
        (v2(-xt, y), 0.0),
        (v2(-xt, y - tt), ret),
        (v2(-h, y - tr), rft),
        (v2(-h, -y + br), rfb),
        (v2(-xb, -y + bt), reb),
    ];
    rounded(&v, tol)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spikes_are_removed() {
        // A square with a spike out to (-1, 0) and back, and one inside.
        let mut p = vec![
            v2(-1.0, 0.0),
            v2(4.0, 0.0),
            v2(5.0, 0.0),
            v2(5.0, 5.0),
            v2(2.0, 5.0),
            v2(2.0, 3.0),
            v2(2.0, 5.0),
            v2(0.0, 5.0),
            v2(0.0, 0.0),
        ];
        remove_spikes(&mut p);
        assert_eq!(
            p,
            vec![
                v2(4.0, 0.0),
                v2(5.0, 0.0),
                v2(5.0, 5.0),
                v2(2.0, 5.0),
                v2(0.0, 5.0),
                v2(0.0, 0.0)
            ]
        );
    }

    const TOL: Tol = Tol {
        chord: 1e-5,
        angle: 0.05,
        max_circle: 4096,
    };

    #[test]
    fn rounded_rectangle_area() {
        let r = 0.1;
        let v: Vec<_> = rect(1.0, 0.5).into_iter().map(|q| (q, r)).collect();
        let p = rounded(&v, &TOL);
        let exact = 0.5 - (4.0 - std::f64::consts::PI) * r * r;
        assert!(
            (signed_area(&p) - exact).abs() < 1e-4,
            "{}",
            signed_area(&p)
        );
    }

    #[test]
    fn i_shape_area() {
        // IPE 200: 200 × 100, web 5.6, flange 8.5, root radius 12: 28.5 cm².
        let p = i_shape(
            0.1, 0.1, 0.2, 0.0056, 0.0085, 0.0085, 0.012, 0.012, 0.0, 0.0, 0.0, 0.0, &TOL,
        );
        let a = signed_area(&p) * 1e4;
        assert!((a - 28.48).abs() < 0.05, "{a}");
    }
}
