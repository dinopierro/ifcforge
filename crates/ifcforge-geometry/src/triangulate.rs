// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Triangulation of polygons with holes: holes are bridged into the outer
//! boundary, then ears are clipped. Always terminates, also on degenerate
//! input (collinear or repeated points, self-intersections), and never
//! panics.

use crate::math::Vec2;

fn area2(a: Vec2, b: Vec2, c: Vec2) -> f64 {
    (b - a).cross(c - a)
}

/// Whether `p` lies inside or on triangle `abc` (anticlockwise).
fn in_triangle(p: Vec2, a: Vec2, b: Vec2, c: Vec2, eps: f64) -> bool {
    area2(a, b, p) >= -eps && area2(b, c, p) >= -eps && area2(c, a, p) >= -eps
}

/// Triangles (indices into `outer` followed by every hole, in order) of a
/// polygon. The outer boundary may run either way; holes the other way
/// round are accepted too.
pub fn triangulate(outer: &[Vec2], holes: &[&[Vec2]]) -> Vec<[u32; 3]> {
    triangulate_with(outer, holes, true)
}

/// As [`triangulate`]; `keep_straight`: the vertices where the boundary
/// goes straight on are corners of the triangles too (planar faces, whose
/// neighbours share them). Off for cells of a surface's parameter space,
/// whose straight runs are the cell's own sides.
pub fn triangulate_with(outer: &[Vec2], holes: &[&[Vec2]], keep_straight: bool) -> Vec<[u32; 3]> {
    // Turned a little, so that axis-aligned input (most of it) puts no two
    // vertices on one horizontal: bridges then never run along edges.
    let turn = |p: &Vec2| Vec2 {
        x: 0.8 * p.x - 0.6 * p.y,
        y: 0.6 * p.x + 0.8 * p.y,
    };
    let mut pts: Vec<Vec2> =
        Vec::with_capacity(outer.len() + holes.iter().map(|h| h.len()).sum::<usize>());
    pts.extend(outer.iter().map(turn));
    let mut ring: Vec<usize> = (0..outer.len()).collect();
    // Scale for the tolerances.
    let mut size: f64 = 0.0;
    for p in &pts {
        size = size.max(p.x.abs()).max(p.y.abs());
    }
    let eps = (size * size * 1e-14).max(1e-300);
    // Crossings by less than a millionth of the size are rounding.
    let near = size * 1e-6;
    untangle(&mut ring, &pts, near);
    if signed(&ring, &pts) < 0.0 {
        ring.reverse();
    }
    let mut hole_rings = Vec::new();
    for h in holes {
        let start = pts.len();
        pts.extend(h.iter().map(turn));
        let mut hr: Vec<usize> = (start..start + h.len()).collect();
        untangle(&mut hr, &pts, near);
        if hr.len() < 3 {
            continue;
        }
        if signed(&hr, &pts) > 0.0 {
            hr.reverse();
        }
        hole_rings.push(hr);
    }
    touch_outer(&mut ring, &hole_rings, &pts, near);
    // Holes from the rightmost one.
    hole_rings.sort_by(|a, b| {
        let mx = |r: &Vec<usize>| {
            r.iter()
                .map(|&i| pts[i].x)
                .fold(f64::NEG_INFINITY, f64::max)
        };
        mx(b).total_cmp(&mx(a))
    });
    for h in hole_rings {
        bridge(&mut ring, &h, &pts, eps);
    }
    let mut out = Vec::new();
    for piece in split_pinches(ring, &pts) {
        out.extend(clip(piece, &pts, eps, keep_straight));
    }
    out
}

