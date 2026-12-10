// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Vectors and affine transformations in double precision.

use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

/// A point or vector in 3D.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

/// A point or vector in 2D.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec2 {
    pub x: f64,
    pub y: f64,
}

pub const fn v3(x: f64, y: f64, z: f64) -> Vec3 {
    Vec3 { x, y, z }
}

pub const fn v2(x: f64, y: f64) -> Vec2 {
    Vec2 { x, y }
}

impl Vec3 {
    pub const ZERO: Vec3 = v3(0.0, 0.0, 0.0);
    pub const X: Vec3 = v3(1.0, 0.0, 0.0);
    pub const Y: Vec3 = v3(0.0, 1.0, 0.0);
    pub const Z: Vec3 = v3(0.0, 0.0, 1.0);

    pub fn dot(self, o: Vec3) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    pub fn cross(self, o: Vec3) -> Vec3 {
        v3(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }

    pub fn length(self) -> f64 {
        self.dot(self).sqrt()
    }

    pub fn length_squared(self) -> f64 {
        self.dot(self)
    }

    /// The unit vector, or `None` for a (nearly) zero or non-finite vector.
    pub fn normalized(self) -> Option<Vec3> {
        let l = self.length();
        (l > 1e-12 && l.is_finite()).then(|| self / l)
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }

    pub fn xy(self) -> Vec2 {
        v2(self.x, self.y)
    }

    pub fn lerp(self, o: Vec3, t: f64) -> Vec3 {
        self + (o - self) * t
    }

    pub fn min(self, o: Vec3) -> Vec3 {
        v3(self.x.min(o.x), self.y.min(o.y), self.z.min(o.z))
    }

    pub fn max(self, o: Vec3) -> Vec3 {
        v3(self.x.max(o.x), self.y.max(o.y), self.z.max(o.z))
    }

    /// Any unit vector perpendicular to this one (which must not be zero).
    pub fn any_perpendicular(self) -> Vec3 {
        let a = if self.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
        self.cross(a).normalized().unwrap_or(Vec3::Z)
    }
}

impl Vec2 {
    pub const ZERO: Vec2 = v2(0.0, 0.0);

    pub fn dot(self, o: Vec2) -> f64 {
        self.x * o.x + self.y * o.y
    }

    /// The z component of the 3D cross product.
    pub fn cross(self, o: Vec2) -> f64 {
        self.x * o.y - self.y * o.x
    }

    pub fn length(self) -> f64 {
        self.dot(self).sqrt()
    }

    pub fn normalized(self) -> Option<Vec2> {
        let l = self.length();
        (l > 1e-12 && l.is_finite()).then(|| self / l)
    }

    /// Rotated by 90° anticlockwise.
    pub fn perp(self) -> Vec2 {
        v2(-self.y, self.x)
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }

    pub fn lerp(self, o: Vec2, t: f64) -> Vec2 {
        self + (o - self) * t
    }

    pub fn to3(self, z: f64) -> Vec3 {
        v3(self.x, self.y, z)
    }
}

macro_rules! ops {
    ($t:ident { $($f:ident),* }) => {
        impl Add for $t {
            type Output = $t;
            fn add(self, o: $t) -> $t { $t { $($f: self.$f + o.$f),* } }
        }
        impl Sub for $t {
            type Output = $t;
            fn sub(self, o: $t) -> $t { $t { $($f: self.$f - o.$f),* } }
        }
        impl Mul<f64> for $t {
            type Output = $t;
            fn mul(self, s: f64) -> $t { $t { $($f: self.$f * s),* } }
        }
        impl Div<f64> for $t {
            type Output = $t;
            fn div(self, s: f64) -> $t { $t { $($f: self.$f / s),* } }
        }
        impl Neg for $t {
            type Output = $t;
            fn neg(self) -> $t { $t { $($f: -self.$f),* } }
        }
        impl AddAssign for $t {
            fn add_assign(&mut self, o: $t) { $(self.$f += o.$f;)* }
        }
        impl SubAssign for $t {
            fn sub_assign(&mut self, o: $t) { $(self.$f -= o.$f;)* }
        }
    };
}
ops!(Vec3 { x, y, z });
ops!(Vec2 { x, y });

/// An affine transformation: `p' = M p + t`, the columns of `M` being the
/// images of the x, y and z axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub x: Vec3,
    pub y: Vec3,
    pub z: Vec3,
    pub t: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Transform::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Transform = Transform {
        x: Vec3::X,
        y: Vec3::Y,
        z: Vec3::Z,
        t: Vec3::ZERO,
    };

    pub fn translation(t: Vec3) -> Transform {
        Transform {
            t,
            ..Transform::IDENTITY
        }
    }

    pub fn scale(sx: f64, sy: f64, sz: f64) -> Transform {
        Transform {
            x: v3(sx, 0.0, 0.0),
            y: v3(0.0, sy, 0.0),
            z: v3(0.0, 0.0, sz),
            t: Vec3::ZERO,
        }
    }

    /// Rotation by `angle` radians anticlockwise about the z axis.
    pub fn rotation_z(angle: f64) -> Transform {
        let (s, c) = angle.sin_cos();
        Transform {
            x: v3(c, s, 0.0),
            y: v3(-s, c, 0.0),
            z: Vec3::Z,
            t: Vec3::ZERO,
        }
    }

