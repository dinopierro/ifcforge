// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Coordinate reference systems for georeferencing IFC models.
//!
//! - [`crs`], [`datum`], [`lookup`]: the EPSG Geodetic Parameter Dataset
//!   (owned by IOGP, used under its terms of use, see `NOTICE.md`), built
//!   into the library: every coordinate reference system and datum, with
//!   their kinds, units, areas of use and projection parameters.
//! - [`Projection`]: the map projections of the dataset, forward and
//!   inverse.
//! - [`datum`](mod@datum): Helmert transformations to and from WGS 84.
//! - The georeferencing of a model: [`to_wgs84`] and [`from_wgs84`]
//!   (map coordinates and latitude/longitude), [`candidates`] (the
//!   projected CRS that can be used at a place), [`map_conversion`] and
//!   [`site_of`] (the `IfcMapConversion` of a site and back).

pub mod datum;
mod db;
mod project;

pub use db::datum as datum_by_code;
pub use db::{
    Axis, Crs, CrsKind, Datum, DatumKind, Ellipsoid, Extent, Helmert, all_crs, all_datums, crs,
    epsg_code, helmert_from, lookup, normalise_name, version,
};
pub use project::{Projection, ProjectionError};

/// Why a conversion failed.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// No CRS has this code or name.
    Unknown(String),
    /// The CRS is not of a kind that can do this (e.g. a vertical CRS).
    Kind(u32, CrsKind),
    /// The horizontal axes of the CRS have no common length unit.
    NoLengthUnit(u32),
    Projection(ProjectionError),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Unknown(s) => write!(f, "no EPSG coordinate reference system is named {s:?}"),
            Error::Kind(c, k) => write!(
                f,
                "EPSG:{c} is a {}, not a projected or geographic CRS",
                k.name()
            ),
            Error::NoLengthUnit(c) => write!(
                f,
                "EPSG:{c} has no common length unit on its horizontal axes"
            ),
            Error::Projection(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<ProjectionError> for Error {
    fn from(e: ProjectionError) -> Error {
        Error::Projection(e)
    }
}

/// A position in WGS 84, with how it was obtained.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wgs84 {
    /// Degrees.
    pub lat: f64,
    /// Degrees east of Greenwich.
    pub lon: f64,
    /// The latitude and longitude on the CRS's own geographic CRS
    /// (longitude from Greenwich).
    pub own_lat: f64,
    pub own_lon: f64,
    /// The datum transformation used, see [`datum::Shift`].
    pub transformation: Option<u32>,
    pub accuracy: Option<f64>,
    /// `false` when the CRS's datum is not WGS 84 and no transformation is
    /// known: the coordinates were taken unchanged (an error of up to a
    /// few hundred metres on old datums, about a metre on ETRS89, NAD83
    /// and their kin).
    pub transformed: bool,
}

/// The horizontal CRS a georeferencing CRS stands for: projected or
/// geographic, also inside a compound CRS.
fn horizontal(crs: &Crs) -> Result<Crs, Error> {
    let h = crs.horizontal().ok_or(Error::Kind(crs.code, crs.kind))?;
    if h.kind == CrsKind::Projected || h.kind.is_geographic() {
        Ok(h)
    } else {
        Err(Error::Kind(crs.code, crs.kind))
    }
}

/// Map coordinates of a CRS (easting and northing in its own unit, or
/// longitude and latitude in degrees for a geographic CRS) to WGS 84.
pub fn to_wgs84(crs: &Crs, easting: f64, northing: f64) -> Result<Wgs84, Error> {
    let h = horizontal(crs)?;
    let geo = h.geographic().ok_or(Error::Kind(h.code, h.kind))?;
    let pm = geo.geodetic_datum().map_or(0.0, |d| d.prime_meridian);
    let (lat, lon) = if h.kind == CrsKind::Projected {
        let unit = h.length_unit().ok_or(Error::NoLengthUnit(h.code))?;
        let p = Projection::new(&h)?;
        let (lat, lon) = p.inverse(easting * unit, northing * unit)?;
        (lat, lon + pm)
    } else {
        (northing, easting + pm)
    };
    let s = datum::to_wgs84(&geo, lat, lon);
    Ok(Wgs84 {
        lat: s.lat,
        lon: s.lon,
        own_lat: lat,
        own_lon: lon,
        transformation: s.transformation,
        accuracy: s.accuracy,
        transformed: s.transformed,
    })
}

