// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The `crs` command: coordinate reference systems of the EPSG Dataset,
//! map coordinates and latitude/longitude, and the `IfcMapConversion` of a
//! site.

use crate::Failure;
use ifcforge_crs::{self as crs, Crs, CrsKind, MapConversion, Site};

pub const USAGE: &str = "\
    ifcforge crs info <CRS>
        Show a coordinate reference system of the EPSG Dataset: kind, datum,
        ellipsoid, projection and parameters, units, area of use, and the
        transformation to WGS 84. <CRS> is EPSG:<code>, a URN or the CRS name.

    ifcforge crs find <LAT> <LON> [--all-units] [--limit N]
        The projected CRS usable at a place (WGS 84 degrees), the most local
        first, and its WGS 84 / UTM zone. Metric ones only unless --all-units.

    ifcforge crs to-latlon <CRS> <EASTING> <NORTHING>
        Map coordinates (in the CRS's unit) to WGS 84 latitude and longitude,
        with the datum transformation, the meridian convergence and the scale.

    ifcforge crs to-map <CRS> <LAT> <LON>
        WGS 84 latitude and longitude to map coordinates.

    ifcforge crs map-conversion <CRS> <LAT> <LON> [--height H] [--true-north DEG] [--unit U]
        The IfcMapConversion that places a project origin at a site, and the
        IfcSite reference latitude and longitude. --true-north is the angle
        of true north from the project's Y axis, counter-clockwise positive
        (as TrueNorth); --unit the project length unit: m, mm, cm, ft, in or
        metres per unit (default m).
";

pub fn run(args: &[&str]) -> Result<(), Failure> {
    match args {
        ["info", name] => info(&find(name)?),
        ["find", lat, lon, rest @ ..] => places(number(lat)?, number(lon)?, rest),
        ["to-latlon", name, e, n] => to_latlon(&find(name)?, number(e)?, number(n)?),
        ["to-map", name, lat, lon] => to_map(&find(name)?, number(lat)?, number(lon)?),
        ["map-conversion", name, lat, lon, rest @ ..] => {
            map_conversion(&find(name)?, number(lat)?, number(lon)?, rest)
        }
        _ => Err(Failure::Usage),
    }
}

fn find(name: &str) -> Result<Crs, Failure> {
    crs::lookup(name).ok_or_else(|| {
        Failure::Message(format!(
            "no EPSG coordinate reference system is named {name:?}"
        ))
    })
}

fn number(s: &str) -> Result<f64, Failure> {
    s.trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| Failure::Message(format!("{s:?} is not a number")))
}

fn fail(e: crs::Error) -> Failure {
    Failure::Message(e.to_string())
}

fn unit_name(factor: f64) -> String {
    if factor == 1.0 {
        "metre".into()
    } else if factor == 0.3048 {
        "foot".into()
    } else if (factor - 1200.0 / 3937.0).abs() < 1e-15 {
        "US survey foot".into()
    } else {
        format!("{factor} m")
    }
}

