// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The steps that need geometry (`thens/geometry.py`, `utils/geometry.py`).

use crate::ifc::Ifc;
use crate::pattern::Args;
use crate::runner::Ctx;
use crate::steps::{StepResult, need, one, pass};
use crate::val::Val;

/// An attribute of an instance of the file, or of one a derived
/// attribute builds (`Typed(ENTITY, attributes)`, by position).
fn field(ifc: &Ifc<'_>, v: &Val, index: usize, name: &str) -> Val {
    match v {
        Val::Typed(_, inner) => inner
            .as_list()
            .and_then(|l| l.get(index))
            .cloned()
            .unwrap_or(Val::None),
        other => ifc.attr(other, name),
    }
}

fn entity_of(ifc: &Ifc<'_>, v: &Val) -> String {
    match v {
        Val::Typed(t, _) => t.to_ascii_uppercase(),
        other => ifc.type_of(other).unwrap_or_default().to_ascii_uppercase(),
    }
}

fn direction(ifc: &Ifc<'_>, v: &Val) -> Option<Vec<f64>> {
    if v.is_none() {
        return None;
    }
    let r = field(ifc, v, 0, "DirectionRatios");
    r.as_list()
        .map(|l| l.iter().map(|x| x.as_f64().unwrap_or(0.0)).collect())
}

fn number(v: &Val, default: f64) -> f64 {
    v.as_f64().unwrap_or(default)
}

fn normalized(v: &[f64], n: usize) -> Option<Vec<f64>> {
    let mut a: Vec<f64> = (0..n).map(|i| v.get(i).copied().unwrap_or(0.0)).collect();
    let l = a.iter().map(|x| x * x).sum::<f64>().sqrt();
    if l == 0.0 || !l.is_finite() {
        return None;
    }
    a.iter_mut().for_each(|x| *x /= l);
    Some(a)
}

