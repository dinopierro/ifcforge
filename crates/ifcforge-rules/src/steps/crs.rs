// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The steps on coordinate reference systems (`steps/crs.py`): EPSG codes
//! and datums (GRF004, GRF007) and the scale of a map conversion (GRF005).
//! The Python steps ask pyproj, which reads the EPSG Dataset in PROJ's
//! database; these read the same dataset, built into `ifcforge-crs`.

use super::{Defs, StepResult, fail, need, none, one, pass};
use crate::pattern::Args;
use crate::runner::Ctx;
use crate::val::Val;
use ifcforge_crs::{CrsKind, all_crs, all_datums, crs, datum_by_code, lookup, normalise_name};
use std::collections::HashMap;
use std::sync::OnceLock;

pub(super) fn steps(d: &mut Defs) {
    d.each(
        &[
            "The value must refer to a valid EPSG code for a coordinate reference system",
            "The value refers to a valid EPSG code for a coordinate reference system",
        ],
        valid_code,
    );
    d.each(
        &[
            "The value must identify a [{geodetic_or_vertical_datum:geodetic_or_vertical_datum}]",
            "The value identifies a [{geodetic_or_vertical_datum:geodetic_or_vertical_datum}]",
        ],
        identifies_datum,
    );
    d.each(
        &["The map conversion scale must be the quotient of the project length units and the target CRS length units"],
        map_conversion_scale,
    );
}

/// `query_crs_info(auth_name="EPSG")`: the current CRS of every kind.
fn valid_code(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, _: &Args) -> StepResult {
    let inst = need(inst)?;
    let text = match inst {
        Val::Str(s) => s.to_string(),
        other => ctx.ifc.display(other),
    };
    let ok = text
        .strip_prefix("EPSG:")
        .filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|d| d.parse::<u32>().ok())
        .and_then(crs)
        .is_some_and(|c| !c.deprecated && text == format!("EPSG:{}", c.code));
    if ok {
        one(pass(inst.clone()))
    } else {
        one(fail(inst.clone(), None, Some(text)))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    Geodetic,
    Vertical,
}

impl Axis {
    fn name(self) -> &'static str {
        match self {
            Axis::Geodetic => "geodetic datum",
            Axis::Vertical => "vertical datum",
        }
    }

    fn other(self) -> Axis {
        match self {
            Axis::Geodetic => Axis::Vertical,
            Axis::Vertical => Axis::Geodetic,
        }
    }
}

/// The codes a datum field of one axis may hold: the datums themselves
/// (frames and ensembles, deprecated ones too) and the CRS built directly
/// on them (geographic, or vertical).
fn is_datum_code(code: u32, axis: Axis) -> bool {
    if let Some(d) = datum_by_code(code) {
        let ok = match axis {
            Axis::Geodetic => d.kind.is_geodetic(),
            Axis::Vertical => d.kind.is_vertical(),
        };
        if ok {
            return true;
        }
    }
    crs(code).is_some_and(|c| match axis {
        Axis::Geodetic => c.kind.is_geographic(),
        Axis::Vertical => c.kind == CrsKind::Vertical,
    })
}