/// Corners of holes lying on a side of the outer ring (a hole touching
/// the boundary), put in the ring there too, so that the region can be
/// split at the point where they touch ([`split_pinches`]).
fn touch_outer(ring: &mut Vec<usize>, holes: &[Vec<usize>], pts: &[Vec2], near: f64) {
    let corners: usize = holes.iter().map(|h| h.len()).sum();
    if corners == 0 || corners.saturating_mul(ring.len()) > 1_000_000 {
        return;
    }
    let mut on: Vec<(usize, f64, usize)> = Vec::new();
    let n = ring.len();
    for &h in holes.iter().flatten() {
        let p = pts[h];
        for i in 0..n {
            let (a, b) = (pts[ring[i]], pts[ring[(i + 1) % n]]);
            let d = b - a;
            let len2 = d.dot(d);
            if len2 <= near * near {
                continue;
            }
            let t = (p - a).dot(d) / len2;
            let off = (p - a).x * d.y - (p - a).y * d.x;
            if t > 0.0 && t < 1.0 && off.abs() <= near * len2.sqrt() && p != a && p != b {
                on.push((i, t, h));
                break;
            }
        }
    }
    if on.is_empty() {
        return;
    }
    // From the last side back, along each side in order.
    on.sort_by(|x, y| y.0.cmp(&x.0).then(y.1.total_cmp(&x.1)));
    for (i, _, h) in on {
        ring.insert(i + 1, h);
    }
}

/// Splits a ring where it passes twice through one point by different
/// vertices (a hole touching the outer boundary, or another hole, at two
/// corners cuts the region in two), when both parts enclose area the
/// same way: each part is then a polygon of its own.
fn split_pinches(ring: Vec<usize>, pts: &[Vec2]) -> Vec<Vec<usize>> {
    let mut todo = vec![ring];
    let mut done = Vec::new();
    while let Some(r) = todo.pop() {
        if done.len() + todo.len() > 256 {
            done.push(r);
            continue;
        }
        match pinch(&r, pts) {
            Some((i, j)) => {
                let a: Vec<usize> = r[i..j].to_vec();
                let mut b: Vec<usize> = r[j..].to_vec();
                b.extend_from_slice(&r[..i]);
                todo.push(a);
                todo.push(b);
            }
            None => done.push(r),
        }
    }
    done
}

/// Positions `i < j` of two different vertices at one point, not next to
/// each other, whose split leaves two parts turning anticlockwise.
fn pinch(r: &[usize], pts: &[Vec2]) -> Option<(usize, usize)> {
    let n = r.len();
    if n < 6 {
        return None;
    }
    let key = |k: usize| (pts[r[k]].x.to_bits(), pts[r[k]].y.to_bits());
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_unstable_by_key(|&k| key(k));
    for g in order.chunk_by(|&a, &b| key(a) == key(b)) {
        for (x, &i) in g.iter().enumerate() {
            for &j in &g[x + 1..] {
                let (i, j) = (i.min(j), i.max(j));
                if j - i < 3 || n - (j - i) < 3 {
                    continue;
                }
                let a = signed(&r[i..j], pts);
                let mut b: Vec<usize> = r[j..].to_vec();
                b.extend_from_slice(&r[..i]);
                if a > 0.0 && signed(&b, pts) > 0.0 {
                    return Some((i, j));
                }
            }
        }
    }
    None
}

/// Removes the loops a ring makes where it crosses itself (not valid,
/// but written: small notches drawn back over their own edge), which ear
/// clipping cannot handle. At each crossing the ring is cut in two and the
/// part enclosing less is dropped, until the ring is simple.
fn untangle(ring: &mut Vec<usize>, pts: &[Vec2], near: f64) {
    let mut cuts = 0;
    while ring.len() > 3 && cuts < 256 {
        let Some((i, j)) = crossing(ring, pts, near) else {
            return;
        };
        let inner: Vec<usize> = ring[i + 1..=j].to_vec();
        let mut outer: Vec<usize> = ring[j + 1..].to_vec();
        outer.extend_from_slice(&ring[..=i]);
        *ring = if signed(&inner, pts).abs() < signed(&outer, pts).abs() {
            outer
        } else {
            inner
        };
        cuts += 1;
    }
}