fn info(c: &Crs) -> Result<(), Failure> {
    println!("{}  {}", c.id(), c.name);
    println!(
        "kind        {}{}",
        c.kind.type_name(),
        if c.deprecated { " (deprecated)" } else { "" }
    );
    match c.kind {
        CrsKind::Compound => {
            if let Some(h) = crs::crs(c.base) {
                println!("horizontal  {}  {}", h.id(), h.name);
            }
            if let Some(v) = crs::crs(c.vertical) {
                println!("vertical    {}  {}", v.id(), v.name);
            }
        }
        CrsKind::Projected => {
            if let Some(g) = crs::crs(c.base) {
                println!("base        {}  {}", g.id(), g.name);
            }
        }
        _ => {}
    }
    if let Some(d) = c.geodetic_datum() {
        println!(
            "datum       EPSG:{}  {} ({})",
            d.code,
            d.name,
            d.kind.name().to_lowercase()
        );
        if let Some(e) = d.ellipsoid {
            let inv = if e.f == 0.0 {
                "sphere".to_string()
            } else {
                format!("1/f {}", 1.0 / e.f)
            };
            println!("ellipsoid   a {} m, {inv}", e.a);
        }
        if d.prime_meridian != 0.0 {
            println!("meridian    {}° from Greenwich", d.prime_meridian);
        }
    } else if c.kind == CrsKind::Vertical || c.kind == CrsKind::Engineering {
        if let Some(d) = crs::datum_by_code(c.base) {
            println!(
                "datum       EPSG:{}  {} ({})",
                d.code,
                d.name,
                d.kind.name().to_lowercase()
            );
        }
    }
    let h = c.horizontal().unwrap_or(*c);
    if h.kind == CrsKind::Projected {
        let support = match crs::Projection::new(&h) {
            Ok(_) => String::new(),
            Err(e) => format!(" ({e})"),
        };
        println!("method      EPSG:{}{support}", h.method);
        for (code, v) in h.params() {
            println!("            EPSG:{code} = {v}");
        }
        if let Some(u) = h.length_unit() {
            println!("unit        {}", unit_name(u));
        }
    }
    let axes: Vec<String> = c.axes().map(|a| a.direction.replace('_', " ")).collect();
    if !axes.is_empty() {
        println!("axes        {}", axes.join(", "));
    }
    if let Some(x) = c.extent {
        println!(
            "area        {} ({}..{} N, {}..{} E)",
            c.area, x.south, x.north, x.west, x.east
        );
    }
    if let Some(g) = h.geographic() {
        if let Some(x) = c.extent {
            let lat = (x.south + x.north) / 2.0;
            let lon = if x.west <= x.east {
                (x.west + x.east) / 2.0
            } else {
                (x.west + x.east + 360.0) / 2.0
            };
            match crs::datum::best_helmert(g.code, lat, lon) {
                Some(t) => println!(
                    "to WGS 84   EPSG:{}  {}{}",
                    t.code,
                    t.name,
                    t.accuracy
                        .map_or(String::new(), |a| format!(" (accuracy {a} m)"))
                ),
                None if crs::datum::to_wgs84(&g, lat, lon).transformed => {
                    println!("to WGS 84   none needed")
                }
                None => println!("to WGS 84   no Helmert transformation known; taken as equal"),
            }
        }
    }
    println!("source      {}", crs::version());
    Ok(())
}

fn places(lat: f64, lon: f64, rest: &[&str]) -> Result<(), Failure> {
    let mut all_units = false;
    let mut limit = 20usize;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match *a {
            "--all-units" => all_units = true,
            "--limit" => {
                limit = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or(Failure::Usage)?;
            }
            _ => return Err(Failure::Usage),
        }
    }
    if !(-90.0..=90.0).contains(&lat) {
        return Err(Failure::Message(
            "the latitude must be between -90 and 90".into(),
        ));
    }
    let found = crs::candidates(lat, lon, !all_units);
    println!(
        "{} projected CRS at {lat}, {lon}, the most local first:",
        found.len()
    );
    for c in found.iter().take(limit) {
        println!("  {:<11} {}  [{}]", c.id(), c.name, c.area);
    }
    if found.len() > limit {
        println!("  ... {} more (--limit)", found.len() - limit);
    }
    if let Some(u) = crs::utm(lat, lon).and_then(crs::crs) {
        println!("UTM: {}  {}", u.id(), u.name);
    }
    Ok(())
}

fn degrees(v: f64) -> String {
    let c = crs::to_compound(v);
    format!(
        "{v:.9}  ({}° {}′ {}.{:06}″)",
        c[0],
        c[1].abs(),
        c[2].abs(),
        c[3].abs()
    )
}

fn to_latlon(c: &Crs, e: f64, n: f64) -> Result<(), Failure> {
    let w = crs::to_wgs84(c, e, n).map_err(fail)?;
    println!("latitude    {}", degrees(w.lat));
    println!("longitude   {}", degrees(w.lon));
    transformation(&w.transformation, w.accuracy, w.transformed);
    grid(c, w.lat, w.lon);
    Ok(())
}

