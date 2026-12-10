// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Georeferencing: where the engineering coordinates of a model lie on a
//! map, from `IfcMapConversion` (IFC4), `IfcMapConversionScaled` and
//! `IfcRigidOperation` (IFC4.3), or the `ePset_MapConversion` and
//! `ePset_ProjectedCRS` property sets (IFC2x3); with the site's latitude,
//! longitude and elevation and the true north for information.
//!
//! The map conversion relates the zero point of the context's world
//! coordinate system (the survey point) to the map: object placements are
//! relative to that system, so map coordinates are
//! `map = conversion(placement)`, and project coordinates `wcs(placement)`.

use crate::access::{Inst, Reader, list, number, reference, text, type_name};
use crate::math::{Transform, Vec2, Vec3, v2, v3};
use crate::units::{Units, unit_factor};

/// The coordinate reference system of the map.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Crs {
    /// The identifier, e.g. `EPSG:25832`.
    pub name: String,
    pub description: Option<String>,
    pub geodetic_datum: Option<String>,
    pub vertical_datum: Option<String>,
    pub map_projection: Option<String>,
    pub map_zone: Option<String>,
    /// The map unit as declared, if any.
    pub map_unit: Option<String>,
    /// Metres per map unit (the project length unit when none is declared).
    pub map_unit_metres: f64,
    /// A well-known text definition (IFC4.3 `IfcWellKnownText`).
    pub wkt: Option<String>,
    /// The entity it comes from (`IfcProjectedCRS`, `IfcGeographicCRS`...).
    pub entity: String,
}

/// How the model is placed on the map.
#[derive(Debug, Clone, PartialEq)]
pub enum GeorefMethod {
    /// `IfcMapConversion` (scale, rotation, translation).
    MapConversion,
    /// `IfcMapConversionScaled` (plus a factor per axis).
    MapConversionScaled,
    /// `IfcRigidOperation` with lengths (a translation).
    RigidOperation,
    /// `IfcRigidOperation` with angles: a translation in a geographic CRS,
    /// reported but not applied (it needs a map projection).
    GeographicOffset,
    /// The IFC2x3 property sets `ePset_MapConversion`/`ePset_ProjectedCRS`.
    PropertySets,
}

/// The georeferencing of a model.
#[derive(Debug, Clone, PartialEq)]
pub struct Georeference {
    pub method: GeorefMethod,
    /// The instance it was read from.
    pub source: u64,
    pub crs: Option<Crs>,
    /// The translation, in map units as written.
    pub eastings: f64,
    pub northings: f64,
    pub orthogonal_height: f64,
    pub x_axis_abscissa: f64,
    pub x_axis_ordinate: f64,
    /// The anticlockwise rotation of the local x axis from the easting axis.
    pub rotation: f64,
    pub scale: f64,
    /// Whether `Scale` was given.
    pub scale_given: bool,
    pub factors: Vec3,
    /// For a geographic offset: the two angles, in radians.
    pub geographic: Option<(f64, f64)>,
    /// From coordinates relative to the world coordinate system, in
    /// metres, to map coordinates in metres.
    pub to_map: Option<Transform>,
    /// Remarks on the data (units that do not agree, missing values).
    pub notes: Vec<String>,
}

/// The site's reference location (`IfcSite.RefLatitude`...).
#[derive(Debug, Clone, PartialEq)]
pub struct SiteLocation {
    pub site: u64,
    /// Degrees, positive north.
    pub latitude: Option<f64>,
    /// Degrees, positive east.
    pub longitude: Option<f64>,
    /// Metres.
    pub elevation: Option<f64>,
}

/// Everything a model says about its position in the world.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Location {
    pub georeference: Option<Georeference>,
    pub site: Option<SiteLocation>,
    /// The true north in the project's xy plane (context `TrueNorth`).
    pub true_north: Option<Vec2>,
    /// The world coordinate system of the model context.
    pub world: Transform,
    /// The model context (`IfcGeometricRepresentationContext`, 'Model').
    pub context: Option<u64>,
}