/// WGS 84 latitude and longitude (degrees) to the map coordinates of a
/// CRS, `(easting, northing)` in its own unit (longitude and latitude for
/// a geographic CRS), with the datum transformation used.
pub fn from_wgs84(crs: &Crs, lat: f64, lon: f64) -> Result<(f64, f64, datum::Shift), Error> {
    let h = horizontal(crs)?;
    let geo = h.geographic().ok_or(Error::Kind(h.code, h.kind))?;
    let pm = geo.geodetic_datum().map_or(0.0, |d| d.prime_meridian);
    let s = datum::from_wgs84(&geo, lat, lon);
    if h.kind == CrsKind::Projected {
        let unit = h.length_unit().ok_or(Error::NoLengthUnit(h.code))?;
        let p = Projection::new(&h)?;
        let (x, y) = p.forward(s.lat, s.lon - pm)?;
        Ok((x / unit, y / unit, s))
    } else {
        Ok((s.lon, s.lat, s))
    }
}

/// The projected CRS that may be used at a place (WGS 84 degrees): current
/// ones whose area of use holds it and whose projection is supported, the
/// most local first. `metres_only` leaves out CRS in feet and other units.
pub fn candidates(lat: f64, lon: f64, metres_only: bool) -> Vec<Crs> {
    let mut out: Vec<(f64, Crs)> = all_crs()
        .filter(|c| c.kind == CrsKind::Projected && !c.deprecated)
        .filter(|c| c.extent.is_some_and(|e| e.contains(lat, lon)))
        .filter(|c| !metres_only || c.length_unit() == Some(1.0))
        .filter(|c| Projection::new(c).is_ok())
        .map(|c| (c.extent.map_or(f64::MAX, |e| e.size()), c))
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.code.cmp(&b.1.code)));
    out.into_iter().map(|x| x.1).collect()
}

/// The WGS 84 / UTM zone of a place (EPSG:326zz north, 327zz south), with
/// the exceptions of Norway and Svalbard. `None` beyond 84°N and 80°S.
pub fn utm(lat: f64, lon: f64) -> Option<u32> {
    if !(-80.0..=84.0).contains(&lat) || !lon.is_finite() {
        return None;
    }
    let lon = (lon + 180.0).rem_euclid(360.0) - 180.0;
    let mut zone = (((lon + 180.0) / 6.0).floor() as u32).min(59) + 1;
    if (56.0..64.0).contains(&lat) && (3.0..12.0).contains(&lon) {
        zone = 32;
    }
    if (72.0..=84.0).contains(&lat) {
        zone = match lon {
            l if (0.0..9.0).contains(&l) => 31,
            l if (9.0..21.0).contains(&l) => 33,
            l if (21.0..33.0).contains(&l) => 35,
            l if (33.0..42.0).contains(&l) => 37,
            _ => zone,
        };
    }
    Some(if lat >= 0.0 {
        32600 + zone
    } else {
        32700 + zone
    })
}

/// The grid at a place of a projected CRS.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grid {
    /// The angle from grid north to true north, in degrees, positive
    /// clockwise (true north east of grid north).
    pub convergence: f64,
    /// The point scale factor of the projection (grid distance over
    /// ellipsoidal distance).
    pub scale: f64,
}

/// The meridian convergence and point scale factor of a projected CRS at
/// a place (WGS 84 degrees).
pub fn grid(crs: &Crs, lat: f64, lon: f64) -> Result<Grid, Error> {
    let h = horizontal(crs)?;
    if h.kind != CrsKind::Projected {
        return Ok(Grid {
            convergence: 0.0,
            scale: 1.0,
        });
    }
    let geo = h.geographic().ok_or(Error::Kind(h.code, h.kind))?;
    let ell = geo
        .geodetic_datum()
        .and_then(|d| d.ellipsoid)
        .ok_or(Error::Projection(ProjectionError::NoDatum))?;
    let pm = geo.geodetic_datum().map_or(0.0, |d| d.prime_meridian);
    let p = Projection::new(&h)?;
    let s = datum::from_wgs84(&geo, lat, lon);
    let (la, lo) = (s.lat, s.lon - pm);
    let d = 1e-5;
    let o = p.forward(la, lo)?;
    let n = p.forward(la + d, lo)?;
    let e = p.forward(la, lo + d)?;
    let convergence = (n.0 - o.0).atan2(n.1 - o.1).to_degrees();
    let sp = la.to_radians().sin();
    let nu = ell.a / (1.0 - ell.e2() * sp * sp).sqrt();
    let ds = nu * la.to_radians().cos() * d.to_radians();
    let scale = ((e.0 - o.0).powi(2) + (e.1 - o.1).powi(2)).sqrt() / ds;
    Ok(Grid { convergence, scale })
}