/// Two edges `i < j` of a ring that cross each other properly, each end
/// at least `near` (a distance) from the other edge's line, found by a
/// sweep over x.
fn crossing(ring: &[usize], pts: &[Vec2], near: f64) -> Option<(usize, usize)> {
    let n = ring.len();
    let edge = |i: usize| (pts[ring[i]], pts[ring[(i + 1) % n]]);
    let mut order: Vec<(f64, usize)> = (0..n)
        .map(|i| {
            let (a, b) = edge(i);
            (a.x.min(b.x), i)
        })
        .collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (k, &(_, i)) in order.iter().enumerate() {
        let (a, b) = edge(i);
        let (xmax, ylo, yhi) = (a.x.max(b.x), a.y.min(b.y), a.y.max(b.y));
        for &(xmin, j) in &order[k + 1..] {
            if xmin > xmax {
                break;
            }
            if (i + 1) % n == j || (j + 1) % n == i {
                continue;
            }
            let (c, d) = edge(j);
            if c.y.max(d.y) < ylo || c.y.min(d.y) > yhi {
                continue;
            }
            let (d1, d2) = (area2(c, d, a), area2(c, d, b));
            let (d3, d4) = (area2(a, b, c), area2(a, b, d));
            // Each end at least `near` from the other edge's line.
            let (lab, lcd) = ((b - a).length(), (d - c).length());
            let clear = d1.abs().min(d2.abs()) > near * lcd && d3.abs().min(d4.abs()) > near * lab;
            if clear && d1 * d2 < 0.0 && d3 * d4 < 0.0 {
                return Some((i.min(j), i.max(j)));
            }
        }
    }
    None
}

fn signed(ring: &[usize], pts: &[Vec2]) -> f64 {
    let n = ring.len();
    (0..n)
        .map(|i| pts[ring[i]].cross(pts[ring[(i + 1) % n]]))
        .sum::<f64>()
}

/// Joins a hole to the ring through a bridge from its rightmost vertex.
fn bridge(ring: &mut Vec<usize>, hole: &[usize], pts: &[Vec2], eps: f64) {
    let (hi, &m) = match hole
        .iter()
        .enumerate()
        .max_by(|a, b| pts[*a.1].x.total_cmp(&pts[*b.1].x))
    {
        Some(x) => x,
        None => return,
    };
    let mp = pts[m];
    // Nearest edge hit by a ray towards +x.
    let n = ring.len();
    let mut best: Option<(f64, usize)> = None;
    for i in 0..n {
        let (a, b) = (pts[ring[i]], pts[ring[(i + 1) % n]]);
        if (a.y > mp.y) == (b.y > mp.y) && !(a.y == mp.y || b.y == mp.y) {
            continue;
        }
        if (a.y - b.y).abs() < 1e-300 {
            continue;
        }
        let t = (mp.y - a.y) / (b.y - a.y);
        if !(0.0..=1.0).contains(&t) {
            continue;
        }
        let x = a.x + t * (b.x - a.x);
        if x < mp.x - 1e-12 {
            continue;
        }
        if best.is_none_or(|(bx, _)| x < bx) {
            best = Some((x, i));
        }
    }
    let target = match best {
        Some((x, i)) => {
            let (ia, ib) = (i, (i + 1) % n);
            let (a, b) = (pts[ring[ia]], pts[ring[ib]]);
            let hit = Vec2 { x, y: mp.y };
            // The endpoint with the larger x is visible unless a reflex
            // vertex lies in the triangle (m, hit, p): take the one with
            // the smallest angle to the ray then.
            let mut p = if a.x > b.x { ia } else { ib };
            let pv = pts[ring[p]];
            let mut best_angle = f64::INFINITY;
            for j in 0..n {
                let q = pts[ring[j]];
                if j == p || (q - mp).length() < 1e-15 {
                    continue;
                }
                let prev = pts[ring[(j + n - 1) % n]];
                let next = pts[ring[(j + 1) % n]];
                let reflex = area2(prev, q, next) <= 0.0;
                if reflex && tri_contains(q, mp, hit, pv, eps) {
                    let d = q - mp;
                    let angle = d.y.abs().atan2(d.x);
                    if angle < best_angle {
                        best_angle = angle;
                        p = j;
                    }
                }
            }
            p
        }
        None => {
            // No edge to the right: the nearest vertex.
            (0..n)
                .min_by(|&a, &b| {
                    (pts[ring[a]] - mp)
                        .length()
                        .total_cmp(&(pts[ring[b]] - mp).length())
                })
                .unwrap_or(0)
        }
    };
    // A vertex already used by an earlier bridge appears more than once:
    // join at the copy whose corner (anticlockwise from the next edge to
    // the previous one) holds the direction to the hole.
    let target = {
        let v = pts[ring[target]];
        let d = mp - v;
        let ccw = |from: Vec2, to: Vec2| {
            let a = from.cross(to).atan2(from.dot(to));
            if a < 0.0 {
                a + std::f64::consts::TAU
            } else {
                a
            }
        };
        (0..n)
            .filter(|&j| (pts[ring[j]] - v).length() < 1e-15)
            .find(|&j| {
                let prev = pts[ring[(j + n - 1) % n]] - v;
                let next = pts[ring[(j + 1) % n]] - v;
                ccw(next, d) < ccw(next, prev)
            })
            .unwrap_or(target)
    };
    let mut joined = Vec::with_capacity(ring.len() + hole.len() + 2);
    joined.extend_from_slice(&ring[..=target]);
    for k in 0..=hole.len() {
        joined.push(hole[(hi + k) % hole.len()]);
    }
    joined.push(ring[target]);
    joined.extend_from_slice(&ring[target + 1..]);
    *ring = joined;
}

