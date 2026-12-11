// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Triangle meshes in double precision.

use crate::math::{Aabb, Transform, Vec2, Vec3, v2};

/// Whether `p` is inside a planar loop, seen along the loop's normal.
pub fn inside_loop(lp: &[Vec3], p: Vec3) -> bool {
    let n = newell(lp);
    let (ax, ay) = if n.z.abs() >= n.x.abs() && n.z.abs() >= n.y.abs() {
        (0, 1)
    } else if n.x.abs() >= n.y.abs() {
        (1, 2)
    } else {
        (0, 2)
    };
    let c = |q: Vec3, k: usize| [q.x, q.y, q.z][k];
    let (px, py) = (c(p, ax), c(p, ay));
    let mut inside = false;
    for i in 0..lp.len() {
        let (a, b) = (lp[i], lp[(i + 1) % lp.len()]);
        let (ax_, ay_, bx, by) = (c(a, ax), c(a, ay), c(b, ax), c(b, ay));
        if (ay_ > py) != (by > py) && px < ax_ + (py - ay_) * (bx - ax_) / (by - ay_) {
            inside = !inside;
        }
    }
    inside
}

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
        let tris = crate::triangulate::triangulate(&o2, &hr);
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
    /// Removes the positions no triangle uses, keeping the order.
    pub fn drop_unused(&mut self) {
        let n = self.positions.len();
        let mut remap = vec![u32::MAX; n];
        for t in &self.triangles {
            for &i in t {
                if let Some(r) = remap.get_mut(i as usize) {
                    *r = 0;
                }
            }
        }
        let used = remap.iter().filter(|r| **r == 0).count();
        if used == n {
            return;
        }
        let textured = self.uv.len() == n;
        let mut k = 0u32;
        for (i, r) in remap.iter_mut().enumerate() {
            if *r == 0 {
                *r = k;
                self.positions[k as usize] = self.positions[i];
                if textured {
                    self.uv[k as usize] = self.uv[i];
                }
                k += 1;
            }
        }
        self.positions.truncate(used);
        if textured {
            self.uv.truncate(used);
        }
        for t in &mut self.triangles {
            for i in t.iter_mut() {
                *i = remap.get(*i as usize).copied().unwrap_or(0);
            }
        }
        self.triangles
            .retain(|t| t.iter().all(|&i| (i as usize) < used));
    }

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
        let before = self.triangles.len();
        let mut slivers = false;
        self.triangles.retain(|t| {
            if t[0] == t[1] || t[1] == t[2] || t[0] == t[2] {
                return false;
            }
            let [a, b, c] = t.map(|i| positions[i as usize]);
            let longest = (b - a).length().max((c - b).length()).max((a - c).length());
            let keep = (b - a).cross(c - a).length() > 1e-7 * longest;
            slivers |= !keep;
            keep
        });
        self.positions = positions;
        // A sliver's long edge faced its neighbours' two short ones: the
        // neighbour along the long edge is split at the sliver's corner.
        if slivers && self.triangles.len() < before {
            self.split_t_junctions();
        }
    }

    /// Splits edges at the corners of other triangles lying on them
    /// (T-junctions, as Boolean operations leave), so that triangles meet
    /// edge to edge and a closed solid gives a closed mesh. Only edges not
    /// already shared are looked at; texture coordinates are interpolated
    /// along the split edges.
    pub fn split_t_junctions(&mut self) {
        self.split_t_junctions_within(1e-7);
    }

    /// [`Mesh::split_t_junctions`] where positions closer than `tol`
    /// (metres) are one, and a corner `tol` near an edge lies on it.
    pub fn split_t_junctions_within(&mut self, tol: f64) {
        let key = |p: Vec3| [p.x, p.y, p.z].map(|v| (v / tol).round() as i64);
        let textured = self.uv.len() == self.positions.len() && !self.uv.is_empty();
        for _ in 0..8 {
            // Edges by their ends, each direction counted against the other.
            let (canon, rep) = canonical(&self.positions, key);
            let open = open_edges(&self.triangles, &canon);
            if open.is_empty() || open.len() > 1 << 20 {
                return;
            }
            // The corners that may lie inside an open edge: the ends of
            // open edges, by x.
            let mut ids: Vec<u32> = open
                .iter()
                .flat_map(|e| [(e >> 32) as u32, *e as u32])
                .collect();
            ids.sort_unstable();
            ids.dedup();
            let mut cand: Vec<(Vec3, u32)> = ids
                .into_iter()
                .map(|c| (self.positions[rep[c as usize] as usize], c))
                .collect();
            cand.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
            let is_open = |ia: u32, ib: u32| {
                let (a, b) = (canon[ia as usize], canon[ib as usize]);
                open.binary_search(&edge_key(a, b)).is_ok()
            };
            // The corners strictly inside segment a-b, by distance from a.
            let inside = |ia: u32, ib: u32| -> Vec<(f64, Vec3)> {
                let (a, b) = (self.positions[ia as usize], self.positions[ib as usize]);
                let d = b - a;
                let len2 = d.length_squared();
                if len2 <= tol * tol {
                    return Vec::new();
                }
                let (lo, hi) = (a.x.min(b.x) - tol, a.x.max(b.x) + tol);
                let start = cand.partition_point(|p| p.0.x < lo);
                let (ka, kb) = (canon[ia as usize], canon[ib as usize]);
                let mut out: Vec<(f64, Vec3)> = cand[start..]
                    .iter()
                    .take_while(|p| p.0.x <= hi)
                    .filter(|p| p.1 != ka && p.1 != kb)
                    .filter_map(|&(p, _)| {
                        let t = (p - a).dot(d) / len2;
                        (t > 0.0 && t < 1.0 && (p - (a + d * t)).length() <= tol).then_some((t, p))
                    })
                    .collect();
                out.sort_by(|x, y| x.0.total_cmp(&y.0));
                out
            };
            let mut splits = Vec::new();
            for (n, t) in self.triangles.iter().enumerate() {
                let split = (0..3).find_map(|k| {
                    let (ia, ib) = (t[k], t[(k + 1) % 3]);
                    if !is_open(ia, ib) {
                        return None;
                    }
                    let on = inside(ia, ib);
                    (!on.is_empty()).then_some((k, on))
                });
                if let Some((k, on)) = split {
                    splits.push((n, k, on));
                }
            }
            if splits.is_empty() {
                return;
            }
            let old = std::mem::take(&mut self.triangles);
            let mut next = splits.into_iter().peekable();
            for (n, t) in old.into_iter().enumerate() {
                let Some((_, k, on)) = next.next_if(|s| s.0 == n) else {
                    self.triangles.push(t);
                    continue;
                };
                let (ia, ib, ic) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                let mut prev = ia;
                for (s, p) in on {
                    let i = self.positions.len() as u32;
                    self.positions.push(p);
                    if textured {
                        let (ua, ub) = (self.uv[ia as usize], self.uv[ib as usize]);
                        self.uv.push(ua.lerp(ub, s));
                    }
                    self.triangles.push([prev, i, ic]);
                    prev = i;
                }
                self.triangles.push([prev, ib, ic]);
            }
        }
    }

    /// Closes a mesh that is open only because the same point was written
    /// several times a little apart: the corners on edges that no other
    /// triangle shares are moved onto such a corner within `tol` (metres),
    /// triangles thinner than `tol` are dropped, then edges are split where
    /// a corner lies on them. Corners of shared edges never move, so thin
    /// but closed parts keep their shape. Gives the number of corners
    /// moved.
    pub fn close_within(&mut self, tol: f64) -> usize {
        // Face sets often index a few points of a long shared list.
        self.drop_unused();
        use std::collections::HashMap;
        let bits = |p: Vec3| [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
        let (canon, _) = canonical(&self.positions, bits);
        let open_edges = open_edges(&self.triangles, &canon);
        if open_edges.is_empty() {
            return 0;
        }
        let mut open = vec![false; canon.len()];
        for e in &open_edges {
            open[(e >> 32) as usize] = true;
            open[*e as u32 as usize] = true;
        }
        // Each open corner joins the first one already seen within `tol`.
        // Cells twice the tolerance wide: a corner within `tol` is in the
        // cell or in the neighbour across the nearer side, on each axis.
        let size = 2.0 * tol;
        let mut grid: HashMap<[i64; 3], Vec<Vec3>> = HashMap::new();
        let mut moved: Vec<Option<Vec3>> = vec![None; canon.len()];
        let mut joined = 0;
        for (p, &c) in self.positions.iter_mut().zip(&canon) {
            let c = c as usize;
            if !open[c] {
                continue;
            }
            if let Some(q) = moved[c] {
                *p = q;
                continue;
            }
            let v = [p.x, p.y, p.z];
            let at = v.map(|x| (x / size).floor() as i64);
            let side: [i64; 3] = std::array::from_fn(|k| {
                if v[k] - at[k] as f64 * size < tol {
                    -1
                } else {
                    1
                }
            });
            let mut found = None;
            'search: for m in 0..8 {
                let key: [i64; 3] =
                    std::array::from_fn(|k| at[k] + if m >> k & 1 == 1 { side[k] } else { 0 });
                if let Some(list) = grid.get(&key)
                    && let Some(q) = list.iter().find(|q| (**q - *p).length() <= tol)
                {
                    found = Some(*q);
                    break 'search;
                }
            }
            let q = found.unwrap_or_else(|| {
                grid.entry(at).or_default().push(*p);
                *p
            });
            if q != *p {
                joined += 1;
            }
            moved[c] = Some(q);
            *p = q;
        }
        // Triangles thinner than the precision are lines: the edges of
        // their neighbours are split at their corners instead.
        let positions = &self.positions;
        self.triangles.retain(|t| {
            let [a, b, c] = t.map(|i| positions[i as usize]);
            let longest = (b - a).length().max((c - b).length()).max((a - c).length());
            longest > 0.0 && (b - a).cross(c - a).length() / longest > tol
        });
        self.split_t_junctions_within(tol);
        self.fill_thin_holes(4.0 * tol);
        self.compact();
        joined
    }

    /// Fills the holes left between faces cut a little differently (a
    /// sliver between two nearly equal intersection lines): each loop of
    /// open edges, up to 64 corners, is filled by clipping the thinnest
    /// ear first, but only when every triangle it needs is thinner than
    /// `width`. Real openings are never that thin, so they stay open.
    fn fill_thin_holes(&mut self, width: f64) {
        const MAX_LOOP: usize = 64;
        let bits = |p: Vec3| [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
        let (canon, rep) = canonical(&self.positions, bits);
        // Open edges, each in the direction the hole runs (the opposite of
        // the triangle that has it).
        let mut edges: Vec<(u32, u32, i32)> = Vec::with_capacity(self.triangles.len() * 3);
        for t in &self.triangles {
            for k in 0..3 {
                let (a, b) = (canon[t[k] as usize], canon[t[(k + 1) % 3] as usize]);
                if a != b {
                    edges.push((a.min(b), a.max(b), if a < b { 1 } else { -1 }));
                }
            }
        }
        edges.sort_unstable_by_key(|e| (e.0, e.1));
        let mut hole: Vec<(u32, u32)> = Vec::new();
        let mut k = 0;
        while k < edges.len() {
            let (a, b) = (edges[k].0, edges[k].1);
            let mut n = 0;
            while k < edges.len() && (edges[k].0, edges[k].1) == (a, b) {
                n += edges[k].2;
                k += 1;
            }
            match n {
                0 => {}
                // The triangles run a -> b: the hole runs b -> a.
                1 => hole.push((b, a)),
                -1 => hole.push((a, b)),
                // Several triangles on one side: not a simple hole.
                _ => return,
            }
        }
        if hole.is_empty() || hole.len() > 1 << 16 {
            return;
        }
        hole.sort_unstable();
        // Corners with more than one open edge leaving them are ambiguous.
        if hole.windows(2).any(|w| w[0].0 == w[1].0) {
            return;
        }
        let next = |v: u32| {
            hole.binary_search_by_key(&v, |e| e.0)
                .ok()
                .map(|i| hole[i].1)
        };
        let mut used = vec![false; hole.len()];
        let at = |c: u32| self.positions[rep[c as usize] as usize];
        let thin = |a: Vec3, b: Vec3, c: Vec3| {
            let longest = (b - a).length().max((c - b).length()).max((a - c).length());
            if longest <= 0.0 {
                0.0
            } else {
                (b - a).cross(c - a).length() / longest
            }
        };
        let mut added = Vec::new();
        for start in 0..hole.len() {
            if used[start] {
                continue;
            }
            // The loop from this edge.
            let mut lp = vec![hole[start].0];
            let mut v = hole[start].1;
            used[start] = true;
            let mut closed = false;
            while lp.len() <= MAX_LOOP {
                if v == lp[0] {
                    closed = true;
                    break;
                }
                lp.push(v);
                let Ok(i) = hole.binary_search_by_key(&v, |e| e.0) else {
                    break;
                };
                used[i] = true;
                match next(v) {
                    Some(w) => v = w,
                    None => break,
                }
            }
            if !closed || lp.len() < 3 {
                continue;
            }
            // The thinnest ear each time.
            let mut tris = Vec::with_capacity(lp.len() - 2);
            let mut ok = true;
            while lp.len() > 3 {
                let n = lp.len();
                let ear = |i: usize| thin(at(lp[(i + n - 1) % n]), at(lp[i]), at(lp[(i + 1) % n]));
                let (i, h) = (0..n)
                    .map(|i| (i, ear(i)))
                    .min_by(|x, y| x.1.total_cmp(&y.1))
                    .unwrap_or((0, f64::INFINITY));
                if h > width {
                    ok = false;
                    break;
                }
                tris.push([lp[(i + n - 1) % n], lp[i], lp[(i + 1) % n]]);
                lp.remove(i);
            }
            if !ok || thin(at(lp[0]), at(lp[1]), at(lp[2])) > width {
                continue;
            }
            tris.push([lp[0], lp[1], lp[2]]);
            added.extend(tris.into_iter().map(|t| t.map(|c| rep[c as usize])));
        }
        self.triangles.extend(added);
    }

    /// The edges, between equal positions, not matched by one running the
    /// other way: 0 for a closed mesh.
    pub fn open_edge_count(&self) -> usize {
        let bits = |p: Vec3| [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
        let (canon, _) = canonical(&self.positions, bits);
        open_edges(&self.triangles, &canon).len()
    }

    /// Closes the holes of a shell meant to be closed whose open edges run
    /// round simple loops lying nearly in a plane (a face missing from the
    /// file), each with a face of its own; `tol`: how far a loop's corners
    /// may lie off its plane, at least. Returns how many were closed.
    pub fn fill_flat_holes(&mut self, tol: f64) -> usize {
        let bits = |p: Vec3| [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
        let (canon, rep) = canonical(&self.positions, bits);
        // Directed edges left without their opposite.
        let mut e: Vec<(u32, u32)> = Vec::with_capacity(self.triangles.len() * 3);
        for t in &self.triangles {
            for k in 0..3 {
                let (a, b) = (canon[t[k] as usize], canon[t[(k + 1) % 3] as usize]);
                if a != b {
                    e.push((a, b));
                }
            }
        }
        e.sort_unstable();
        let mut open: Vec<(u32, u32)> = Vec::new();
        for g in e.chunk_by(|x, y| x == y) {
            let (a, b) = g[0];
            let back = e.partition_point(|x| *x < (b, a));
            let n_back = e[back..].iter().take_while(|x| **x == (b, a)).count();
            if g.len() > n_back {
                // Only sides of a hole: run once, never back.
                if g.len() > 1 || n_back > 0 {
                    return 0;
                }
                open.push((a, b));
            }
        }
        if open.is_empty() || open.len() > 65_536 {
            return 0;
        }
        // Each corner on the boundary once: simple loops.
        open.sort_unstable();
        if open.windows(2).any(|w| w[0].0 == w[1].0) {
            return 0;
        }
        let mut used = vec![false; open.len()];
        let mut loops: Vec<Vec<u32>> = Vec::new();
        for k in 0..open.len() {
            if used[k] {
                continue;
            }
            let start = open[k].0;
            let mut lp = vec![start];
            used[k] = true;
            let mut c = open[k].1;
            while c != start {
                let Ok(j) = open.binary_search_by_key(&c, |x| x.0) else {
                    return 0;
                };
                if used[j] || lp.len() > open.len() {
                    return 0;
                }
                used[j] = true;
                lp.push(c);
                c = open[j].1;
            }
            loops.push(lp);
        }
        if loops.len() > 64 {
            return 0;
        }
        // Every loop closed, or none: a flat loop by a face in its plane,
        // another (a crack between faces written apart) by the triangles
        // of least area, when they are a sliver of the whole.
        let total: f64 = self
            .triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| self.positions[i as usize]);
                (b - a).cross(c - a).length() / 2.0
            })
            .sum();
        // Two loops facing each other a little apart are the two sides of
        // a crack, not two missing faces: a face on each would leave a
        // wall inside.
        let boxes: Vec<Aabb> = loops
            .iter()
            .map(|lp| {
                let mut b = Aabb::EMPTY;
                lp.iter()
                    .for_each(|&c| b.add(self.positions[rep[c as usize] as usize]));
                b
            })
            .collect();
        for i in 0..boxes.len() {
            for j in i + 1..boxes.len() {
                let size = (boxes[i].max - boxes[i].min)
                    .length()
                    .max((boxes[j].max - boxes[j].min).length());
                if boxes[i].overlaps(&boxes[j], size * 0.01) {
                    return 0;
                }
            }
        }
        let mut caps: Vec<(Vec<u32>, Vec<[u32; 3]>)> = Vec::new();
        let mut patched = 0.0;
        for lp in &loops {
            if lp.len() < 3 {
                return 0;
            }
            let pts: Vec<Vec3> = lp
                .iter()
                .map(|&c| self.positions[rep[c as usize] as usize])
                .collect();
            if let Some(tris) = flat_cap(&pts, tol) {
                caps.push((lp.clone(), tris));
                continue;
            }
            let Some((tris, area)) = least_area_cap(&pts) else {
                return 0;
            };
            patched += area;
            caps.push((lp.clone(), tris));
        }
        if patched > total * 0.01 {
            return 0;
        }
        let n = caps.len();
        for (lp, tris) in caps {
            for t in tris {
                self.triangles.push(t.map(|k| rep[lp[k as usize] as usize]));
            }
        }
        n
    }

    /// Removes triangles written twice the same way round (a face of a
    /// shell repeated), keeping one of each; returns how many went.
    pub fn drop_duplicates(&mut self) -> usize {
        let bits = |p: Vec3| [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
        let (canon, _) = canonical(&self.positions, bits);
        let mut keys: Vec<([u32; 3], u32)> = self
            .triangles
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let c = t.map(|k| canon[k as usize]);
                // The same triangle from any of its corners.
                let r = (0..3).min_by_key(|&k| c[k]).unwrap_or(0);
                ([c[r], c[(r + 1) % 3], c[(r + 2) % 3]], i as u32)
            })
            .collect();
        keys.sort_unstable();
        let mut drop = vec![false; self.triangles.len()];
        let mut n = 0;
        for g in keys.chunk_by(|a, b| a.0 == b.0) {
            for &(_, i) in &g[1..] {
                drop[i as usize] = true;
                n += 1;
            }
        }
        if n > 0 {
            let mut k = 0;
            self.triangles.retain(|_| {
                k += 1;
                !drop[k - 1]
            });
        }
        n
    }

    /// Turns triangles over so that every edge shared by exactly two
    /// triangles runs opposite ways in them, as in a closed surface: a
    /// face written with its sense against the faces around it then agrees
    /// with them. Each connected part keeps the orientation most of its
    /// triangles have. Meshes already consistent are left as they are, at
    /// the cost of one sort; edges shared by more than two triangles pass
    /// no orientation on. Gives the number of triangles turned.
    pub fn orient_consistently(&mut self) -> usize {
        let bits = |p: Vec3| [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
        let (canon, _) = canonical(&self.positions, bits);
        // Undirected edges with the triangle and the way it runs them.
        let mut e: Vec<(u64, u32, bool)> = Vec::with_capacity(self.triangles.len() * 3);
        for (i, t) in self.triangles.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (canon[t[k] as usize], canon[t[(k + 1) % 3] as usize]);
                if a != b {
                    let key = (a.min(b) as u64) << 32 | a.max(b) as u64;
                    e.push((key, i as u32, a < b));
                }
            }
        }
        e.sort_unstable();
        let pairs: Vec<(u32, u32, bool)> = e
            .chunk_by(|x, y| x.0 == y.0)
            .filter(|g| g.len() == 2 && g[0].1 != g[1].1)
            .map(|g| (g[0].1, g[1].1, g[0].2 == g[1].2))
            .collect();
        if !pairs.iter().any(|p| p.2) {
            return 0;
        }
        // Neighbours of each triangle, with whether they disagree.
        let n = self.triangles.len();
        let mut start = vec![0u32; n + 1];
        for &(a, b, _) in &pairs {
            start[a as usize + 1] += 1;
            start[b as usize + 1] += 1;
        }
        for i in 0..n {
            start[i + 1] += start[i];
        }
        let mut fill = start.clone();
        let mut adj = vec![(0u32, false); pairs.len() * 2];
        for &(a, b, d) in &pairs {
            adj[fill[a as usize] as usize] = (b, d);
            fill[a as usize] += 1;
            adj[fill[b as usize] as usize] = (a, d);
            fill[b as usize] += 1;
        }
        // Each part walked from its first triangle: `flip` relative to it.
        let mut seen = vec![false; n];
        let mut flip = vec![false; n];
        let mut turned = 0;
        let mut part = Vec::new();
        let mut stack = Vec::new();
        for s in 0..n {
            if seen[s] {
                continue;
            }
            seen[s] = true;
            part.clear();
            stack.push(s as u32);
            while let Some(t) = stack.pop() {
                part.push(t);
                for &(u, d) in &adj[start[t as usize] as usize..start[t as usize + 1] as usize] {
                    if !seen[u as usize] {
                        seen[u as usize] = true;
                        flip[u as usize] = flip[t as usize] ^ d;
                        stack.push(u);
                    }
                }
            }
            // The orientation most of the part has is kept.
            let flipped = part.iter().filter(|&&t| flip[t as usize]).count();
            let turn_flipped = flipped * 2 <= part.len();
            for &t in &part {
                if flip[t as usize] == turn_flipped {
                    self.triangles[t as usize].swap(1, 2);
                    turned += 1;
                }
            }
        }
        turned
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

