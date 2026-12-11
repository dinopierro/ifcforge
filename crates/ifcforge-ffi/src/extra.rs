// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Authoring, coordinate reference systems and mesh Booleans, as JSON.

use ifcforge_crs as crs;
use ifcforge_geometry::{BoolOp, Mesh, Vec3};
use serde::Deserialize;
use serde_json::{Value as Json, json};

use ifcforge_author::code_or_name;

use crate::{Error, Handle, Result, argument, geometry_options};

/// Runs an authoring operation (`ifcforge_author::run`) on the model.
pub fn author_json(h: &mut Handle, op: &str, json: &str) -> Result<String> {
    ifcforge_author::run(&mut h.model, &mut h.author, op, json)
        .map(|v| v.to_string())
        .map_err(|e| match e {
            ifcforge_author::Error::Model(e) => Error::from(e),
            ifcforge_author::Error::Argument(m) => argument(m),
        })
}

fn parse<T: for<'de> Deserialize<'de>>(op: &str, json: &str) -> Result<T> {
    let text = if json.trim().is_empty() { "{}" } else { json };
    serde_json::from_str(text).map_err(|e| argument(format!("{op}: {e}")))
}

/// A CRS by code (`32632`), `EPSG:32632`, URN or name.
fn lookup_code(name: &str) -> Option<crs::Crs> {
    let t = name.trim();
    if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
        return crs::lookup(&format!("EPSG:{t}"));
    }
    crs::lookup(t)
}

fn find_crs(name: &str) -> Result<crs::Crs> {
    lookup_code(name).ok_or_else(|| {
        argument(format!(
            "no EPSG coordinate reference system is named {name:?}"
        ))
    })
}

fn crs_error(e: crs::Error) -> Error {
    argument(e.to_string())
}

fn number(v: f64) -> Json {
    if v.is_finite() { json!(v) } else { Json::Null }
}

fn finite(v: &[f64]) -> Result<()> {
    if v.iter().all(|x| x.is_finite()) {
        Ok(())
    } else {
        Err(argument("every number must be finite"))
    }
}

fn crs_ref(code: u32) -> Json {
    crs::crs(code).map_or(
        Json::Null,
        |c| json!({"code": c.code, "id": c.id(), "name": c.name}),
    )
}

fn info(c: &crs::Crs) -> Json {
    let datum = c.geodetic_datum().or_else(|| {
        matches!(c.kind, crs::CrsKind::Vertical | crs::CrsKind::Engineering)
            .then(|| crs::datum_by_code(c.base))
            .flatten()
    });
    let h = c.horizontal().unwrap_or(*c);
    let projected = h.kind == crs::CrsKind::Projected;
    let to_wgs84 = h.geographic().zip(c.extent).map(|(g, x)| {
        let lat = (x.south + x.north) / 2.0;
        let lon = if x.west <= x.east {
            (x.west + x.east) / 2.0
        } else {
            (x.west + x.east + 360.0) / 2.0
        };
        match crs::datum::best_helmert(g.code, lat, lon) {
            Some(t) => json!({"code": t.code, "name": t.name, "accuracy": t.accuracy}),
            None if crs::datum::to_wgs84(&g, lat, lon).transformed => json!({"needed": false}),
            None => json!({"needed": true, "known": false}),
        }
    });
    json!({
        "code": c.code,
        "id": c.id(),
        "name": c.name,
        "kind": c.kind.type_name(),
        "deprecated": c.deprecated,
        "area": c.area,
        "extent": c.extent.map(|x| json!({"south": x.south, "north": x.north, "west": x.west, "east": x.east})),
        "base": if c.kind == crs::CrsKind::Projected { crs_ref(c.base) } else { Json::Null },
        "horizontal": if c.kind == crs::CrsKind::Compound { crs_ref(c.base) } else { Json::Null },
        "vertical": if c.kind == crs::CrsKind::Compound { crs_ref(c.vertical) } else { Json::Null },
        "datum": datum.map(|d| json!({
            "code": d.code,
            "name": d.name,
            "kind": d.kind.name().to_lowercase(),
            "ellipsoid": d.ellipsoid.map(|e| json!({"a": e.a, "inverseFlattening": if e.f == 0.0 { Json::Null } else { number(1.0 / e.f) }})),
            "primeMeridian": d.prime_meridian,
        })),
        "method": if projected { json!({
            "code": h.method,
            "supported": crs::Projection::new(&h).is_ok(),
            "parameters": h.params().map(|(code, value)| json!({"code": code, "value": value})).collect::<Vec<_>>(),
        }) } else { Json::Null },
        "unit": h.length_unit(),
        "axes": c.axes().map(|a| a.direction.replace('_', " ")).collect::<Vec<_>>(),
        "toWgs84": to_wgs84,
        "source": crs::version(),
    })
}