impl Location {
    /// Reads the location of the model.
    pub(crate) fn read(r: &Reader, units: &Units, engine: &crate::Engine) -> Location {
        let mut loc = Location::default();
        let contexts = r
            .model
            .instances_of("IfcGeometricRepresentationContext", false)
            .unwrap_or_default();
        let mut model_ctx = None;
        for c in contexts {
            let Ok(inst) = r.inst(c) else { continue };
            let ty = text(r.attr(&inst, "ContextType")).unwrap_or("");
            let dim = number(r.attr(&inst, "CoordinateSpaceDimension")).unwrap_or(3.0);
            let score = match (ty.eq_ignore_ascii_case("Model"), dim >= 3.0) {
                (true, true) => 3,
                (false, true) => 2,
                (true, false) => 1,
                _ => 0,
            };
            if model_ctx.as_ref().is_none_or(|(s, _)| score > *s) {
                model_ctx = Some((score, inst));
            }
        }
        if let Some((_, ctx)) = &model_ctx {
            loc.context = Some(ctx.id);
            if let Ok(Some(wcs)) = r.attr_inst(ctx, "WorldCoordinateSystem") {
                if let Ok(t) = engine.axis_placement(&wcs) {
                    loc.world = t;
                }
            }
            if let Ok(Some(n)) = r.attr_inst(ctx, "TrueNorth") {
                if let Ok(d) = engine.direction(&n) {
                    loc.true_north = Some(v2(d.x, d.y));
                }
            }
        }
        loc.georeference = coordinate_operation(r, units, model_ctx.as_ref().map(|c| c.1.id))
            .or_else(|| property_sets(r, units));
        loc.site = site_location(r, units);
        loc
    }
}

fn opt_text(r: &Reader, inst: &Inst, name: &str) -> Option<String> {
    text(r.attr(inst, name))
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
}

fn crs(r: &Reader, units: &Units, inst: &Inst) -> Crs {
    let mut c = Crs {
        name: opt_text(r, inst, "Name").unwrap_or_default(),
        description: opt_text(r, inst, "Description"),
        geodetic_datum: opt_text(r, inst, "GeodeticDatum"),
        vertical_datum: opt_text(r, inst, "VerticalDatum"),
        map_projection: opt_text(r, inst, "MapProjection"),
        map_zone: opt_text(r, inst, "MapZone"),
        map_unit: None,
        map_unit_metres: units.length,
        wkt: None,
        entity: r.name_of(inst),
    };
    if let Some(u) = reference(r.attr(inst, "MapUnit")) {
        if let Some((f, n)) = unit_factor(r, u, 0).filter(|(f, _)| *f > 0.0) {
            c.map_unit_metres = f;
            c.map_unit = Some(n);
        }
    }
    if let Ok(Some(w)) = r.attr_inst(inst, "WellKnownText") {
        c.wkt = opt_text(r, &w, "WellKnownText");
    }
    c
}

/// The conversion from coordinates in metres to map coordinates in metres.
fn conversion(g: &Georeference, units: &Units) -> Transform {
    let map = g.crs.as_ref().map_or(units.length, |c| c.map_unit_metres);
    // In project units: map_units = Scale·F·R·x + E. In metres:
    // E_m = map·(Scale·F·R·x_m/length + E).
    let k = map * g.scale / units.length;
    let s = Transform::scale(k * g.factors.x, k * g.factors.y, k * g.factors.z);
    let rot = Transform::rotation_z(g.rotation);
    let t = Transform::translation(v3(g.eastings, g.northings, g.orthogonal_height) * map);
    t.then_after(&rot.then_after(&s))
}