/// The attributes of an `IfcMapConversion` (IFC4 and later).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapConversion {
    /// The map position of the project origin, in the CRS's unit.
    pub eastings: f64,
    pub northings: f64,
    /// The height of the project origin above the vertical datum.
    pub orthogonal_height: f64,
    /// The direction of the project's X axis on the map grid.
    pub x_axis_abscissa: f64,
    pub x_axis_ordinate: f64,
    /// Project length unit over CRS length unit (1 when equal).
    pub scale: f64,
}

/// Where a model stands: what `IfcSite` (or a user) gives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Site {
    /// WGS 84 latitude and longitude of the project origin, degrees.
    pub lat: f64,
    pub lon: f64,
    /// Height of the project origin above the vertical datum, metres.
    pub height: f64,
    /// The direction of true north in the project's XY plane (the
    /// `TrueNorth` of the model's context); `[0, 1]` when the project's
    /// Y axis points north.
    pub true_north: [f64; 2],
}

/// Rotates a 2D vector by `angle` radians, counter-clockwise.
fn rotate(v: [f64; 2], angle: f64) -> [f64; 2] {
    let (s, c) = angle.sin_cos();
    [v[0] * c - v[1] * s, v[0] * s + v[1] * c]
}

/// The direction of true north on the grid of a projected CRS at a place,
/// as a unit vector (easting, northing).
fn grid_north(crs: &Crs, lat: f64, lon: f64) -> Result<[f64; 2], Error> {
    let g = grid(crs, lat, lon)?;
    let c = g.convergence.to_radians();
    Ok([c.sin(), c.cos()])
}

/// The `IfcMapConversion` that puts a site on a projected CRS.
/// `project_unit` is the project's length unit in metres (0.001 for
/// millimetres).
pub fn map_conversion(crs: &Crs, site: &Site, project_unit: f64) -> Result<MapConversion, Error> {
    let h = horizontal(crs)?;
    if h.kind != CrsKind::Projected {
        return Err(Error::Kind(crs.code, crs.kind));
    }
    let unit = h.length_unit().ok_or(Error::NoLengthUnit(h.code))?;
    let (e, n, _) = from_wgs84(&h, site.lat, site.lon)?;
    let g = grid_north(&h, site.lat, site.lon)?;
    // The rotation that takes the project's true north onto the grid's.
    let t = site.true_north;
    let theta = g[1].atan2(g[0]) - t[1].atan2(t[0]);
    let x = rotate([1.0, 0.0], theta);
    Ok(MapConversion {
        eastings: e,
        northings: n,
        orthogonal_height: site.height,
        x_axis_abscissa: x[0],
        x_axis_ordinate: x[1],
        scale: project_unit / unit,
    })
}

/// The site an `IfcMapConversion` places on a CRS: WGS 84 position of the
/// project origin and the direction of true north in the project.
pub fn site_of(crs: &Crs, mc: &MapConversion) -> Result<(Site, Wgs84), Error> {
    let w = to_wgs84(crs, mc.eastings, mc.northings)?;
    let h = horizontal(crs)?;
    let g = if h.kind == CrsKind::Projected {
        grid_north(&h, w.lat, w.lon)?
    } else {
        [0.0, 1.0]
    };
    let theta = mc.x_axis_ordinate.atan2(mc.x_axis_abscissa);
    let t = if mc.x_axis_abscissa == 0.0 && mc.x_axis_ordinate == 0.0 {
        g
    } else {
        rotate(g, -theta)
    };
    Ok((
        Site {
            lat: w.lat,
            lon: w.lon,
            height: mc.orthogonal_height,
            true_north: t,
        },
        w,
    ))
}

/// Degrees as IFC's compound plane angle (degrees, minutes, seconds,
/// millionths of a second), all with the sign of the angle.
pub fn to_compound(deg: f64) -> [i64; 4] {
    let micro = (deg.abs() * 3_600_000_000.0).round() as i64;
    let s = if deg < 0.0 { -1 } else { 1 };
    [
        s * (micro / 3_600_000_000),
        s * (micro / 60_000_000 % 60),
        s * (micro / 1_000_000 % 60),
        s * (micro % 1_000_000),
    ]
}

/// IFC's compound plane angle to degrees.
pub fn from_compound(c: &[i64]) -> f64 {
    let f = [1.0, 60.0, 3600.0, 3_600_000_000.0];
    c.iter().zip(f).map(|(&v, d)| v as f64 / d).sum()
}