/// The face closing a loop lying nearly in a plane (within `tol`, or a
/// thousandth of its size), running it the other way round; `None` too
/// when the loop crosses itself in that plane.
fn flat_cap(pts: &[Vec3], tol: f64) -> Option<Vec<[u32; 3]>> {
    let nw = newell(pts) * -1.0;
    let n = nw.normalized()?;
    let mut b = Aabb::EMPTY;
    pts.iter().for_each(|p| b.add(*p));
    let size = (b.max - b.min).length();
    let mid = pts.iter().fold(Vec3::ZERO, |s, p| s + *p) * (1.0 / pts.len() as f64);
    let off = pts
        .iter()
        .map(|p| (*p - mid).dot(n).abs())
        .fold(0.0, f64::max);
    if off > tol.max(size * 1e-3) {
        return None;
    }
    let u = if n.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
    let u = n.cross(u).normalized()?;
    let v = n.cross(u);
    let flat: Vec<Vec2> = pts
        .iter()
        .map(|p| v2((*p - mid).dot(u), (*p - mid).dot(v)))
        .collect();
    let tris = crate::triangulate::triangulate_with(&flat, &[], true);
    // Covering the loop's area once: a simple polygon.
    let covered: f64 = tris
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|k| flat[k as usize]);
            ((b - a).x * (c - a).y - (b - a).y * (c - a).x).abs() / 2.0
        })
        .sum();
    let want = nw.length() / 2.0;
    (!tris.is_empty() && (covered - want).abs() <= want * 1e-6).then_some(tris)
}