fn tri_contains(p: Vec2, a: Vec2, b: Vec2, c: Vec2, eps: f64) -> bool {
    if area2(a, b, c) >= 0.0 {
        in_triangle(p, a, b, c, eps)
    } else {
        in_triangle(p, a, c, b, eps)
    }
}

/// Removes vertices whose two edges are collinear (the turn within 1e-9
/// radians), until none is left or three vertices remain. `pos` indexes
/// `ring`, so that the vertices dropped can be found again.
fn drop_straight(pos: &mut Vec<usize>, ring: &[usize], pts: &[Vec2]) {
    let straight = |a: Vec2, b: Vec2, c: Vec2| {
        let (u, v) = (b - a, c - b);
        let (lu, lv) = (u.length(), v.length());
        lu < 1e-15 || lv < 1e-15 || u.cross(v).abs() <= 1e-9 * lu * lv
    };
    let at = |p: usize| pts[ring[p]];
    let mut changed = true;
    while changed && pos.len() > 3 {
        changed = false;
        let mut k = 0;
        while k < pos.len() && pos.len() > 3 {
            let n = pos.len();
            let (a, b, c) = (at(pos[(k + n - 1) % n]), at(pos[k]), at(pos[(k + 1) % n]));
            if straight(a, b, c) {
                pos.remove(k);
                changed = true;
            } else {
                k += 1;
            }
        }
    }
}