fn check_units(g: &mut Georeference, units: &Units) {
    let map = g.crs.as_ref().map_or(units.length, |c| c.map_unit_metres);
    let expected = units.length / map;
    if !g.scale_given && (expected - 1.0).abs() > 1e-9 {
        g.notes.push(format!(
            "the map unit and the project length unit differ, but Scale is not given \
             (it should be {expected}): coordinates are converted with Scale = 1 as the schema says"
        ));
    }
}

fn coordinate_operation(r: &Reader, units: &Units, context: Option<u64>) -> Option<Georeference> {
    let ops = r
        .model
        .instances_of("IfcCoordinateOperation", true)
        .unwrap_or_default();
    let mut found = None;
    for id in ops {
        let Ok(op) = r.inst(id) else { continue };
        let source = reference(r.attr(&op, "SourceCRS"));
        // Prefer the operation of the model context.
        let rank = u8::from(source.is_some() && source == context);
        if found.as_ref().is_none_or(|(k, _)| rank > *k) {
            found = Some((rank, op));
        }
    }
    let (_, op) = found?;
    let target = r.attr_inst(&op, "TargetCRS").ok().flatten();
    let crs = target.map(|t| crs(r, units, &t));
    if r.is(&op, "IfcMapConversion") {
        let scaled = r.is(&op, "IfcMapConversionScaled");
        let abscissa = r.opt_f64(&op, "XAxisAbscissa");
        let ordinate = r.opt_f64(&op, "XAxisOrdinate");
        let (a, o) = match (abscissa, ordinate) {
            (Some(a), Some(o)) if a != 0.0 || o != 0.0 => (a, o),
            _ => (1.0, 0.0),
        };
        let scale = r.opt_f64(&op, "Scale");
        let factor = |n: &str| r.opt_f64(&op, n).unwrap_or(1.0);
        let mut g = Georeference {
            method: if scaled {
                GeorefMethod::MapConversionScaled
            } else {
                GeorefMethod::MapConversion
            },
            source: op.id,
            crs,
            eastings: r.opt_f64(&op, "Eastings").unwrap_or(0.0),
            northings: r.opt_f64(&op, "Northings").unwrap_or(0.0),
            orthogonal_height: r.opt_f64(&op, "OrthogonalHeight").unwrap_or(0.0),
            x_axis_abscissa: a,
            x_axis_ordinate: o,
            rotation: o.atan2(a),
            scale: scale.filter(|s| *s > 0.0).unwrap_or(1.0),
            scale_given: scale.is_some(),
            factors: if scaled {
                v3(factor("FactorX"), factor("FactorY"), factor("FactorZ"))
            } else {
                v3(1.0, 1.0, 1.0)
            },
            geographic: None,
            to_map: None,
            notes: Vec::new(),
        };
        check_units(&mut g, units);
        g.to_map = Some(conversion(&g, units));
        return Some(g);
    }
    if r.is(&op, "IfcRigidOperation") {
        let first = r.attr(&op, "FirstCoordinate");
        let second = r.attr(&op, "SecondCoordinate");
        let angle = |v: &ifcforge_model::Value| {
            type_name(v).is_some_and(|t| t.eq_ignore_ascii_case("IFCPLANEANGLEMEASURE"))
        };
        let (a, b) = (number(first).unwrap_or(0.0), number(second).unwrap_or(0.0));
        let h = r.opt_f64(&op, "Height").unwrap_or(0.0);
        let mut g = Georeference {
            method: GeorefMethod::RigidOperation,
            source: op.id,
            crs,
            eastings: a,
            northings: b,
            orthogonal_height: h,
            x_axis_abscissa: 1.0,
            x_axis_ordinate: 0.0,
            rotation: 0.0,
            scale: 1.0,
            scale_given: false,
            factors: v3(1.0, 1.0, 1.0),
            geographic: None,
            to_map: None,
            notes: Vec::new(),
        };
        if angle(first) || angle(second) {
            g.method = GeorefMethod::GeographicOffset;
            g.geographic = Some((a * units.angle, b * units.angle));
            g.notes.push(
                "the offset is given in angles of a geographic CRS: it needs a map projection, \
                 so coordinates stay in the project system"
                    .into(),
            );
        } else {
            g.to_map = Some(conversion(&g, units));
        }
        return Some(g);
    }
    None
}