    /// Rotation by `angle` radians about the unit `axis` through the origin.
    pub fn rotation(axis: Vec3, angle: f64) -> Transform {
        let (s, c) = angle.sin_cos();
        let k = 1.0 - c;
        let Vec3 { x, y, z } = axis;
        Transform {
            x: v3(c + x * x * k, y * x * k + z * s, z * x * k - y * s),
            y: v3(x * y * k - z * s, c + y * y * k, z * y * k + x * s),
            z: v3(x * z * k + y * s, y * z * k - x * s, c + z * z * k),
            t: Vec3::ZERO,
        }
    }

    pub fn point(&self, p: Vec3) -> Vec3 {
        self.x * p.x + self.y * p.y + self.z * p.z + self.t
    }

    pub fn vector(&self, v: Vec3) -> Vec3 {
        self.x * v.x + self.y * v.y + self.z * v.z
    }

    /// `self ∘ o`: first `o`, then `self`.
    pub fn then_after(&self, o: &Transform) -> Transform {
        Transform {
            x: self.vector(o.x),
            y: self.vector(o.y),
            z: self.vector(o.z),
            t: self.point(o.t),
        }
    }

    pub fn determinant(&self) -> f64 {
        self.x.dot(self.y.cross(self.z))
    }

    pub fn inverse(&self) -> Option<Transform> {
        let det = self.determinant();
        if det.abs() < 1e-300 || !det.is_finite() {
            return None;
        }
        // Rows of the inverse of [x y z] are the cross products / det.
        let r0 = self.y.cross(self.z) / det;
        let r1 = self.z.cross(self.x) / det;
        let r2 = self.x.cross(self.y) / det;
        let m = Transform {
            x: v3(r0.x, r1.x, r2.x),
            y: v3(r0.y, r1.y, r2.y),
            z: v3(r0.z, r1.z, r2.z),
            t: Vec3::ZERO,
        };
        let t = -m.vector(self.t);
        Some(Transform { t, ..m })
    }

    /// The transformation for normals (inverse transpose of the linear part).
    pub fn normal(&self, n: Vec3) -> Vec3 {
        let r0 = self.y.cross(self.z);
        let r1 = self.z.cross(self.x);
        let r2 = self.x.cross(self.y);
        let v = v3(r0.dot(n), r1.dot(n), r2.dot(n));
        let v = if self.determinant() < 0.0 { -v } else { v };
        v.normalized().unwrap_or(n)
    }

    pub fn is_finite(&self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite() && self.t.is_finite()
    }

    /// Row-major 4×4 matrix.
    pub fn to_rows(&self) -> [[f64; 4]; 4] {
        [
            [self.x.x, self.y.x, self.z.x, self.t.x],
            [self.x.y, self.y.y, self.z.y, self.t.y],
            [self.x.z, self.y.z, self.z.z, self.t.z],
            [0.0, 0.0, 0.0, 1.0],
        ]
    }

    /// Column-major 4×4 matrix (glTF, WebGL).
    pub fn to_columns(&self) -> [f64; 16] {
        [
            self.x.x, self.x.y, self.x.z, 0.0, self.y.x, self.y.y, self.y.z, 0.0, self.z.x,
            self.z.y, self.z.z, 0.0, self.t.x, self.t.y, self.t.z, 1.0,
        ]
    }
}

/// An axis-aligned box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Default for Aabb {
    fn default() -> Self {
        Aabb::EMPTY
    }
}

impl Aabb {
    pub const EMPTY: Aabb = Aabb {
        min: v3(f64::INFINITY, f64::INFINITY, f64::INFINITY),
        max: v3(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY),
    };

    pub fn is_empty(&self) -> bool {
        self.min.x > self.max.x
    }

    pub fn add(&mut self, p: Vec3) {
        self.min = self.min.min(p);
        self.max = self.max.max(p);
    }

    pub fn union(&mut self, o: &Aabb) {
        if !o.is_empty() {
            self.add(o.min);
            self.add(o.max);
        }
    }

    pub fn size(&self) -> Vec3 {
        if self.is_empty() {
            Vec3::ZERO
        } else {
            self.max - self.min
        }
    }

    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    pub fn overlaps(&self, o: &Aabb, tol: f64) -> bool {
        !(self.is_empty()
            || o.is_empty()
            || self.max.x + tol < o.min.x
            || o.max.x + tol < self.min.x
            || self.max.y + tol < o.min.y
            || o.max.y + tol < self.min.y
            || self.max.z + tol < o.min.z
            || o.max.z + tol < self.min.z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-9
    }

    #[test]
    fn inverse_and_composition() {
        let a = Transform::rotation(v3(1.0, 2.0, 3.0).normalized().unwrap(), 0.7)
            .then_after(&Transform::scale(2.0, 3.0, 0.5));
        let a = Transform {
            t: v3(10.0, -4.0, 2.5),
            ..a
        };
        let inv = a.inverse().unwrap();
        let p = v3(1.5, -2.0, 7.0);
        assert!(close(inv.point(a.point(p)), p));
        assert!(close(a.then_after(&inv).point(p), p));
    }

    #[test]
    fn rotation_z_is_anticlockwise() {
        let r = Transform::rotation_z(std::f64::consts::FRAC_PI_2);
        assert!(close(r.point(Vec3::X), Vec3::Y));
        let r = Transform::rotation(Vec3::Z, std::f64::consts::FRAC_PI_2);
        assert!(close(r.point(Vec3::X), Vec3::Y));
    }
}