/// Puts back the vertices `drop_straight` removed that lie inside the
/// edge between two kept ones: the triangle on that edge is split into a
/// fan, so that the triangles share every boundary vertex with the faces
/// built along the same edge (the sides of an extrusion), and the mesh
/// has no T-junctions there.
fn restore_straight(out: &mut Vec<[u32; 3]>, ring: &[usize], kept: &[usize], pts: &[Vec2]) {
    let (n, m) = (ring.len(), kept.len());
    if m == n || m < 3 || out.is_empty() {
        return;
    }
    let mut edges: Vec<(u32, u32, usize)> = Vec::with_capacity(out.len() * 3);
    for (i, t) in out.iter().enumerate() {
        for e in 0..3 {
            edges.push((t[e], t[(e + 1) % 3], i));
        }
    }
    edges.sort_unstable();
    let has = |t: &[u32; 3], a: u32, c: u32| (0..3).find(|&e| t[e] == a && t[(e + 1) % 3] == c);
    for k in 0..m {
        let (p, q) = (kept[k], kept[(k + 1) % m]);
        let (a, c) = (ring[p] as u32, ring[q] as u32);
        let (pa, pc) = (pts[ring[p]], pts[ring[q]]);
        let d = pc - pa;
        let l2 = d.dot(d);
        if l2 <= 0.0 {
            continue;
        }
        // The vertices dropped between them, in order along the edge
        // (spikes, which run out and back, are not on it).
        let mut mids = Vec::new();
        let mut last = 1e-9;
        let mut g = (p + 1) % n;
        while g != q {
            let w = pts[ring[g]] - pa;
            let t = w.dot(d) / l2;
            if t > last && t < 1.0 - 1e-9 && d.cross(w).abs() <= 1e-7 * l2 {
                mids.push(ring[g] as u32);
                last = t;
            }
            g = (g + 1) % n;
        }
        if mids.is_empty() {
            continue;
        }
        let from = edges.partition_point(|e| (e.0, e.1) < (a, c));
        let found = edges[from..]
            .iter()
            .take_while(|e| (e.0, e.1) == (a, c))
            .map(|e| e.2)
            .find(|&i| has(&out[i], a, c).is_some())
            .or_else(|| out.iter().position(|t| has(t, a, c).is_some()));
        let Some(ti) = found else {
            continue;
        };
        let Some(e) = has(&out[ti], a, c) else {
            continue;
        };
        let x = out[ti][(e + 2) % 3];
        out[ti] = [a, mids[0], x];
        for w in mids.windows(2) {
            out.push([w[0], w[1], x]);
        }
        out.push([mids[mids.len() - 1], c, x]);
    }
}

