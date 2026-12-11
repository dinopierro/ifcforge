// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Points, directions, axis placements, object placements and Cartesian
//! transformation operators (ISO 10303-42 functions as in the IFC schemas:
//! IfcBuildAxes, IfcFirstProjAxis, IfcSecondProjAxis, IfcBaseAxis).

use crate::access::{Inst, list, number};
use crate::math::{Transform, Vec2, Vec3, v2, v3};
use crate::{Engine, GeomError};

impl Engine<'_> {
    /// A point in metres (`IfcCartesianPoint`, or the point of a
    /// position along a curve, `IfcPointByDistanceExpression`).
    pub fn point(&self, inst: &Inst) -> Result<Vec3, GeomError> {
        let r = &self.r;
        if r.is(inst, "IfcCartesianPoint") {
            let c = list(r.attr(inst, "Coordinates"));
            let n = |i: usize| c.get(i).and_then(number).unwrap_or(0.0);
            if c.is_empty() || c.len() > 3 {
                return Err(GeomError::at(inst.id, "a point needs 1 to 3 coordinates"));
            }
            let p = v3(n(0), n(1), n(2)) * self.units.length;
            return p
                .is_finite()
                .then_some(p)
                .ok_or_else(|| GeomError::at(inst.id, "a coordinate is not a finite number"));
        }
        let _nested = self.nest(inst.id)?;
        if r.is(inst, "IfcPointByDistanceExpression") {
            return Ok(self.distance_expression(inst)?.t);
        }
        if r.is(inst, "IfcPointOnCurve") {
            let c = self.curve(&*r.need_inst(inst, "BasisCurve")?)?;
            let t = c.from_file_param(r.need_f64(inst, "PointParameter")?, self.units.angle);
            return Ok(c.eval(t));
        }
        if r.is(inst, "IfcPointOnSurface") {
            let s = self.surface(&*r.need_inst(inst, "BasisSurface")?)?;
            let q = self.surface_param(
                &s,
                r.need_f64(inst, "PointParameterU")?,
                r.need_f64(inst, "PointParameterV")?,
            );
            return Ok(s.eval(q.x, q.y));
        }
        Err(GeomError::at(
            inst.id,
            format!("{} is not a supported point", r.name_of(inst)),
        ))
    }

    pub fn point_id(&self, id: u64) -> Result<Vec3, GeomError> {
        self.point(&*self.r.inst(id)?)
    }

    /// A unit direction (`IfcDirection`); 2D directions get z = 0.
    pub fn direction(&self, inst: &Inst) -> Result<Vec3, GeomError> {
        let c = list(self.r.attr(inst, "DirectionRatios"));
        let n = |i: usize| c.get(i).and_then(number).unwrap_or(0.0);
        v3(n(0), n(1), n(2))
            .normalized()
            .ok_or_else(|| GeomError::at(inst.id, "a direction with zero length"))
    }

    pub(crate) fn opt_direction(&self, inst: &Inst, name: &str) -> Result<Option<Vec3>, GeomError> {
        match self.r.attr_inst(inst, name)? {
            Some(d) => self.direction(&d).map(Some),
            None => Ok(None),
        }
    }

    /// Any axis placement as a transformation (2D placements lie in the
    /// xy plane).
    pub fn axis_placement(&self, inst: &Inst) -> Result<Transform, GeomError> {
        let r = &self.r;
        if r.is(inst, "IfcAxis2Placement3D") {
            let origin = self.point(&*r.need_inst(inst, "Location")?)?;
            let z = self.opt_direction(inst, "Axis")?;
            let x = self.opt_direction(inst, "RefDirection")?;
            let (x, y, z) = build_axes(z, x);
            return Ok(Transform { x, y, z, t: origin });
        }
        if r.is(inst, "IfcAxis2Placement2D") {
            let origin = self.point(&*r.need_inst(inst, "Location")?)?;
            let x = self.opt_direction(inst, "RefDirection")?;
            let x = x
                .map(|d| v2(d.x, d.y))
                .and_then(Vec2::normalized)
                .unwrap_or(v2(1.0, 0.0));
            return Ok(Transform {
                x: x.to3(0.0),
                y: x.perp().to3(0.0),
                z: Vec3::Z,
                t: v3(origin.x, origin.y, 0.0),
            });
        }
        if r.is(inst, "IfcAxis1Placement") {
            let origin = self.point(&*r.need_inst(inst, "Location")?)?;
            let z = self.opt_direction(inst, "Axis")?;
            let (x, y, z) = build_axes(z, None);
            return Ok(Transform { x, y, z, t: origin });
        }
        if r.is(inst, "IfcAxis2PlacementLinear") {
            return self.linear_axis_placement(inst);
        }
        Err(GeomError::at(
            inst.id,
            format!("{} is not a supported placement", r.name_of(inst)),
        ))
    }

    pub fn axis_placement_id(&self, id: u64) -> Result<Transform, GeomError> {
        self.axis_placement(&*self.r.inst(id)?)
    }

    /// An optional axis placement attribute (identity when unset).
    pub(crate) fn opt_placement(&self, inst: &Inst, name: &str) -> Result<Transform, GeomError> {
        match self.r.attr_inst(inst, name)? {
            Some(p) => self.axis_placement(&p),
            None => Ok(Transform::IDENTITY),
        }
    }

    /// An object placement relative to the world coordinate system of the
    /// model context (the chain of `PlacementRelTo` resolved), cached.
    pub fn object_placement(&self, id: u64) -> Result<Transform, GeomError> {
        self.object_placement_depth(id, 0)
    }

    fn object_placement_depth(&self, id: u64, depth: u32) -> Result<Transform, GeomError> {
        if let Some(t) = self.placements.borrow().get(&id) {
            return Ok(*t);
        }
        if depth > 256 {
            return Err(GeomError::at(
                id,
                "placements refer to each other in a cycle",
            ));
        }
        let r = &self.r;
        let inst = r.inst(id)?;
        let parent = |name: &str| -> Result<Transform, GeomError> {
            match crate::access::reference(r.attr(&inst, name)) {
                Some(p) => self.object_placement_depth(p, depth + 1),
                None => Ok(Transform::IDENTITY),
            }
        };
        let t = if r.is(&inst, "IfcLocalPlacement") {
            let rel = r.need_inst(&inst, "RelativePlacement")?;
            parent("PlacementRelTo")?.then_after(&self.axis_placement(&rel)?)
        } else if r.is(&inst, "IfcGridPlacement") {
            parent("PlacementRelTo")?.then_after(&self.grid_placement(&inst)?)
        } else if r.is(&inst, "IfcLinearPlacement") {
            parent("PlacementRelTo")?.then_after(&self.linear_placement(&inst)?)
        } else {
            return Err(GeomError::at(
                id,
                format!("{} is not a supported object placement", r.name_of(&inst)),
            ));
        };
        if !t.is_finite() {
            return Err(GeomError::at(id, "the placement is not finite"));
        }
        self.placements.borrow_mut().insert(id, t);
        Ok(t)
    }

    /// `IfcGridPlacement`: at the intersection of two grid axes, offset,
    /// with the x axis towards another intersection or a direction.
    fn grid_placement(&self, inst: &Inst) -> Result<Transform, GeomError> {
        let r = &self.r;
        let at = r.need_inst(inst, "PlacementLocation")?;
        let origin = self.grid_intersection(&at)?;
        let mut x = Vec3::X;
        if let Some(dir) = r.attr_inst(inst, "PlacementRefDirection")? {
            x = if r.is(&dir, "IfcDirection") {
                self.direction(&dir)?
            } else {
                (self.grid_intersection(&dir)? - origin)
                    .normalized()
                    .unwrap_or(Vec3::X)
            };
        }
        let (x, y, z) = build_axes(None, Some(x));
        Ok(Transform { x, y, z, t: origin })
    }

    /// The point of an `IfcVirtualGridIntersection`.
    fn grid_intersection(&self, inst: &Inst) -> Result<Vec3, GeomError> {
        let r = &self.r;
        let axes = r.insts(inst, "IntersectingAxes")?;
        if axes.len() != 2 {
            return Err(GeomError::at(inst.id, "a grid intersection needs two axes"));
        }
        let offsets: Vec<f64> = list(r.attr(inst, "OffsetDistances"))
            .iter()
            .filter_map(number)
            .map(|v| v * self.units.length)
            .collect();
        let mut lines = Vec::new();
        for (i, axis) in axes.iter().enumerate() {
            let curve = r.need_inst(axis, "AxisCurve")?;
            let pts = self.curve_points_2d(&curve)?;
            let (a, b) = match (pts.first(), pts.last()) {
                (Some(a), Some(b)) if (*b - *a).length() > 1e-12 => (*a, *b),
                _ => return Err(GeomError::at(axis.id, "a grid axis without length")),
            };
            let mut d = (b - a).normalized().unwrap_or(v2(1.0, 0.0));
            if crate::access::boolean(r.attr(axis, "SameSense")) == Some(false) {
                d = -d;
            }
            // Offsets move each axis to its left.
            let off = offsets.get(i).copied().unwrap_or(0.0);
            lines.push((a + d.perp() * off, d));
        }
        let ((p, d), (q, e)) = (lines[0], lines[1]);
        let den = d.cross(e);
        if den.abs() < 1e-12 {
            return Err(GeomError::at(inst.id, "the grid axes are parallel"));
        }
        let t = (q - p).cross(e) / den;
        let p = p + d * t;
        Ok(v3(p.x, p.y, offsets.get(2).copied().unwrap_or(0.0)))
    }

    /// A Cartesian transformation operator (2D or 3D, uniform or not).
    pub fn transformation_operator(&self, inst: &Inst) -> Result<Transform, GeomError> {
        let r = &self.r;
        let origin = self.point(&*r.need_inst(inst, "LocalOrigin")?)?;
        let scale = r.opt_f64(inst, "Scale").unwrap_or(1.0);
        let scale2 = r.opt_f64(inst, "Scale2").unwrap_or(scale);
        let scale3 = r.opt_f64(inst, "Scale3").unwrap_or(scale);
        let a1 = self.opt_direction(inst, "Axis1")?;
        let a2 = self.opt_direction(inst, "Axis2")?;
        let (x, y, z) = if r.is(inst, "IfcCartesianTransformationOperator3D") {
            let a3 = self.opt_direction(inst, "Axis3")?;
            base_axis_3d(a1, a2, a3)
        } else {
            let (x, y) = base_axis_2d(a1.map(|d| d.xy()), a2.map(|d| d.xy()));
            (x.to3(0.0), y.to3(0.0), Vec3::Z)
        };
        Ok(Transform {
            x: x * scale,
            y: y * scale2,
            z: z * scale3,
            t: origin,
        })
    }
}