/// Normalised names of the datums and the CRS built on them, per axis:
/// name → (code, name), the first by code.
fn name_index(axis: Axis) -> &'static HashMap<String, (u32, &'static str)> {
    static G: OnceLock<HashMap<String, (u32, &'static str)>> = OnceLock::new();
    static V: OnceLock<HashMap<String, (u32, &'static str)>> = OnceLock::new();
    let cell = if axis == Axis::Geodetic { &G } else { &V };
    cell.get_or_init(|| {
        let mut m = HashMap::new();
        for d in all_datums() {
            let ok = if axis == Axis::Geodetic {
                d.kind.is_geodetic()
            } else {
                d.kind.is_vertical()
            };
            if ok {
                m.entry(normalise_name(d.name)).or_insert((d.code, d.name));
            }
        }
        for c in all_crs() {
            let ok = if axis == Axis::Geodetic {
                c.kind.is_geographic()
            } else {
                c.kind == CrsKind::Vertical
            };
            if ok {
                m.entry(normalise_name(c.name)).or_insert((c.code, c.name));
            }
        }
        m
    })
}

/// Datum names the IFC 4.3 documentation uses as examples that EPSG does
/// not know (`EUREF89` for ETRS89).
fn documented(key: &str, axis: Axis) -> bool {
    axis == Axis::Geodetic && key == "euref89"
}

/// The geodetic datum keys of the CS-MAP catalogue (a resource of the
/// rules): normalised key → (key, EPSG datum code).
fn csmap() -> &'static HashMap<String, (String, String)> {
    static M: OnceLock<HashMap<String, (String, String)>> = OnceLock::new();
    M.get_or_init(|| {
        let mut m = HashMap::new();
        if let Some(text) = crate::tables::find("csmap_datum_keys.csv") {
            let body: String = text
                .lines()
                .filter(|l| !l.starts_with('#'))
                .map(|l| format!("{l}\n"))
                .collect();
            for row in crate::tables::dicts(&body) {
                let key = row.get("key").cloned().unwrap_or_default();
                let code = row.get("epsg_datum_code").cloned().unwrap_or_default();
                m.entry(normalise_name(&key)).or_insert((key, code));
            }
        }
        m
    })
}

/// What an EPSG code identifies, when it is not a datum of the axis.
fn describe(inst: &str, code: u32, expected: &str) -> String {
    if let Some(d) = datum_by_code(code) {
        return format!(
            "{inst} identifies a {} ({}), not a {expected} (or a CRS defined on one)",
            d.kind.name().to_lowercase(),
            d.name
        );
    }
    if let Some(c) = crs(code) {
        return format!(
            "{inst} identifies a {} ({}), not a {expected} (or a CRS defined on one)",
            c.kind.type_name(),
            c.name
        );
    }
    format!("{inst} is not a valid EPSG code for a {expected}")
}

/// `EPSG:5941`, `EPSG 5941`, `epsg:5941`, or `5941: label`: the code.
fn code_of(value: &str) -> Option<&str> {
    let v = value.trim_start();
    if v.len() >= 4 && v[..4].eq_ignore_ascii_case("epsg") {
        let rest = v[4..].trim_start();
        let rest = rest.strip_prefix(':').unwrap_or(rest).trim_start();
        let n = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
        // `\d+\b`: the digits end at a word boundary.
        let next = rest[n..].chars().next();
        if n > 0 && !next.is_some_and(|c| c.is_alphanumeric() || c == '_') {
            return Some(&rest[..n]);
        }
        return None;
    }
    let n = v.bytes().take_while(|b| b.is_ascii_digit()).count();
    if (4..=6).contains(&n) && v[n..].trim_start().starts_with(':') {
        return Some(&v[..n]);
    }
    None
}

fn identifies_datum(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let expected = if a.text("geodetic_or_vertical_datum") == "vertical datum" {
        Axis::Vertical
    } else {
        Axis::Geodetic
    };
    let other = expected.other();
    let raw = match inst {
        Val::Str(s) => s.to_string(),
        Val::None => return none(),
        v => ctx.ifc.display(v),
    };
    let value = raw.trim();
    let code = code_of(value);
    if value.to_uppercase().starts_with("EPSG") || code.is_some() {
        return match code {
            None => one(fail(
                inst.clone(),
                None,
                Some(format!("{raw} is not of the form EPSG:<code>")),
            )),
            Some(c) => match c.parse::<u32>() {
                Ok(n) if is_datum_code(n, expected) => one(pass(inst.clone())),
                Ok(n) => one(fail(
                    inst.clone(),
                    None,
                    Some(describe(&raw, n, expected.name())),
                )),
                Err(_) => one(fail(
                    inst.clone(),
                    None,
                    Some(format!(
                        "{raw} is not a valid EPSG code for a {}",
                        expected.name()
                    )),
                )),
            },
        };
    }
    let key = normalise_name(value);
    if name_index(expected).contains_key(&key) || documented(&key, expected) {
        one(pass(inst.clone()))
    } else if let Some((code, name)) = name_index(other).get(&key) {
        one(fail(
            inst.clone(),
            None,
            Some(format!(
                "{raw} names a {} ({name}, EPSG:{code}), not a {}",
                other.name(),
                expected.name()
            )),
        ))
    } else if documented(&key, other) {
        one(fail(
            inst.clone(),
            None,
            Some(format!(
                "{raw} names a {}, not a {}",
                other.name(),
                expected.name()
            )),
        ))
    } else if let Some((k, code)) = csmap().get(&key) {
        if expected == Axis::Geodetic {
            one(pass(inst.clone()))
        } else {
            let via = if code.is_empty() {
                String::new()
            } else {
                format!(", EPSG:{code}")
            };
            one(fail(
                inst.clone(),
                None,
                Some(format!(
                    "{raw} is the CS-MAP key of a geodetic datum ({k}{via}), not a {}",
                    expected.name()
                )),
            ))
        }
    } else {
        // A name neither EPSG, the IFC documentation nor CS-MAP knows: no
        // verdict.
        none()
    }
}

/// The unit factors of the horizontal axes of the projected CRS a name
/// stands for (its projected part when compound), as `get_horizontal_unit_factors`.
fn horizontal_factors(c: &ifcforge_crs::Crs) -> Vec<f64> {
    let proj = match c.kind {
        CrsKind::Compound => crs(c.base).filter(|h| h.kind == CrsKind::Projected),
        CrsKind::Projected => Some(*c),
        _ => None,
    };
    let mut out: Vec<f64> = Vec::new();
    if let Some(p) = proj {
        for a in p.axes() {
            if matches!(a.direction, "east" | "west" | "north" | "south")
                && a.factor > 0.0
                && !out.contains(&a.factor)
            {
                out.push(a.factor);
            }
        }
    }
    out
}

fn isclose(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs())
}

