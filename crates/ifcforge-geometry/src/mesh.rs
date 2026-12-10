// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Triangle meshes in double precision.

use crate::math::{Aabb, Transform, Vec2, Vec3, v2};
use crate::triangulate::triangulate;

/// Triangles over shared positions; anticlockwise seen from outside.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh {
    pub positions: Vec<Vec3>,
    pub triangles: Vec<[u32; 3]>,
    /// Texture coordinates (s, t) of each position, t up; empty when the
    /// mesh has none.
    pub uv: Vec<Vec2>,
}

/// The Newell normal of a polygon (its area vector, twice).
pub fn newell(p: &[Vec3]) -> Vec3 {
    let mut n = Vec3::ZERO;
    for i in 0..p.len() {
        let (a, b) = (p[i], p[(i + 1) % p.len()]);
        n.x += (a.y - b.y) * (a.z + b.z);
        n.y += (a.z - b.z) * (a.x + b.x);
        n.z += (a.x - b.x) * (a.y + b.y);
    }
    n
}

impl Mesh {
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    pub fn append(&mut self, o: &Mesh) {
        let base = self.positions.len() as u32;
        if !self.uv.is_empty() || !o.uv.is_empty() {
            self.uv.resize(self.positions.len(), Vec2::default());
            if o.uv.is_empty() {
                self.uv
                    .resize(self.positions.len() + o.positions.len(), Vec2::default());
            } else {
                self.uv.extend_from_slice(&o.uv);
            }
        }
        self.positions.extend_from_slice(&o.positions);
        self.triangles.extend(
            o.triangles
                .iter()
                .map(|t| [t[0] + base, t[1] + base, t[2] + base]),
        );
    }

    /// Applies a transformation (keeping the winding outward when it
    /// mirrors).
    pub fn transform(&mut self, t: &Transform) {
        for p in &mut self.positions {
            *p = t.point(*p);
        }
        if t.determinant() < 0.0 {
            self.flip();
        }
    }

    pub fn flip(&mut self) {
        for t in &mut self.triangles {
            t.swap(1, 2);
        }
    }

    pub fn bounds(&self) -> Aabb {
        let mut b = Aabb::EMPTY;
        for t in &self.triangles {
            for &i in t {
                b.add(self.positions[i as usize]);
            }
        }
        b
    }

