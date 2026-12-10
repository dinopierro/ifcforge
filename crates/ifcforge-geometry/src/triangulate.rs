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
    if signed(&ring, &pts) < 0.0 {
        ring.reverse();
    }
    // Scale for the tolerances.
    let mut size: f64 = 0.0;
    for p in &pts {
        size = size.max(p.x.abs()).max(p.y.abs());
    }
    let eps = (size * size * 1e-14).max(1e-300);
    let mut hole_rings = Vec::new();
    for h in holes {
        let start = pts.len();
        pts.extend(h.iter().map(turn));
        let mut hr: Vec<usize> = (start..start + h.len()).collect();
        if hr.len() < 3 {
            continue;
        }
        if signed(&hr, &pts) > 0.0 {
            hr.reverse();
        }
        hole_rings.push(hr);
    }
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
    clip(ring, &pts, eps)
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
/// radians), until none is left or three vertices remain.
fn drop_straight(ring: &mut Vec<usize>, pts: &[Vec2]) {
    let straight = |a: Vec2, b: Vec2, c: Vec2| {
        let (u, v) = (b - a, c - b);
        let (lu, lv) = (u.length(), v.length());
        lu < 1e-15 || lv < 1e-15 || u.cross(v).abs() <= 1e-9 * lu * lv
    };
    let mut changed = true;
    while changed && ring.len() > 3 {
        changed = false;
        let mut k = 0;
        while k < ring.len() && ring.len() > 3 {
            let n = ring.len();
            let (a, b, c) = (
                pts[ring[(k + n - 1) % n]],
                pts[ring[k]],
                pts[ring[(k + 1) % n]],
            );
            if straight(a, b, c) {
                ring.remove(k);
                changed = true;
            } else {
                k += 1;
            }
        }
    }
}

/// Ear clipping of an anticlockwise ring (with bridges).
fn clip(mut ring: Vec<usize>, pts: &[Vec2], eps: f64) -> Vec<[u32; 3]> {
    let mut out = Vec::with_capacity(ring.len().saturating_sub(2));
    // Drop consecutive duplicates.
    ring.dedup_by(|a, b| (pts[*a] - pts[*b]).length() < 1e-15);
    while ring.len() > 1 && (pts[ring[0]] - pts[ring[ring.len() - 1]]).length() < 1e-15 {
        ring.pop();
    }
    // Vertices where the boundary goes straight on (or turns back), within
    // rounding noise, are dropped: a diagonal through them could otherwise
    // leave the polygon. Their neighbours' triangles still cover the area.
    drop_straight(&mut ring, pts);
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