/// IfcBuildAxes: z from `axis` (default +z), x from `ref_dir` projected
/// perpendicular to z (IfcFirstProjAxis), y = z × x.
pub fn build_axes(axis: Option<Vec3>, ref_dir: Option<Vec3>) -> (Vec3, Vec3, Vec3) {
    let z = axis.and_then(Vec3::normalized).unwrap_or(Vec3::Z);
    let x = first_proj_axis(z, ref_dir);
    (x, z.cross(x), z)
}

/// IfcFirstProjAxis.
fn first_proj_axis(z: Vec3, arg: Option<Vec3>) -> Vec3 {
    let v = match arg {
        Some(a) => a,
        None if (z - Vec3::X).length() > 1e-9 && (z + Vec3::X).length() > 1e-9 => Vec3::X,
        None => Vec3::Y,
    };
    (v - z * v.dot(z))
        .normalized()
        .unwrap_or_else(|| z.any_perpendicular())
}

/// IfcBaseAxis for three dimensions.
fn base_axis_3d(a1: Option<Vec3>, a2: Option<Vec3>, a3: Option<Vec3>) -> (Vec3, Vec3, Vec3) {
    let d3 = a3.and_then(Vec3::normalized).unwrap_or(Vec3::Z);
    let d1 = first_proj_axis(d3, a1);
    // IfcSecondProjAxis.
    let d2 = match a2 {
        Some(v) => {
            let v = v - d3 * v.dot(d3);
            (v - d1 * v.dot(d1))
                .normalized()
                .unwrap_or_else(|| d3.cross(d1))
        }
        None => d3.cross(d1),
    };
    (d1, d2, d3)
}