/// The triangles of least area closing a loop (Liepa's hole filling),
/// running it the other way round, with their area; up to 256 corners.
fn least_area_cap(pts: &[Vec3]) -> Option<(Vec<[u32; 3]>, f64)> {
    let n = pts.len();
    if !(3..=256).contains(&n) {
        return None;
    }
    let area =
        |i: usize, m: usize, j: usize| (pts[m] - pts[i]).cross(pts[j] - pts[i]).length() / 2.0;
    let mut w = vec![0.0f64; n * n];
    let mut best = vec![0u16; n * n];
    for len in 2..n {
        for i in 0..n - len {
            let j = i + len;
            let (mut bw, mut bm) = (f64::INFINITY, i + 1);
            for m in i + 1..j {
                let c = w[i * n + m] + w[m * n + j] + area(i, m, j);
                if c < bw {
                    bw = c;
                    bm = m;
                }
            }
            w[i * n + j] = bw;
            best[i * n + j] = bm as u16;
        }
    }
    let total = w[n - 1];
    if !total.is_finite() {
        return None;
    }
    let mut tris = Vec::with_capacity(n - 2);
    let mut stack = vec![(0usize, n - 1)];
    while let Some((i, j)) = stack.pop() {
        if j < i + 2 {
            continue;
        }
        let m = best[i * n + j] as usize;
        tris.push([j as u32, m as u32, i as u32]);
        stack.push((i, m));
        stack.push((m, j));
    }
    Some((tris, total))
}