    /// The signed volume (positive for a closed mesh facing outward).
    pub fn volume(&self) -> f64 {
        let o = self.bounds().center();
        let o = if o.is_finite() { o } else { Vec3::ZERO };
        self.triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| self.positions[i as usize] - o);
                a.dot(b.cross(c)) / 6.0
            })
            .sum()
    }

    pub fn area(&self) -> f64 {
        self.triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| self.positions[i as usize]);
                (b - a).cross(c - a).length() / 2.0
            })
            .sum()
    }

    /// Turns a closed mesh outward if its volume is negative.
    pub fn orient_outward(&mut self) {
        if self.volume() < 0.0 {
            self.flip();
        }
    }

    pub fn push(&mut self, p: Vec3) -> u32 {
        self.positions.push(p);
        if !self.uv.is_empty() {
            self.uv.resize(self.positions.len(), Vec2::default());
        }
        (self.positions.len() - 1) as u32
    }

    /// A planar polygon with holes, facing the side its outer boundary
    /// turns anticlockwise around. Returns false if it is degenerate.
    pub fn add_polygon(&mut self, outer: &[Vec3], holes: &[Vec<Vec3>]) -> bool {
        if outer.len() < 3 {
            return false;
        }
        let Some(n) = newell(outer).normalized() else {
            return false;
        };
        if outer.len() == 3 && holes.is_empty() {
            let a = self.push(outer[0]);
            let b = self.push(outer[1]);
            let c = self.push(outer[2]);
            self.triangles.push([a, b, c]);
            return true;
        }
        let u = n.any_perpendicular();
        let v = n.cross(u);
        let o = outer[0];
        let flat = |p: &Vec3| -> Vec2 {
            let d = *p - o;
            v2(d.dot(u), d.dot(v))
        };
        let o2: Vec<Vec2> = outer.iter().map(flat).collect();
        let h2: Vec<Vec<Vec2>> = holes.iter().map(|h| h.iter().map(flat).collect()).collect();
        let hr: Vec<&[Vec2]> = h2
            .iter()
            .filter(|h| h.len() >= 3)
            .map(|h| h.as_slice())
            .collect();
        let tris = triangulate(&o2, &hr);
        if tris.is_empty() {
            return false;
        }
        let base = self.positions.len() as u32;
        self.positions.extend_from_slice(outer);
        for h in holes.iter().filter(|h| h.len() >= 3) {
            self.positions.extend_from_slice(h);
        }
        self.triangles
            .extend(tris.iter().map(|t| [t[0] + base, t[1] + base, t[2] + base]));
        if !self.uv.is_empty() {
            self.uv.resize(self.positions.len(), Vec2::default());
        }
        true
    }

    /// [`Mesh::add_polygon`] with texture coordinates for each corner
    /// (outer boundary, then each hole of at least 3 corners).
    pub fn add_polygon_uv(&mut self, outer: &[Vec3], holes: &[Vec<Vec3>], uv: &[Vec2]) -> bool {
        let base = self.positions.len();
        self.uv.resize(base, Vec2::default());
        if !self.add_polygon(outer, holes) {
            return false;
        }
        self.uv.truncate(base);
        let added = self.positions.len() - base;
        self.uv
            .extend((0..added).map(|k| uv.get(k).copied().unwrap_or_default()));
        true
    }

    /// Removes unused positions and merges equal ones.
    pub fn compact(&mut self) {
        use std::collections::HashMap;
        // Corners with texture coordinates merge only where those agree.
        let textured = !self.uv.is_empty();
        if textured {
            self.uv.resize(self.positions.len(), Vec2::default());
        }
        let mut map: HashMap<[u64; 5], u32> = HashMap::new();
        let mut positions = Vec::new();
        let mut uv = Vec::new();
        let mut remap = vec![u32::MAX; self.positions.len()];
        for t in &mut self.triangles {
            for i in t.iter_mut() {
                let k = *i as usize;
                if remap[k] == u32::MAX {
                    let p = self.positions[k];
                    let q = if textured {
                        self.uv[k]
                    } else {
                        Vec2::default()
                    };
                    let key = [
                        p.x.to_bits(),
                        p.y.to_bits(),
                        p.z.to_bits(),
                        q.x.to_bits(),
                        q.y.to_bits(),
                    ];
                    remap[k] = *map.entry(key).or_insert_with(|| {
                        positions.push(p);
                        if textured {
                            uv.push(q);
                        }
                        (positions.len() - 1) as u32
                    });
                }
                *i = remap[k];
            }
        }
        self.uv = uv;
        // Without area (repeated corners, or slivers under 0.1 µm wide).
        self.triangles.retain(|t| {
            if t[0] == t[1] || t[1] == t[2] || t[0] == t[2] {
                return false;
            }
            let [a, b, c] = t.map(|i| positions[i as usize]);
            let longest = (b - a).length().max((c - b).length()).max((a - c).length());
            (b - a).cross(c - a).length() > 1e-7 * longest
        });
        self.positions = positions;
    }

    /// Flat normals: every triangle gets its own corners.
    pub fn unshared(&self) -> (Vec<Vec3>, Vec<Vec3>) {
        let mut p = Vec::with_capacity(self.triangles.len() * 3);
        let mut n = Vec::with_capacity(self.triangles.len() * 3);
        for t in &self.triangles {
            let [a, b, c] = t.map(|i| self.positions[i as usize]);
            let nn = (b - a).cross(c - a).normalized().unwrap_or(Vec3::Z);
            p.extend([a, b, c]);
            n.extend([nn, nn, nn]);
        }
        (p, n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::v3;

    #[test]
    fn polygon_faces_its_winding() {
        let mut m = Mesh::default();
        let sq = [
            v3(0.0, 0.0, 1.0),
            v3(1.0, 0.0, 1.0),
            v3(1.0, 1.0, 1.0),
            v3(0.0, 1.0, 1.0),
        ];
        assert!(m.add_polygon(&sq, &[]));
        for t in &m.triangles {
            let [a, b, c] = t.map(|i| m.positions[i as usize]);
            assert!((b - a).cross(c - a).z > 0.0);
        }
        assert!((m.area() - 1.0).abs() < 1e-12);
    }
}