/// IfcBaseAxis for two dimensions.
fn base_axis_2d(a1: Option<Vec2>, a2: Option<Vec2>) -> (Vec2, Vec2) {
    match (a1.and_then(Vec2::normalized), a2.and_then(Vec2::normalized)) {
        (Some(d1), a2) => {
            let mut d2 = d1.perp();
            if a2.is_some_and(|a| a.dot(d2) < 0.0) {
                d2 = -d2;
            }
            (d1, d2)
        }
        (None, Some(d2)) => (v2(d2.y, -d2.x), d2),
        (None, None) => (v2(1.0, 0.0), v2(0.0, 1.0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axes_are_orthonormal() {
        let (x, y, z) = build_axes(Some(v3(0.0, 0.0, 2.0)), Some(v3(1.0, 1.0, 0.5)));
        assert!((x.length() - 1.0).abs() < 1e-12 && x.dot(z).abs() < 1e-12);
        assert!((y - z.cross(x)).length() < 1e-12);
        assert!((x - v3(1.0, 1.0, 0.0).normalized().unwrap()).length() < 1e-12);
        // Axis along x without a reference direction: x falls back to +y.
        let (x, _, _) = build_axes(Some(Vec3::X), None);
        assert!((x - Vec3::Y).length() < 1e-12);
    }
}