/// IFC2x3: the `ePset_MapConversion` and `ePset_ProjectedCRS` property
/// sets of the project or a site.
fn property_sets(r: &Reader, units: &Units) -> Option<Georeference> {
    let rels = r
        .model
        .instances_of("IfcRelDefinesByProperties", true)
        .ok()?;
    let mut conv: Option<(u64, Vec<(String, ifcforge_model::Value)>)> = None;
    let mut crs_props: Option<Vec<(String, ifcforge_model::Value)>> = None;
    for id in rels {
        let Ok(rel) = r.inst(id) else { continue };
        let related = r.insts(&rel, "RelatedObjects").unwrap_or_default();
        if !related
            .iter()
            .any(|o| r.is(o, "IfcProject") || r.is(o, "IfcSite"))
        {
            continue;
        }
        let def = r.attr(&rel, "RelatingPropertyDefinition");
        let sets: Vec<u64> = match reference(def) {
            Some(s) => vec![s],
            None => list(def).iter().filter_map(reference).collect(),
        };
        for s in sets {
            let Ok(pset) = r.inst(s) else { continue };
            let name = text(r.attr(&pset, "Name")).unwrap_or("");
            let wanted = name.eq_ignore_ascii_case("ePset_MapConversion");
            let wanted_crs = name.eq_ignore_ascii_case("ePset_ProjectedCRS");
            if !wanted && !wanted_crs {
                continue;
            }
            let mut props = Vec::new();
            for p in r.insts(&pset, "HasProperties").unwrap_or_default() {
                if let Some(n) = text(r.attr(&p, "Name")) {
                    props.push((n.to_string(), r.attr(&p, "NominalValue").clone()));
                }
            }
            if wanted {
                conv = Some((pset.id, props));
            } else {
                crs_props = Some(props);
            }
        }
    }
    let (source, props) = conv?;
    let get = |props: &[(String, ifcforge_model::Value)], n: &str| {
        props
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(n))
            .map(|(_, v)| v.clone())
    };
    let num = |n: &str| get(&props, n).as_ref().and_then(number);
    let crs = crs_props.map(|c| {
        let t = |n: &str| {
            get(&c, n)
                .as_ref()
                .and_then(|v| text(v).map(str::to_string))
                .filter(|s| !s.trim().is_empty())
        };
        let map_unit = t("MapUnit");
        let metres = map_unit
            .as_deref()
            .and_then(unit_name_metres)
            .unwrap_or(units.length);
        Crs {
            name: t("Name").unwrap_or_default(),
            description: t("Description"),
            geodetic_datum: t("GeodeticDatum"),
            vertical_datum: t("VerticalDatum"),
            map_projection: t("MapProjection"),
            map_zone: t("MapZone"),
            map_unit,
            map_unit_metres: metres,
            wkt: None,
            entity: "ePset_ProjectedCRS".into(),
        }
    });
    let (a, o) = match (num("XAxisAbscissa"), num("XAxisOrdinate")) {
        (Some(a), Some(o)) if a != 0.0 || o != 0.0 => (a, o),
        _ => (1.0, 0.0),
    };
    let scale = num("Scale");
    let mut g = Georeference {
        method: GeorefMethod::PropertySets,
        source,
        crs,
        eastings: num("Eastings").unwrap_or(0.0),
        northings: num("Northings").unwrap_or(0.0),
        orthogonal_height: num("OrthogonalHeight").unwrap_or(0.0),
        x_axis_abscissa: a,
        x_axis_ordinate: o,
        rotation: o.atan2(a),
        scale: scale.filter(|s| *s > 0.0).unwrap_or(1.0),
        scale_given: scale.is_some(),
        factors: v3(1.0, 1.0, 1.0),
        geographic: None,
        to_map: None,
        notes: Vec::new(),
    };
    check_units(&mut g, units);
    g.to_map = Some(conversion(&g, units));
    Some(g)
}