/// For each position, the index of its class of positions with one key
/// (ordered, not hashed: keys come from the file), and for each class one
/// of its positions.
fn canonical<K: Ord + Copy>(positions: &[Vec3], key: impl Fn(Vec3) -> K) -> (Vec<u32>, Vec<u32>) {
    let mut order: Vec<(K, u32)> = positions
        .iter()
        .enumerate()
        .map(|(i, p)| (key(*p), i as u32))
        .collect();
    order.sort_unstable();
    let mut canon = vec![0u32; positions.len()];
    let mut rep = Vec::new();
    for (k, &(c, i)) in order.iter().enumerate() {
        if k == 0 || order[k - 1].0 != c {
            rep.push(i);
        }
        canon[i as usize] = rep.len() as u32 - 1;
    }
    (canon, rep)
}

fn edge_key(a: u32, b: u32) -> u64 {
    (u64::from(a.min(b)) << 32) | u64::from(a.max(b))
}

/// The edges (by class, sorted) not matched by an edge running the other
/// way.
fn open_edges(triangles: &[[u32; 3]], canon: &[u32]) -> Vec<u64> {
    let mut edges: Vec<(u64, i32)> = Vec::with_capacity(triangles.len() * 3);
    for t in triangles {
        for k in 0..3 {
            let (a, b) = (canon[t[k] as usize], canon[t[(k + 1) % 3] as usize]);
            if a != b {
                edges.push((edge_key(a, b), if a < b { 1 } else { -1 }));
            }
        }
    }
    edges.sort_unstable_by_key(|e| e.0);
    let mut open = Vec::new();
    let mut k = 0;
    while k < edges.len() {
        let (e, mut n) = (edges[k].0, 0);
        while k < edges.len() && edges[k].0 == e {
            n += edges[k].1;
            k += 1;
        }
        if n != 0 {
            open.push(e);
        }
    }
    open
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::v3;

    /// The faces of a unit cube, facing out, but those in `skip`.
    fn cube_without(skip: &[usize]) -> Mesh {
        let faces = [
            [[0., 0., 0.], [0., 1., 0.], [1., 1., 0.], [1., 0., 0.]],
            [[0., 0., 1.], [1., 0., 1.], [1., 1., 1.], [0., 1., 1.]],
            [[0., 0., 0.], [1., 0., 0.], [1., 0., 1.], [0., 0., 1.]],
            [[0., 1., 0.], [0., 1., 1.], [1., 1., 1.], [1., 1., 0.]],
            [[0., 0., 0.], [0., 0., 1.], [0., 1., 1.], [0., 1., 0.]],
            [[1., 0., 0.], [1., 1., 0.], [1., 1., 1.], [1., 0., 1.]],
        ];
        let mut m = Mesh::default();
        for (k, f) in faces.iter().enumerate() {
            if !skip.contains(&k) {
                let pts: Vec<Vec3> = f.iter().map(|p| v3(p[0], p[1], p[2])).collect();
                m.add_polygon(&pts, &[]);
            }
        }
        m
    }

    #[test]
    fn a_missing_flat_face_is_put_back() {
        let mut m = cube_without(&[1]);
        assert!(m.open_edge_count() > 0);
        assert_eq!(m.fill_flat_holes(1e-7), 1);
        assert_eq!(m.open_edge_count(), 0);
        assert!((m.volume() - 1.0).abs() < 1e-12);
        assert!((m.area() - 6.0).abs() < 1e-12);
        // Two faces missing: one hole round a bend, not flat, and as
        // large as a third of the rest: left open.
        let mut m = cube_without(&[1, 5]);
        assert_eq!(m.fill_flat_holes(1e-7), 0);
    }

    #[test]
    fn a_crack_is_closed_by_the_least_area() {
        // A loop running along a bent line and back 1e-4 beside it (a
        // crack between faces written apart): closed by a strip as wide.
        let line: Vec<Vec3> = (0..=20)
            .map(|i| {
                let t = i as f64 / 20.0;
                v3(t, (t * 3.0).sin() * 0.3, t * t)
            })
            .collect();
        let mut lp = line.clone();
        lp.extend(line.iter().rev().map(|p| *p + v3(0.0, 0.0, 1e-4)));
        let (tris, area) = least_area_cap(&lp).unwrap();
        assert_eq!(tris.len(), lp.len() - 2);
        let length: f64 = line.windows(2).map(|w| (w[1] - w[0]).length()).sum();
        assert!(area < length * 1e-4 * 1.01, "{area}");
        // Not flat: no face in a plane closes it.
        assert!(flat_cap(&lp, 1e-7).is_none());
    }

    #[test]
    fn thin_holes_are_filled() {
        // A unit cube whose top face is drawn as two halves that miss each
        // other along the diagonal: a sliver `w` wide at the middle. Filled
        // when thinner than four times the tolerance, left open otherwise.
        let cube = |w: f64| {
            let mut m = Mesh::default();
            let faces = [
                [[0., 0., 0.], [0., 1., 0.], [1., 1., 0.], [1., 0., 0.]],
                [[0., 0., 0.], [1., 0., 0.], [1., 0., 1.], [0., 0., 1.]],
                [[0., 1., 0.], [0., 1., 1.], [1., 1., 1.], [1., 1., 0.]],
                [[0., 0., 0.], [0., 0., 1.], [0., 1., 1.], [0., 1., 0.]],
                [[1., 0., 0.], [1., 1., 0.], [1., 1., 1.], [1., 0., 1.]],
            ];
            for f in &faces {
                let pts: Vec<Vec3> = f.iter().map(|p| v3(p[0], p[1], p[2])).collect();
                m.add_polygon(&pts, &[]);
            }
            let d = w / 2f64.sqrt();
            let mid = v3(0.5 - d, 0.5 + d, 1.0);
            let (c0, c1, c2, c3) = (
                v3(0., 0., 1.),
                v3(1., 0., 1.),
                v3(1., 1., 1.),
                v3(0., 1., 1.),
            );
            m.add_polygon(&[c0, c1, c2], &[]);
            m.add_polygon(&[c0, mid, c2, c3], &[]);
            m
        };
        let mut m = cube(1e-4);
        assert!(m.open_edge_count() > 0);
        m.close_within(5e-5);
        assert_eq!(m.open_edge_count(), 0);
        assert!((m.volume() - 1.0).abs() < 1e-6);
        let mut wide = cube(1e-3);
        wide.close_within(5e-5);
        assert!(wide.open_edge_count() > 0);
    }

    #[test]
    fn repeated_points_are_joined() {
        // A unit cube written face by face, each face with its own corners
        // up to 20 µm off: closed within 0.1 mm, its volume kept.
        let c = |x: f64, y: f64, z: f64, k: f64| v3(x + 2e-5 * k, y - 1e-5 * k, z + 1e-5 * k);
        let faces = [
            [[0., 0., 0.], [0., 1., 0.], [1., 1., 0.], [1., 0., 0.]],
            [[0., 0., 1.], [1., 0., 1.], [1., 1., 1.], [0., 1., 1.]],
            [[0., 0., 0.], [1., 0., 0.], [1., 0., 1.], [0., 0., 1.]],
            [[0., 1., 0.], [0., 1., 1.], [1., 1., 1.], [1., 1., 0.]],
            [[0., 0., 0.], [0., 0., 1.], [0., 1., 1.], [0., 1., 0.]],
            [[1., 0., 0.], [1., 1., 0.], [1., 1., 1.], [1., 0., 1.]],
        ];
        let mut m = Mesh::default();
        for (k, f) in faces.iter().enumerate() {
            let pts: Vec<Vec3> = f
                .iter()
                .map(|p| c(p[0], p[1], p[2], (k % 3) as f64))
                .collect();
            m.add_polygon(&pts, &[]);
        }
        let open = |m: &Mesh| {
            let mut n = std::collections::HashMap::new();
            for t in &m.triangles {
                for k in 0..3 {
                    let (a, b) = (
                        m.positions[t[k] as usize],
                        m.positions[t[(k + 1) % 3] as usize],
                    );
                    let key = |p: Vec3| [p.x, p.y, p.z].map(|v| v.to_bits());
                    let (e, s) = if key(a) < key(b) {
                        ((key(a), key(b)), 1)
                    } else {
                        ((key(b), key(a)), -1)
                    };
                    *n.entry(e).or_insert(0) += s;
                }
            }
            n.values().filter(|v| **v != 0).count()
        };
        assert!(open(&m) > 0);
        m.close_within(1e-4);
        assert_eq!(open(&m), 0);
        assert!((m.volume() - 1.0).abs() < 1e-3);
        // A closed thin plate (1 µm) is left as it is.
        let mut plate = Mesh::default();
        for f in &faces {
            let pts: Vec<Vec3> = f.iter().map(|p| v3(p[0], p[1], p[2] * 1e-6)).collect();
            plate.add_polygon(&pts, &[]);
        }
        let before = plate.clone();
        plate.close_within(1e-4);
        assert_eq!(plate, before);
    }

    #[test]
    fn t_junctions_are_split() {
        // A triangle over the edge y = 0 from x = 0 to 2, two below it
        // meeting at x = 1, a vertex the upper triangle does not have.
        let mut m = Mesh {
            positions: vec![
                v3(0.0, 0.0, 0.0),
                v3(2.0, 0.0, 0.0),
                v3(0.0, 1.0, 0.0),
                v3(1.0, 0.0, 0.0),
                v3(0.0, -1.0, 0.0),
                v3(2.0, -1.0, 0.0),
            ],
            uv: vec![
                v2(0.0, 0.0),
                v2(1.0, 0.0),
                v2(0.0, 1.0),
                v2(0.5, 0.0),
                v2(0.0, -1.0),
                v2(1.0, -1.0),
            ],
            triangles: vec![[0, 1, 2], [3, 0, 4], [1, 3, 5], [3, 4, 5]],
        };
        let area = m.area();
        m.split_t_junctions();
        assert_eq!(m.triangles.len(), 5);
        assert!((m.area() - area).abs() < 1e-12);
        // Every inner edge is now shared: only the 5 outline edges remain.
        let mut count = std::collections::HashMap::new();
        for t in &m.triangles {
            for k in 0..3 {
                let (a, b) = (
                    m.positions[t[k] as usize],
                    m.positions[t[(k + 1) % 3] as usize],
                );
                let key = |p: Vec3| [p.x, p.y, p.z].map(|v| (v * 1e6).round() as i64);
                let (e, s) = if key(a) < key(b) {
                    ((key(a), key(b)), 1)
                } else {
                    ((key(b), key(a)), -1)
                };
                *count.entry(e).or_insert(0) += s;
            }
        }
        assert_eq!(count.values().filter(|n| **n != 0).count(), 5);
        // The new corner's texture coordinates are interpolated.
        let k = m.positions.len() - 1;
        assert_eq!((m.positions[k], m.uv[k]), (v3(1.0, 0.0, 0.0), v2(0.5, 0.0)));
    }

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
