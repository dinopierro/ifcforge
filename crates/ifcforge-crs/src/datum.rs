// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Datum transformations to and from WGS 84: geodetic and geocentric
//! coordinates, and the Helmert transformations of the EPSG Dataset
//! (geocentric translations, position vector, coordinate frame and
//! Molodensky-Badekas). Grid-based transformations are not included; where
//! a datum has only those, the result says that none was applied.

use crate::db::{self, Crs, DatumKind, Ellipsoid, Helmert};

const D2R: f64 = std::f64::consts::PI / 180.0;
const AS2R: f64 = D2R / 3600.0;

/// Geodetic latitude, longitude (degrees) and ellipsoidal height (metres)
/// to geocentric X, Y, Z (metres).
pub fn to_geocentric(ell: Ellipsoid, lat: f64, lon: f64, h: f64) -> [f64; 3] {
    let e2 = ell.e2();
    let (sp, cp) = (lat * D2R).sin_cos();
    let (sl, cl) = (lon * D2R).sin_cos();
    let nu = ell.a / (1.0 - e2 * sp * sp).sqrt();
    [
        (nu + h) * cp * cl,
        (nu + h) * cp * sl,
        (nu * (1.0 - e2) + h) * sp,
    ]
}

/// Geocentric X, Y, Z to latitude, longitude (degrees) and height.
pub fn from_geocentric(ell: Ellipsoid, p: [f64; 3]) -> (f64, f64, f64) {
    let e2 = ell.e2();
    let a = ell.a;
    let r = (p[0] * p[0] + p[1] * p[1]).sqrt();
    let lon = p[1].atan2(p[0]);
    if r < 1e-9 {
        let lat = if p[2] >= 0.0 { 90.0 } else { -90.0 };
        let b = a * (1.0 - ell.f);
        return (lat, lon / D2R, p[2].abs() - b);
    }
    let mut lat = (p[2] / (r * (1.0 - e2))).atan();
    let mut h = 0.0;
    for _ in 0..10 {
        let s = lat.sin();
        let nu = a / (1.0 - e2 * s * s).sqrt();
        h = r / lat.cos() - nu;
        let next = (p[2] / (r * (1.0 - e2 * nu / (nu + h)))).atan();
        let done = (next - lat).abs() < 1e-14;
        lat = next;
        if done {
            break;
        }
    }
    (lat / D2R, lon / D2R, h)
}

impl Helmert {
    /// Applies the transformation (to WGS 84), or its reverse: the
    /// parameters negated, then corrected until the forward gives the
    /// point back (negation alone is off by up to decimetres where the
    /// rotations are large).
    pub fn apply(&self, p: [f64; 3], reverse: bool) -> [f64; 3] {
        if !reverse {
            return self.step(p, 1.0);
        }
        let mut q = self.step(p, -1.0);
        for _ in 0..4 {
            let f = self.step(q, 1.0);
            let d = [p[0] - f[0], p[1] - f[1], p[2] - f[2]];
            q = [q[0] + d[0], q[1] + d[1], q[2] + d[2]];
            if d.iter().all(|v| v.abs() < 1e-6) {
                break;
            }
        }
        q
    }

    fn step(&self, p: [f64; 3], sign: f64) -> [f64; 3] {
        let t = self.t.map(|v| v * sign);
        // Rotations in the position vector convention.
        let pv = match self.method {
            9607 | 9636 => -1.0,
            _ => 1.0,
        };
        let r = self.r.map(|v| v * AS2R * pv * sign);
        let s = 1.0 + self.ppm * 1e-6 * sign;
        let c = match self.method {
            9636 | 1063 => self.pivot,
            _ => [0.0; 3],
        };
        let d = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
        let rx = [
            d[0] - r[2] * d[1] + r[1] * d[2],
            r[2] * d[0] + d[1] - r[0] * d[2],
            -r[1] * d[0] + r[0] * d[1] + d[2],
        ];
        [
            c[0] + t[0] + s * rx[0],
            c[1] + t[1] + s * rx[1],
            c[2] + t[2] + s * rx[2],
        ]
    }
}

/// How a position was carried between a geographic CRS and WGS 84.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shift {
    pub lat: f64,
    pub lon: f64,
    /// The EPSG code of the transformation used (`None`: the datum is
    /// WGS 84 or equivalent to it, or no Helmert transformation is known).
    pub transformation: Option<u32>,
    /// Its accuracy in metres, when known.
    pub accuracy: Option<f64>,
    /// `false` when no transformation is known for a datum other than
    /// WGS 84, and the coordinates were taken unchanged.
    pub transformed: bool,
}

/// The datum is WGS 84 itself (one of its realisations or the ensemble).
fn is_wgs84(geographic: &Crs) -> bool {
    match geographic.geodetic_datum() {
        Some(d) => {
            d.code == 6326
                || (d.kind == DatumKind::DynamicGeodeticFrame
                    && d.name.starts_with("World Geodetic System 1984"))
        }
        None => false,
    }
}

/// The best Helmert transformation to WGS 84 at a point of a geographic
/// CRS, in the order PROJ prefers them: one whose area of use holds the
/// point, the most accurate, the widest area, the latest version (by
/// name).
pub fn best_helmert(geographic: u32, lat: f64, lon: f64) -> Option<Helmert> {
    use std::cmp::Ordering;
    let key = |h: &Helmert| {
        (
            !h.extent.is_none_or(|e| e.contains(lat, lon)),
            h.accuracy.unwrap_or(1000.0),
            -h.extent.map_or(0.0, |e| e.size()),
        )
    };
    db::helmert_from(geographic).min_by(|a, b| {
        let (ka, kb) = (key(a), key(b));
        ka.0.cmp(&kb.0)
            .then(ka.1.total_cmp(&kb.1))
            .then(ka.2.total_cmp(&kb.2))
            .then_with(|| b.name.cmp(a.name))
            .then(Ordering::Equal)
    })
}

/// A position on a geographic CRS (longitude from Greenwich) to WGS 84.
pub fn to_wgs84(geographic: &Crs, lat: f64, lon: f64) -> Shift {
    shift(geographic, lat, lon, false)
}

/// A position on WGS 84 to a geographic CRS (longitude from Greenwich).
pub fn from_wgs84(geographic: &Crs, lat: f64, lon: f64) -> Shift {
    shift(geographic, lat, lon, true)
}

fn shift(geographic: &Crs, lat: f64, lon: f64, reverse: bool) -> Shift {
    let same = Shift {
        lat,
        lon,
        transformation: None,
        accuracy: None,
        transformed: true,
    };
    if is_wgs84(geographic) {
        return same;
    }
    let Some(ell) = geographic.geodetic_datum().and_then(|d| d.ellipsoid) else {
        return Shift {
            transformed: false,
            ..same
        };
    };
    let Some(h) = best_helmert(geographic.code, lat, lon) else {
        return Shift {
            transformed: false,
            ..same
        };
    };
    let (from, to) = if reverse {
        (Ellipsoid::WGS84, ell)
    } else {
        (ell, Ellipsoid::WGS84)
    };
    let p = h.apply(to_geocentric(from, lat, lon, 0.0), reverse);
    let (la, lo, _) = from_geocentric(to, p);
    Shift {
        lat: la,
        lon: lo,
        transformation: Some(h.code),
        accuracy: h.accuracy,
        transformed: true,
    }
}