/// Metres per unit for a unit written as text in a property set.
fn unit_name_metres(name: &str) -> Option<f64> {
    let n = name.trim().to_ascii_uppercase();
    Some(match n.as_str() {
        "METRE" | "METER" | "M" => 1.0,
        "MILLIMETRE" | "MILLIMETER" | "MM" => 1e-3,
        "CENTIMETRE" | "CENTIMETER" | "CM" => 1e-2,
        "KILOMETRE" | "KILOMETER" | "KM" => 1e3,
        "FOOT" | "FT" => 0.3048,
        "US SURVEY FOOT" | "USSURVEYFOOT" => 1200.0 / 3937.0,
        "INCH" | "IN" => 0.0254,
        _ => return None,
    })
}

/// A compound plane angle (degrees, minutes, seconds, millionths of a
/// second, all with the same sign) in degrees.
fn compound_angle(v: &ifcforge_model::Value) -> Option<f64> {
    let parts: Vec<f64> = list(v).iter().filter_map(number).collect();
    if parts.len() < 3 {
        return None;
    }
    let mut deg = parts[0].abs() + parts[1].abs() / 60.0 + parts[2].abs() / 3600.0;
    if let Some(m) = parts.get(3) {
        deg += m.abs() / 3.6e9;
    }
    let negative = parts.iter().any(|p| *p < 0.0);
    Some(if negative { -deg } else { deg })
}

fn site_location(r: &Reader, units: &Units) -> Option<SiteLocation> {
    for id in r.model.instances_of("IfcSite", true).ok()? {
        let Ok(site) = r.inst(id) else { continue };
        let latitude = compound_angle(r.attr(&site, "RefLatitude"));
        let longitude = compound_angle(r.attr(&site, "RefLongitude"));
        let elevation = r.opt_f64(&site, "RefElevation").map(|e| e * units.length);
        if latitude.is_some() || longitude.is_some() || elevation.is_some() {
            return Some(SiteLocation {
                site: id,
                latitude,
                longitude,
                elevation,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_conversion_formula() {
        // Project in millimetres, map in metres: Scale 0.001, rotated 90°.
        let units = Units {
            length: 0.001,
            ..Units::default()
        };
        let g = Georeference {
            method: GeorefMethod::MapConversion,
            source: 1,
            crs: Some(Crs {
                map_unit_metres: 1.0,
                ..Crs::default()
            }),
            eastings: 500000.0,
            northings: 5000000.0,
            orthogonal_height: 100.0,
            x_axis_abscissa: 0.0,
            x_axis_ordinate: 1.0,
            rotation: std::f64::consts::FRAC_PI_2,
            scale: 0.001,
            scale_given: true,
            factors: v3(1.0, 1.0, 1.0),
            geographic: None,
            to_map: None,
            notes: vec![],
        };
        let t = conversion(&g, &units);
        // A point 10 m along local x (10 000 mm, given in metres here).
        let p = t.point(v3(10.0, 0.0, 2.0));
        assert!(
            (p - v3(500000.0, 5000010.0, 102.0)).length() < 1e-6,
            "{p:?}"
        );
    }

    #[test]
    fn compound_angles() {
        use ifcforge_model::Value::{Integer, List};
        let v = List(vec![
            Integer(-45),
            Integer(-30),
            Integer(-36),
            Integer(-500000),
        ]);
        let d = compound_angle(&v).unwrap();
        assert!((d + (45.0 + 30.0 / 60.0 + 36.5 / 3600.0)).abs() < 1e-12);
    }
}