/// Coordinate reference systems of the EPSG Dataset: `info`, `find`,
/// `to_latlon`, `to_map` and `map_conversion`.
pub fn crs_json(op: &str, json: &str) -> Result<String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    struct Info {
        #[serde(deserialize_with = "code_or_name")]
        crs: String,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    struct Find {
        latitude: f64,
        longitude: f64,
        #[serde(default)]
        all_units: bool,
        #[serde(default)]
        limit: Option<usize>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    struct ToLatLon {
        #[serde(deserialize_with = "code_or_name")]
        crs: String,
        easting: f64,
        northing: f64,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    struct ToMap {
        #[serde(deserialize_with = "code_or_name")]
        crs: String,
        latitude: f64,
        longitude: f64,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    struct Conversion {
        #[serde(deserialize_with = "code_or_name")]
        crs: String,
        latitude: f64,
        longitude: f64,
        #[serde(default)]
        height: f64,
        #[serde(default)]
        true_north: f64,
        #[serde(default)]
        unit: Option<Json>,
    }
    let out = match op {
        "info" => {
            let a: Info = parse(op, json)?;
            info(&find_crs(&a.crs)?)
        }
        "find" => {
            let a: Find = parse(op, json)?;
            finite(&[a.latitude, a.longitude])?;
            if !(-90.0..=90.0).contains(&a.latitude) {
                return Err(argument("the latitude must be between -90 and 90"));
            }
            let found = crs::candidates(a.latitude, a.longitude, !a.all_units);
            let limit = a.limit.unwrap_or(20);
            json!({
                "total": found.len(),
                "crs": found.iter().take(limit).map(|c| json!({"code": c.code, "id": c.id(), "name": c.name, "area": c.area})).collect::<Vec<_>>(),
                "utm": crs::utm(a.latitude, a.longitude).map_or(Json::Null, crs_ref),
            })
        }
        "toLatLon" => {
            let a: ToLatLon = parse(op, json)?;
            finite(&[a.easting, a.northing])?;
            let c = find_crs(&a.crs)?;
            let w = crs::to_wgs84(&c, a.easting, a.northing).map_err(crs_error)?;
            json!({
                "latitude": w.lat,
                "longitude": w.lon,
                "transformation": w.transformation,
                "accuracy": w.accuracy,
                "transformed": w.transformed,
            })
        }
        "toMap" => {
            let a: ToMap = parse(op, json)?;
            finite(&[a.latitude, a.longitude])?;
            let c = find_crs(&a.crs)?;
            let (e, n, s) = crs::from_wgs84(&c, a.latitude, a.longitude).map_err(crs_error)?;
            let grid = crs::grid(&c, a.latitude, a.longitude).ok();
            json!({
                "easting": e,
                "northing": n,
                "transformation": s.transformation,
                "accuracy": s.accuracy,
                "transformed": s.transformed,
                "convergence": grid.map(|g| g.convergence),
                "scaleFactor": grid.map(|g| g.scale),
            })
        }
        "mapConversion" => {
            let a: Conversion = parse(op, json)?;
            finite(&[a.latitude, a.longitude, a.height, a.true_north])?;
            let c = find_crs(&a.crs)?;
            let unit = match &a.unit {
                None => 1.0,
                Some(Json::String(s)) => match s.as_str() {
                    "m" => 1.0,
                    "mm" => 0.001,
                    "cm" => 0.01,
                    "ft" => 0.3048,
                    "in" => 0.0254,
                    _ => return Err(argument("unit: m, mm, cm, ft, in or metres per unit")),
                },
                Some(Json::Number(n)) => n
                    .as_f64()
                    .filter(|v| *v > 0.0 && v.is_finite())
                    .ok_or_else(|| argument("unit: a positive number"))?,
                Some(_) => return Err(argument("unit: m, mm, cm, ft, in or metres per unit")),
            };
            let r = a.true_north.to_radians();
            let site = crs::Site {
                lat: a.latitude,
                lon: a.longitude,
                height: a.height,
                true_north: [-r.sin(), r.cos()],
            };
            let mc = crs::map_conversion(&c, &site, unit).map_err(crs_error)?;
            let grid = crs::grid(&c, a.latitude, a.longitude).ok();
            json!({
                "projectedCrs": {
                    "name": c.id(),
                    "description": c.name,
                    "geodeticDatum": c.geodetic_datum().map(|d| format!("EPSG:{}", d.code)),
                    "verticalDatum": (c.kind == crs::CrsKind::Compound).then(|| crs::crs(c.vertical).map(|v| format!("EPSG:{}", v.base))).flatten(),
                },
                "mapConversion": {
                    "eastings": mc.eastings,
                    "northings": mc.northings,
                    "orthogonalHeight": mc.orthogonal_height,
                    "xAxisAbscissa": mc.x_axis_abscissa,
                    "xAxisOrdinate": mc.x_axis_ordinate,
                    "scale": mc.scale,
                },
                "site": {
                    "refLatitude": crs::to_compound(a.latitude),
                    "refLongitude": crs::to_compound(a.longitude),
                    "refElevation": a.height / unit,
                },
                "convergence": grid.map(|g| g.convergence),
                "scaleFactor": grid.map(|g| g.scale),
            })
        }
        _ => {
            return Err(argument(format!(
                "unknown operation {op:?}: info, find, toLatLon, toMap or mapConversion"
            )));
        }
    };
    Ok(out.to_string())
}

#[derive(Deserialize)]
struct MeshIn {
    positions: Vec<f64>,
    indices: Vec<u32>,
}

fn mesh_in(what: &str, json: &str) -> Result<Mesh> {
    let m: MeshIn = serde_json::from_str(json).map_err(|e| argument(format!("{what}: {e}")))?;
    if m.positions.len() % 3 != 0 || m.indices.len() % 3 != 0 {
        return Err(argument(format!(
            "{what}: three positions per vertex and three indices per triangle"
        )));
    }
    finite(&m.positions)?;
    let n = (m.positions.len() / 3) as u32;
    if let Some(i) = m.indices.iter().find(|&&i| i >= n) {
        return Err(argument(format!(
            "{what}: index {i} is past the {n} vertices"
        )));
    }
    Ok(Mesh {
        positions: m
            .positions
            .chunks_exact(3)
            .map(|c| Vec3 {
                x: c[0],
                y: c[1],
                z: c[2],
            })
            .collect(),
        triangles: m
            .indices
            .chunks_exact(3)
            .map(|t| [t[0], t[1], t[2]])
            .collect(),
        uv: Vec::new(),
    })
}

fn mesh_out(mut m: Mesh) -> String {
    m.compact();
    let closed = !m.is_empty() && m.open_edge_count() == 0;
    let positions: Vec<Json> = m
        .positions
        .iter()
        .flat_map(|p| [number(p.x), number(p.y), number(p.z)])
        .collect();
    let indices: Vec<u32> = m.triangles.iter().flatten().copied().collect();
    json!({
        "positions": positions,
        "indices": indices,
        "closed": closed,
        "volume": if closed { number(m.volume()) } else { Json::Null },
        "area": number(m.area()),
    })
    .to_string()
}

/// `a op b` (`difference`, `union` or `intersection`) of two triangle
/// meshes given as `{"positions": [...], "indices": [...]}`.
pub fn mesh_boolean_json(a: &str, b: &str, op: &str) -> Result<String> {
    let op = match op {
        "difference" => BoolOp::Difference,
        "union" => BoolOp::Union,
        "intersection" => BoolOp::Intersection,
        _ => {
            return Err(argument(format!(
                "operation {op:?}: difference, union or intersection"
            )));
        }
    };
    let (mut a, mut b) = (mesh_in("a", a)?, mesh_in("b", b)?);
    let closed = |m: &Mesh| !m.is_empty() && m.open_edge_count() == 0;
    let (ca, cb) = (closed(&a), closed(&b));
    if ca {
        a.orient_outward();
    }
    if cb {
        b.orient_outward();
    }
    let mut m = ifcforge_geometry::boolean_with(&a, &b, op, ca, cb);
    // Booleans leave T-junctions: split them, so a closed result is a
    // closed mesh.
    m.compact();
    m.close_within(1e-6);
    m.compact();
    Ok(mesh_out(m))
}

/// The meshes of a product's shape as one mesh, in the coordinates the
/// options ask for (map coordinates by default).
pub fn product_mesh_json(h: &Handle, product: u64, options: Option<&str>) -> Result<String> {
    let engine = ifcforge_geometry::Engine::new(&h.model, geometry_options(options)?);
    let shape = engine
        .product_shape(product)
        .map_err(|e| argument(format!("#{product}: {}", e.message)))?;
    let mut out = Mesh::default();
    if let Some(shape) = shape {
        for p in &shape.pieces {
            let base = out.positions.len() as u32;
            out.positions
                .extend(p.mesh.positions.iter().map(|v| shape.placement.point(*v)));
            out.triangles
                .extend(p.mesh.triangles.iter().map(|t| t.map(|i| i + base)));
        }
    }
    Ok(mesh_out(out))
}