fn cross(a: &[f64], b: &[f64]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// The determinant of the matrix of a Cartesian transformation operator,
/// as IfcOpenShell maps it: the axes made orthonormal keeping the
/// handedness the file gives them, times the scales.
pub(crate) fn placement_determinant(
    ctx: &mut Ctx<'_, '_>,
    inst: Option<&Val>,
    _: &Args,
) -> StepResult {
    let inst = need(inst)?;
    let ifc = ctx.ifc;
    let entity = entity_of(ifc, inst);
    if !entity.starts_with("IFCCARTESIANTRANSFORMATIONOPERATOR") {
        return Err(format!("cannot map {entity}"));
    }
    let three = entity.contains("3D");
    let nonuniform = entity.contains("NONUNIFORM");
    let scale = number(&field(ifc, inst, 3, "Scale"), 1.0);
    let (s2, s3) = if nonuniform {
        let base = if three { 5 } else { 4 };
        (
            number(&field(ifc, inst, base, "Scale2"), scale),
            if three {
                number(&field(ifc, inst, base + 1, "Scale3"), scale)
            } else {
                1.0
            },
        )
    } else {
        (scale, if three { scale } else { 1.0 })
    };
    let a1 = direction(ifc, &field(ifc, inst, 0, "Axis1"));
    let a2 = direction(ifc, &field(ifc, inst, 1, "Axis2"));
    let sign = if three {
        let a3 = direction(ifc, &field(ifc, inst, 4, "Axis3"));
        let z = a3
            .and_then(|a| normalized(&a, 3))
            .unwrap_or(vec![0.0, 0.0, 1.0]);
        let x = a1
            .and_then(|a| normalized(&a, 3))
            .unwrap_or(vec![1.0, 0.0, 0.0]);
        let y = a2
            .and_then(|a| normalized(&a, 3))
            .unwrap_or_else(|| cross(&z, &x).to_vec());
        let c = cross(&x, &y);
        let t = c[0] * z[0] + c[1] * z[1] + c[2] * z[2];
        if t < 0.0 { -1.0 } else { 1.0 }
    } else {
        let x = a1.and_then(|a| normalized(&a, 2)).unwrap_or(vec![1.0, 0.0]);
        let y = a2
            .and_then(|a| normalized(&a, 2))
            .unwrap_or(vec![-x[1], x[0]]);
        if x[0] * y[1] - x[1] * y[0] < 0.0 {
            -1.0
        } else {
            1.0
        }
    };
    one(pass(Val::Real(sign * scale * s2 * s3)))
}

pub(crate) fn compare_expression(
    _: &mut Ctx<'_, '_>,
    _: &Val,
    _: &str,
    _: &str,
    _: &str,
    _: Option<f64>,
) -> StepResult {
    Err("not implemented yet: expressions".into())
}

/// `nearest_points_on_line_segments` of the rules: whether two segments
/// are parallel, and their distance.
fn nearest(a0: [f64; 3], a1: [f64; 3], b0: [f64; 3], b1: [f64; 3], tol: f64) -> (bool, f64) {
    let sub = |p: [f64; 3], q: [f64; 3]| [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
    let dot = |p: [f64; 3], q: [f64; 3]| p[0] * q[0] + p[1] * q[1] + p[2] * q[2];
    let (r, u, v) = (sub(b0, a0), sub(a1, a0), sub(b1, b0));
    let (ru, rv, uu, uv, vv) = (dot(r, u), dot(r, v), dot(u, u), dot(u, v), dot(v, v));
    let det = (uu * vv - uv * uv).max(0.0);
    let clip = |x: f64| if x.is_nan() { x } else { x.clamp(0.0, 1.0) };
    let parallel = det.sqrt() < tol * uu.sqrt() * vv.sqrt();
    let (s, t) = if parallel {
        (clip(ru / uu), 0.0)
    } else {
        (
            clip((ru * vv - rv * uv) / det),
            clip((ru * uv - rv * uu) / det),
        )
    };
    let big_s = clip((t * uv + ru) / uu);
    let big_t = clip((s * uv - rv) / vv);
    let a = [
        a0[0] + big_s * u[0],
        a0[1] + big_s * u[1],
        a0[2] + big_s * u[2],
    ];
    let b = [
        b0[0] + big_t * v[0],
        b0[1] + big_t * v[1],
        b0[2] + big_t * v[2],
    ];
    let d = sub(b, a);
    (parallel, dot(d, d).sqrt())
}

/// `test_parallel_neighbour_no_overlap`.
fn neighbours_apart(p: [[f64; 3]; 2], q: [[f64; 3]; 2], precision: f64) -> bool {
    let v = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let v = [v[0] / len, v[1] / len, v[2] / len];
    let along =
        |x: [f64; 3]| (x[0] - p[0][0]) * v[0] + (x[1] - p[0][1]) * v[1] + (x[2] - p[0][2]) * v[2];
    let (a, b) = (along(q[0]), along(q[1]));
    (a <= precision && b <= precision) || (a >= len - precision && b >= len - precision)
}

/// "There must be no self-intersections": the curve, made a polyline
/// within a deflection of ten times the precision (between 0.1 mm and
/// 1 cm), must not touch itself away from consecutive segments, and
/// consecutive segments must not fold back over each other.
pub(crate) fn self_intersections(
    ctx: &mut Ctx<'_, '_>,
    inst: Option<&Val>,
    a: &Args,
) -> StepResult {
    let inst = need(inst)?;
    if a.get("attr").is_some() {
        return Err("not implemented yet: self-intersections of indexed faces".into());
    }
    let precision = crate::steps::topology::precision(ctx, inst, true);
    let deflection = (precision * 10.0).clamp(1e-4, 0.01);
    let id = inst.as_inst().ok_or("the value is not an instance")?;
    let engine = ctx.ifc.engine();
    let curve_inst = engine.reader().inst(id).map_err(|e| e.to_string())?;
    let curve = engine.curve(&curve_inst).map_err(|e| e.to_string())?;
    let tol = ifcforge_geometry::Tol {
        chord: deflection,
        angle: 0.5,
        max_circle: 4096,
    };
    let points: Vec<[f64; 3]> = curve.points(&tol).iter().map(|p| [p.x, p.y, p.z]).collect();
    let edges: Vec<[[f64; 3]; 2]> = points
        .windows(2)
        .map(|w| [w[0], w[1]])
        .filter(|e| e[0] != e[1])
        .collect();
    let n = edges.len();
    if n > 200_000 {
        return Err("the curve has too many segments".into());
    }
    // Segments sorted by their lowest x, to compare only overlapping boxes.
    let lo = |e: &[[f64; 3]; 2], k: usize| e[0][k].min(e[1][k]);
    let hi = |e: &[[f64; 3]; 2], k: usize| e[0][k].max(e[1][k]);
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&i, &j| lo(&edges[i], 0).total_cmp(&lo(&edges[j], 0)));
    let mut out = Vec::new();
    for (oi, &i) in order.iter().enumerate() {
        for &j in &order[oi + 1..] {
            if lo(&edges[j], 0) > hi(&edges[i], 0) + precision {
                break;
            }
            let overlap = (1..3).all(|k| {
                lo(&edges[j], k) <= hi(&edges[i], k) + precision
                    && lo(&edges[i], k) <= hi(&edges[j], k) + precision
            });
            if !overlap {
                continue;
            }
            let (i, j) = (i.max(j), i.min(j));
            let (p, q) = (edges[i], edges[j]);
            let (parallel, d) = nearest(p[0], p[1], q[0], q[1], precision);
            let neighbours = j == (i + n - 1) % n || j == (i + 1) % n;
            if neighbours {
                if parallel && !neighbours_apart(p, q, precision) {
                    out.push(crate::steps::fail(
                        inst.clone(),
                        None,
                        Some(format!("Invalid neighbours {p:?} and {q:?}")),
                    ));
                }
            } else if d < precision {
                out.push(crate::steps::fail(
                    inst.clone(),
                    None,
                    Some(format!("Invalid intersection between {p:?} and {q:?}")),
                ));
            }
        }
    }
    Ok(out)
}