fn transformation(t: &Option<u32>, accuracy: Option<f64>, transformed: bool) {
    match t {
        Some(code) => println!(
            "datum       EPSG:{code}{}",
            accuracy.map_or(String::new(), |a| format!(" (accuracy {a} m)"))
        ),
        None if transformed => println!("datum       WGS 84, no transformation"),
        None => println!("datum       no Helmert transformation known: taken as equal to WGS 84"),
    }
}

fn grid(c: &Crs, lat: f64, lon: f64) {
    if c.horizontal().is_some_and(|h| h.kind == CrsKind::Projected) {
        if let Ok(g) = crs::grid(c, lat, lon) {
            println!(
                "convergence {:.6}° (true north from grid north, clockwise)",
                g.convergence
            );
            println!("scale       {:.9}", g.scale);
        }
    }
}

fn to_map(c: &Crs, lat: f64, lon: f64) -> Result<(), Failure> {
    let (e, n, s) = crs::from_wgs84(c, lat, lon).map_err(fail)?;
    let unit = c
        .length_unit()
        .map(unit_name)
        .unwrap_or_else(|| "degree".into());
    println!("easting     {e:.4}");
    println!("northing    {n:.4}");
    println!("unit        {unit}");
    transformation(&s.transformation, s.accuracy, s.transformed);
    grid(c, lat, lon);
    Ok(())
}

fn project_unit(s: &str) -> Result<f64, Failure> {
    Ok(match s {
        "m" => 1.0,
        "mm" => 0.001,
        "cm" => 0.01,
        "ft" => 0.3048,
        "in" => 0.0254,
        v => number(v)?,
    })
}

fn map_conversion(c: &Crs, lat: f64, lon: f64, rest: &[&str]) -> Result<(), Failure> {
    let mut height = 0.0;
    let mut north = 0.0;
    let mut unit = 1.0;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        let v = it.next().ok_or(Failure::Usage)?;
        match *a {
            "--height" => height = number(v)?,
            "--true-north" => north = number(v)?,
            "--unit" => unit = project_unit(v)?,
            _ => return Err(Failure::Usage),
        }
    }
    let r = north.to_radians();
    let site = Site {
        lat,
        lon,
        height,
        true_north: [-r.sin(), r.cos()],
    };
    let mc: MapConversion = crs::map_conversion(c, &site, unit).map_err(fail)?;
    println!("IfcProjectedCRS");
    println!("  Name               '{}'", c.id());
    println!("  Description        '{}'", c.name);
    if let Some(d) = c.geodetic_datum() {
        println!("  GeodeticDatum      'EPSG:{}'", d.code);
    }
    if c.kind == CrsKind::Compound {
        if let Some(v) = crs::crs(c.vertical) {
            println!("  VerticalDatum      'EPSG:{}'", v.base);
        }
    }
    println!("IfcMapConversion");
    println!("  Eastings           {:.4}", mc.eastings);
    println!("  Northings          {:.4}", mc.northings);
    println!("  OrthogonalHeight   {}", mc.orthogonal_height);
    println!("  XAxisAbscissa      {:.12}", mc.x_axis_abscissa);
    println!("  XAxisOrdinate      {:.12}", mc.x_axis_ordinate);
    println!("  Scale              {}", mc.scale);
    let la = crs::to_compound(lat);
    let lo = crs::to_compound(lon);
    println!("IfcSite");
    println!(
        "  RefLatitude        ({}, {}, {}, {})",
        la[0], la[1], la[2], la[3]
    );
    println!(
        "  RefLongitude       ({}, {}, {}, {})",
        lo[0], lo[1], lo[2], lo[3]
    );
    println!("  RefElevation       {height}");
    let (_, _, s) = crs::from_wgs84(c, lat, lon).map_err(fail)?;
    transformation(&s.transformation, s.accuracy, s.transformed);
    grid(c, lat, lon);
    Ok(())
}
