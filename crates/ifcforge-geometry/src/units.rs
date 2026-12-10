// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The units of a project: geometry is returned in metres and radians.

use crate::access::{Reader, item, number, text};

/// Conversion factors of the project units to SI.
#[derive(Debug, Clone, PartialEq)]
pub struct Units {
    /// Metres per project length unit.
    pub length: f64,
    /// Radians per project plane angle unit.
    pub angle: f64,
    /// The length unit as declared (`MILLIMETRE`, `foot`...).
    pub length_name: String,
    /// The plane angle unit as declared.
    pub angle_name: String,
}

impl Default for Units {
    fn default() -> Self {
        Units {
            length: 1.0,
            angle: 1.0,
            length_name: "METRE".into(),
            angle_name: "RADIAN".into(),
        }
    }
}

fn prefix_factor(prefix: &str) -> f64 {
    match prefix {
        "EXA" => 1e18,
        "PETA" => 1e15,
        "TERA" => 1e12,
        "GIGA" => 1e9,
        "MEGA" => 1e6,
        "KILO" => 1e3,
        "HECTO" => 1e2,
        "DECA" => 1e1,
        "DECI" => 1e-1,
        "CENTI" => 1e-2,
        "MILLI" => 1e-3,
        "MICRO" => 1e-6,
        "NANO" => 1e-9,
        "PICO" => 1e-12,
        "FEMTO" => 1e-15,
        "ATTO" => 1e-18,
        _ => 1.0,
    }
}

/// The SI factor and name of a named unit (SI or conversion based).
pub(crate) fn unit_factor(r: &Reader, id: u64, depth: u32) -> Option<(f64, String)> {
    if depth > 8 {
        return None;
    }
    let u = r.inst(id).ok()?;
    if r.is(&u, "IfcSIUnit") {
        let prefix = item(r.attr(&u, "Prefix")).unwrap_or("");
        let name = item(r.attr(&u, "Name"))?.to_string();
        // Square and cubic units scale with the power of the prefix.
        let power = match name.as_str() {
            "SQUARE_METRE" => 2,
            "CUBIC_METRE" => 3,
            _ => 1,
        };
        let f = prefix_factor(prefix).powi(power);
        return Some((f, format!("{prefix}{name}")));
    }
    if r.is(&u, "IfcConversionBasedUnit") {
        let name = text(r.attr(&u, "Name")).unwrap_or("").to_string();
        let m = r.attr_inst(&u, "ConversionFactor").ok()??;
        let value = number(r.attr(&m, "ValueComponent"))?;
        let unit = crate::access::reference(r.attr(&m, "UnitComponent"))?;
        let (f, _) = unit_factor(r, unit, depth + 1)?;
        return Some((value * f, name));
    }
    None
}

impl Units {
    /// The units of the project (the first `IfcProject`), defaults where
    /// none are given.
    pub fn of_project(r: &Reader) -> Units {
        let mut units = Units::default();
        let Ok(projects) = r.model.instances_of("IfcProject", true) else {
            return units;
        };
        let Some(project) = projects.first().and_then(|&p| r.inst(p).ok()) else {
            return units;
        };
        let Ok(Some(assignment)) = r.attr_inst(&project, "UnitsInContext") else {
            return units;
        };
        for u in crate::access::list(r.attr(&assignment, "Units")) {
            let Some(id) = crate::access::reference(u) else {
                continue;
            };
            let Ok(inst) = r.inst(id) else { continue };
            let ty = item(r.attr(&inst, "UnitType")).unwrap_or("");
            match ty {
                "LENGTHUNIT" => {
                    if let Some((f, n)) = unit_factor(r, id, 0).filter(|(f, _)| *f > 0.0) {
                        units.length = f;
                        units.length_name = n;
                    }
                }
                "PLANEANGLEUNIT" => {
                    if let Some((f, n)) = unit_factor(r, id, 0).filter(|(f, _)| *f > 0.0) {
                        units.angle = f;
                        units.angle_name = n;
                    }
                }
                _ => {}
            }
        }
        units
    }
}