/// Ear clipping of an anticlockwise ring (with bridges).
fn clip(mut ring: Vec<usize>, pts: &[Vec2], eps: f64, keep_straight: bool) -> Vec<[u32; 3]> {
    let mut out = Vec::with_capacity(ring.len().saturating_sub(2));
    // Drop consecutive duplicates.
    ring.dedup_by(|a, b| (pts[*a] - pts[*b]).length() < 1e-15);
    while ring.len() > 1 && (pts[ring[0]] - pts[ring[ring.len() - 1]]).length() < 1e-15 {
        ring.pop();
    }
    // Vertices where the boundary goes straight on (or turns back), within
    // rounding noise, are dropped: a diagonal through them could otherwise
    // leave the polygon. Their neighbours' triangles still cover the area.
    let full = ring;
    let mut kept: Vec<usize> = (0..full.len()).collect();
    drop_straight(&mut kept, &full, pts);
    let mut ring: Vec<usize> = kept.iter().map(|&p| full[p]).collect();
    let mut guard = 0usize;
    let mut i = 0usize;
    while ring.len() > 3 {
        let n = ring.len();
        let (ia, ib, ic) = ((i + n - 1) % n, i % n, (i + 1) % n);
        let (a, b, c) = (pts[ring[ia]], pts[ring[ib]], pts[ring[ic]]);
        let convex = area2(a, b, c) > eps;
        let mut ear = convex;
        if ear {
            for (k, &j) in ring.iter().enumerate() {
                if k == ia || k == ib || k == ic {
                    continue;
                }
                let p = pts[j];
                // Points equal to a corner (bridge duplicates) do not block.
                if (p - a).length() < 1e-15 || (p - b).length() < 1e-15 || (p - c).length() < 1e-15
                {
                    continue;
                }
                // Inside blocks, and so does a vertex on the new diagonal
                // `ca` (it would not be a diagonal); vertices on the ring's
                // own edges `ab` and `bc` (where bridges run alongside)
                // do not.
                if area2(a, b, p) > eps && area2(b, c, p) > eps && area2(c, a, p) >= -eps {
                    ear = false;
                    break;
                }
            }
        }
        if ear {
            out.push([ring[ia] as u32, ring[ib] as u32, ring[ic] as u32]);
            ring.remove(ib);
            guard = 0;
            i = ib.saturating_sub(1);
            continue;
        }
        i += 1;
        guard += 1;
        if guard > n {
            // No proper ear: drop a degenerate vertex, or cut the most
            // convex one, so that the loop always ends.
            let k = (0..n)
                .find(|&k| {
                    let (a, b, c) = (
                        pts[ring[(k + n - 1) % n]],
                        pts[ring[k]],
                        pts[ring[(k + 1) % n]],
                    );
                    area2(a, b, c).abs() <= eps
                })
                .unwrap_or_else(|| {
                    (0..n)
                        .max_by(|&x, &y| {
                            let ar = |k: usize| {
                                area2(
                                    pts[ring[(k + n - 1) % n]],
                                    pts[ring[k]],
                                    pts[ring[(k + 1) % n]],
                                )
                            };
                            ar(x).total_cmp(&ar(y))
                        })
                        .unwrap_or(0)
                });
            let (a, b, c) = (ring[(k + n - 1) % n], ring[k], ring[(k + 1) % n]);
            if area2(pts[a], pts[b], pts[c]) > eps {
                out.push([a as u32, b as u32, c as u32]);
            }
            ring.remove(k);
            guard = 0;
            i = 0;
        }
    }
    if ring.len() == 3 {
        let (a, b, c) = (ring[0], ring[1], ring[2]);
        if area2(pts[a], pts[b], pts[c]) > eps {
            out.push([a as u32, b as u32, c as u32]);
        }
    }
    if keep_straight {
        restore_straight(&mut out, &full, &kept, pts);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::v2;

    fn area(pts: &[Vec2], tris: &[[u32; 3]]) -> f64 {
        tris.iter()
            .map(|t| area2(pts[t[0] as usize], pts[t[1] as usize], pts[t[2] as usize]) / 2.0)
            .sum()
    }

    #[test]
    fn straight_vertices_are_kept() {
        // A rectangle with a vertex in the middle of its top edge (as in
        // a profile whose sides are built along it): every vertex is used,
        // so that the cap meets the side faces without a T-junction.
        let outer = [
            v2(0.0, 0.0),
            v2(4.0, 0.0),
            v2(4.0, 1.0),
            v2(2.0, 1.0),
            v2(0.0, 1.0),
        ];
        let tris = triangulate(&outer, &[]);
        assert_eq!(tris.len(), 3);
        assert!((area(&outer, &tris) - 4.0).abs() < 1e-12);
        for i in 0..5u32 {
            assert!(tris.iter().any(|t| t.contains(&i)), "vertex {i} unused");
        }
        // A spike out of the top edge and back is not put back.
        let spiked = [
            v2(0.0, 0.0),
            v2(4.0, 0.0),
            v2(4.0, 1.0),
            v2(2.0, 1.0),
            v2(2.0, 3.0),
            v2(2.0, 1.0),
            v2(0.0, 1.0),
        ];
        let tris = triangulate(&spiked, &[]);
        assert!((area(&spiked, &tris) - 4.0).abs() < 1e-12);
        assert!(tris.iter().all(|t| !t.contains(&4)));
    }

    #[test]
    fn self_crossing_notch_with_a_hole() {
        // A 10 x 10 square whose top edge makes a small notch crossing
        // itself, with a 4 x 4 hole: the hole is still cut.
        let outer = [
            v2(0.0, 0.0),
            v2(10.0, 0.0),
            v2(10.0, 10.0),
            v2(5.0, 10.0),
            v2(5.5, 9.5),
            v2(6.0, 10.5),
            v2(0.0, 10.0),
        ];
        let hole = [v2(3.0, 3.0), v2(3.0, 7.0), v2(7.0, 7.0), v2(7.0, 3.0)];
        let t = triangulate(&outer, &[&hole]);
        let mut pts = outer.to_vec();
        pts.extend_from_slice(&hole);
        let unsigned: f64 = t
            .iter()
            .map(|t| area2(pts[t[0] as usize], pts[t[1] as usize], pts[t[2] as usize]).abs() / 2.0)
            .sum();
        // No triangle overlaps another or the hole.
        assert!((unsigned - area(&pts, &t)).abs() < 1e-9, "{unsigned}");
        // The notch's lobe is dropped: the outline runs from (10, 10)
        // straight to (6, 10.5), 102.5 m² less the hole.
        assert!((unsigned - 86.5).abs() < 1e-9, "{unsigned}");
    }

    #[test]
    fn closing_overshoot_is_not_a_crossing() {
        // A quarter disc whose arc ends 4 nm past the corner it closes on:
        // rounding, not a loop to remove.
        let mut p = vec![v2(0.0, 0.1), v2(0.0, 0.0)];
        for k in 0..=8 {
            let a = std::f64::consts::FRAC_PI_2 * f64::from(k) / 8.0;
            p.push(v2(0.1 * a.cos(), 0.1 * a.sin()));
        }
        *p.last_mut().unwrap() = v2(3e-9, 0.1 - 3e-9);
        let t = triangulate(&p, &[]);
        assert_eq!(t.len(), p.len() - 2);
    }

    #[test]
    fn square_with_two_holes() {
        let outer = [v2(0.0, 0.0), v2(10.0, 0.0), v2(10.0, 10.0), v2(0.0, 10.0)];
        let h1 = [v2(1.0, 1.0), v2(1.0, 3.0), v2(3.0, 3.0), v2(3.0, 1.0)];
        let h2 = [v2(6.0, 6.0), v2(8.0, 6.0), v2(8.0, 8.0), v2(6.0, 8.0)];
        let t = triangulate(&outer, &[&h1, &h2]);
        let mut all = outer.to_vec();
        all.extend(h1);
        all.extend(h2);
        assert!((area(&all, &t) - 92.0).abs() < 1e-9, "{}", area(&all, &t));
        assert!(t.iter().all(|t| area2(
            all[t[0] as usize],
            all[t[1] as usize],
            all[t[2] as usize]
        ) > 0.0));
    }

    /// Triangles of `outer` with `holes`: total area, with every triangle
    /// counted positive (overlaps would show).
    fn covered(outer: &[Vec2], holes: &[Vec<Vec2>]) -> f64 {
        let hs: Vec<&[Vec2]> = holes.iter().map(|h| h.as_slice()).collect();
        let t = triangulate(outer, &hs);
        let mut all = outer.to_vec();
        for h in holes {
            all.extend_from_slice(h);
        }
        t.iter()
            .map(|t| area2(all[t[0] as usize], all[t[1] as usize], all[t[2] as usize]).abs() / 2.0)
            .sum()
    }

    fn square(x: f64, y: f64, s: f64) -> Vec<Vec2> {
        vec![v2(x, y), v2(x, y + s), v2(x + s, y + s), v2(x + s, y)]
    }

    #[test]
    fn holes_on_one_baseline() {
        // Letters cut from a sign: the holes' corners share a horizontal.
        let outer = [v2(0.0, 0.0), v2(10.0, 0.0), v2(10.0, 2.0), v2(0.0, 2.0)];
        let holes: Vec<Vec<Vec2>> = (0..4)
            .map(|i| square(1.0 + 2.0 * i as f64, 0.5, 1.0))
            .collect();
        let a = covered(&outer, &holes);
        assert!((a - 16.0).abs() < 1e-9, "{a}");
    }

    #[test]
    fn holes_bridged_to_one_vertex() {
        // Every ray from the holes hits the same edge, so every bridge
        // ends at the same corner of the outer boundary.
        let outer = [v2(0.0, 0.0), v2(10.0, 0.0), v2(10.0, 10.0), v2(0.0, 10.0)];
        let holes: Vec<Vec<Vec2>> = (0..5)
            .map(|i| square(8.0 - 0.3 * i as f64, 1.0 + 1.7 * i as f64, 0.5))
            .collect();
        let a = covered(&outer, &holes);
        assert!((a - (100.0 - 5.0 * 0.25)).abs() < 1e-9, "{a}");
    }

    #[test]
    fn hole_touching_a_side_of_the_outer_boundary() {
        // A triangular hole with a corner on the left side of the square
        // (not at one of its corners): the region is still covered once.
        let outer = [v2(0.0, 0.0), v2(4.0, 0.0), v2(4.0, 4.0), v2(0.0, 4.0)];
        let hole = [v2(0.0, 2.0), v2(3.0, 1.0), v2(3.0, 3.0)];
        let tris = triangulate_with(&outer, &[&hole], true);
        let pts: Vec<Vec2> = outer.iter().chain(hole.iter()).copied().collect();
        let mut total = 0.0;
        for t in &tris {
            let [a, b, c] = t.map(|i| pts[i as usize]);
            let ar = ((b - a).x * (c - a).y - (b - a).y * (c - a).x) / 2.0;
            assert!(ar > -1e-12, "a triangle turned the other way");
            total += ar;
        }
        assert!((total - 13.0).abs() < 1e-9, "area {total}");
    }

    #[test]
    fn hole_touching_the_outer_boundary_twice() {
        // A diamond hole whose left and right corners are corners of the
        // outer boundary: the region falls in two parts, both covered.
        let outer = [
            (0.0, 0.0),
            (4.0, 0.0),
            (4.0, 2.0),
            (4.0, 4.0),
            (0.0, 4.0),
            (0.0, 2.0),
        ]
        .map(|(x, y)| v2(x, y));
        let hole = [(0.0, 2.0), (2.0, 1.0), (4.0, 2.0), (2.0, 3.0)].map(|(x, y)| v2(x, y));
        let mut pts = outer.to_vec();
        pts.extend_from_slice(&hole);
        let tris = triangulate(&outer, &[&hole]);
        assert!(
            (area(&pts, &tris) - 12.0).abs() < 1e-9,
            "{}",
            area(&pts, &tris)
        );
        assert!((covered(&outer, &[hole.to_vec()]) - 12.0).abs() < 1e-9);
    }

    #[test]
    fn concave_and_clockwise() {
        // An L, given clockwise.
        let mut l = vec![
            v2(0.0, 0.0),
            v2(4.0, 0.0),
            v2(4.0, 1.0),
            v2(1.0, 1.0),
            v2(1.0, 4.0),
            v2(0.0, 4.0),
        ];
        l.reverse();
        let t = triangulate(&l, &[]);
        assert_eq!(t.len(), 4);
        assert!((area(&l, &t) - 7.0).abs() < 1e-9);
    }

    #[test]
    fn degenerate_input_terminates() {
        let p = [
            v2(0.0, 0.0),
            v2(1.0, 0.0),
            v2(2.0, 0.0),
            v2(1.0, 0.0),
            v2(0.0, 0.0),
        ];
        let _ = triangulate(&p, &[]);
        let star: Vec<Vec2> = (0..10)
            .map(|i| {
                let a = i as f64 * 0.6283;
                let r = if i % 2 == 0 { 1.0 } else { 3.0 };
                v2(r * a.cos(), r * a.sin())
            })
            .collect();
        let t = triangulate(&star, &[]);
        assert_eq!(t.len(), 8);
    }
}