fn map_conversion_scale(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, _: &Args) -> StepResult {
    let inst = need(inst)?;
    let project = ctx.ifc.length_unit();
    let scale = match ctx.ifc.get(inst, "Scale") {
        None => Some(1.0),
        Some(Val::Real(r)) => Some(r),
        Some(Val::Int(i)) => Some(i as f64),
        Some(Val::Typed(_, v)) => match &*v {
            Val::Real(r) => Some(*r),
            Val::Int(i) => Some(*i as f64),
            _ => None,
        },
        Some(_) => None,
    };
    let scale_factor = match scale {
        Some(s) if s != 0.0 => s,
        _ => 1.0,
    };
    let target = ctx.ifc.attr(inst, "TargetCRS");
    if matches!(target, Val::None) {
        return one(pass(inst.clone()));
    }
    let name = match ctx.ifc.attr(&target, "Name") {
        Val::Str(s) => s.to_string(),
        _ => String::new(),
    };
    // pyproj raises on a name it cannot read, and the step stops.
    let c = lookup(&name).ok_or_else(|| format!("the CRS {name:?} is not known"))?;
    let factors = horizontal_factors(&c);
    if factors.len() != 1 {
        return one(fail(
            inst.clone(),
            None,
            Some(format!(
                "could not determine unique horizontal unit conversion factor from CRS {name}"
            )),
        ));
    }
    let crs_factor = factors[0];
    let shown = match scale {
        Some(s) => format!("{s}"),
        None => "None".to_string(),
    };
    if scale.is_none_or(|s| s == 0.0 || s == 1.0) {
        if !isclose(crs_factor, project) {
            return one(fail(
                inst.clone(),
                None,
                Some(format!(
                    "map conversion scale {shown} does not reflect mismatch of target CRS unit conversion factor {crs_factor} and project length unit scale {project}"
                )),
            ));
        }
    } else if !isclose(project / crs_factor, scale_factor) {
        return one(fail(
            inst.clone(),
            None,
            Some(format!(
                "map conversion scale {shown} does not reflect the value of the project length unit factor {project} divided by the target CRS unit factor {crs_factor}"
            )),
        ));
    }
    one(pass(inst.clone()))
}
