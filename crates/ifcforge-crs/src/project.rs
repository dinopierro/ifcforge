// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Map projections: the methods of the EPSG Dataset, after IOGP Guidance
//! Note 7-2 (Coordinate Conversions and Transformations including
//! Formulas). Transverse Mercator uses the Krüger series to the sixth
//! order of the third flattening, as PROJ does, which keeps sub-millimetre
//! accuracy far from the central meridian.
//!
//! Coordinates are latitude and longitude in degrees on the base
//! geographic CRS (longitude from its own prime meridian), and map
//! coordinates as the pair (east or west axis, north or south axis) in
//! metres, each with the sign of the CRS's axis: a westing for a CRS whose
//! axis points west, a southing for one whose axis points south.

use crate::db::{Crs, CrsKind, Ellipsoid};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

const D2R: f64 = PI / 180.0;

/// Why a CRS cannot project.
#[derive(Debug, Clone, PartialEq)]
pub enum ProjectionError {
    NotProjected(u32),
    /// The projection method is not implemented (its EPSG code).
    UnsupportedMethod(u32),
    /// A parameter the method needs is missing (its EPSG code).
    MissingParameter(u32),
    /// The base geographic CRS or its datum is missing.
    NoDatum,
    /// The point cannot be projected (a pole, or beyond the method's
    /// domain).
    OutOfDomain,
}

impl std::fmt::Display for ProjectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProjectionError::NotProjected(c) => write!(f, "EPSG:{c} is not a projected CRS"),
            ProjectionError::UnsupportedMethod(m) => {
                write!(f, "the projection method EPSG:{m} is not supported")
            }
            ProjectionError::MissingParameter(p) => {
                write!(f, "the projection parameter EPSG:{p} is missing")
            }
            ProjectionError::NoDatum => write!(f, "the geodetic datum is not known"),
            ProjectionError::OutOfDomain => {
                write!(f, "the point is outside the projection's domain")
            }
        }
    }
}

impl std::error::Error for ProjectionError {}

/// A projection set up from the parameters of a projected CRS.
#[derive(Debug, Clone)]
pub struct Projection {
    pub ellipsoid: Ellipsoid,
    e: f64,
    e2: f64,
    m: Method,
    /// The CRS's axes point the other way than the method's own (west
    /// instead of east, south instead of north).
    flip: (bool, bool),
}

#[derive(Debug, Clone)]
enum Method {
    Tm(Tm),
    Lcc(Lcc),
    Mercator {
        lon0: f64,
        k: f64,
        fe: f64,
        fn_: f64,
        spherical: bool,
    },
    Cassini {
        lon0: f64,
        fe: f64,
        fn_: f64,
        m0: f64,
    },
    Polar(Polar),
    ObliqueStereo(ObliqueStereo),
    Hotine(Hotine),
    Laea(Laea),
    Albers(Albers),
    ColombiaUrban {
        lat0: f64,
        lon0: f64,
        fe: f64,
        fn_: f64,
        a_: f64,
        b_: f64,
        c_: f64,
        d_: f64,
        h0: f64,
        rho0: f64,
    },
    Krovak(Krovak),
}

impl Projection {
    /// Sets up the projection of a projected CRS.
    pub fn new(crs: &Crs) -> Result<Projection, ProjectionError> {
        if crs.kind != CrsKind::Projected {
            return Err(ProjectionError::NotProjected(crs.code));
        }
        let datum = crs.geodetic_datum().ok_or(ProjectionError::NoDatum)?;
        let ell = datum.ellipsoid.ok_or(ProjectionError::NoDatum)?;
        let mut p = Projection::with(crs.method, &|c| crs.param(c), ell)?;
        // The methods give eastings and northings, except the
        // south-orientated ones (westing, southing) and Lambert West
        // Orientated (westing, northing).
        let (west, south) = match crs.method {
            9808 | 9819 => (true, true),
            9826 => (true, false),
            _ => (false, false),
        };
        let dirs: Vec<&str> = crs.axes().map(|a| a.direction).collect();
        let axis_west = dirs.contains(&"west");
        let axis_south = dirs.contains(&"south");
        let ew = dirs.iter().any(|d| *d == "east" || *d == "west");
        let ns = dirs.iter().any(|d| *d == "north" || *d == "south");
        p.flip = (ew && axis_west != west, ns && axis_south != south);
        Ok(p)
    }

    /// Sets up a method from its parameters (degrees, metres, unity).
    pub fn with(
        method: u32,
        param: &dyn Fn(u32) -> Option<f64>,
        ell: Ellipsoid,
    ) -> Result<Projection, ProjectionError> {
        let p = |c: u32| param(c).ok_or(ProjectionError::MissingParameter(c));
        let p0 = |c: u32| param(c).unwrap_or(0.0);
        let e2 = ell.e2();
        let e = e2.sqrt();
        let a = ell.a;
        let m = match method {
            // Transverse Mercator, and South Orientated.
            9807 | 9808 => Method::Tm(Tm::new(
                ell,
                p0(8801) * D2R,
                p(8802)? * D2R,
                p(8805)?,
                p0(8806),
                p0(8807),
                method == 9808,
            )),
            // Lambert Conic Conformal (1SP) and West Orientated.
            9801 | 9826 => {
                let lat0 = p(8801)? * D2R;
                Method::Lcc(Lcc::one(
                    e,
                    a,
                    lat0,
                    lat0,
                    p(8802)? * D2R,
                    p(8805)?,
                    p0(8806),
                    p0(8807),
                    method == 9826,
                ))
            }
            // Lambert Conic Conformal (1SP variant B).
            1102 => Method::Lcc(Lcc::one(
                e,
                a,
                p(8801)? * D2R,
                p(8821)? * D2R,
                p(8802)? * D2R,
                p(8805)?,
                p0(8826),
                p0(8827),
                false,
            )),
            // Lambert Conic Conformal (2SP), Belgium and Michigan.
            9802 | 9803 | 1051 => {
                let k = if method == 1051 { p(1038)? } else { 1.0 };
                let mut l = Lcc::two(
                    e,
                    a * k,
                    p(8821)? * D2R,
                    p(8822)? * D2R,
                    p(8823)? * D2R,
                    p(8824)? * D2R,
                    p0(8826),
                    p0(8827),
                );
                if method == 9803 {
                    // 29.2985 arc-seconds.
                    l.belgium = (29.2985f64 / 3600.0).to_radians();
                }
                Method::Lcc(l)
            }
            // Mercator variant A, B and Popular Visualisation Pseudo Mercator.
            9804 => {
                let lat0 = p0(8801) * D2R;
                // A non-zero latitude of natural origin scales like variant B.
                let k = p(8805)?
                    * if lat0 != 0.0 {
                        lat0.cos() / (1.0 - e2 * lat0.sin().powi(2)).sqrt()
                    } else {
                        1.0
                    };
                Method::Mercator {
                    lon0: p(8802)? * D2R,
                    k,
                    fe: p0(8806),
                    fn_: p0(8807),
                    spherical: false,
                }
            }
            9805 => {
                let lat1 = p(8823)? * D2R;
                let k = lat1.cos() / (1.0 - e2 * lat1.sin().powi(2)).sqrt();
                Method::Mercator {
                    lon0: p(8802)? * D2R,
                    k,
                    fe: p0(8806),
                    fn_: p0(8807),
                    spherical: false,
                }
            }
            1024 => Method::Mercator {
                lon0: p(8802)? * D2R,
                k: 1.0,
                fe: p0(8806),
                fn_: p0(8807),
                spherical: true,
            },
            // Cassini-Soldner.
            9806 => {
                let lat0 = p(8801)? * D2R;
                Method::Cassini {
                    lon0: p(8802)? * D2R,
                    fe: p0(8806),
                    fn_: p0(8807),
                    m0: meridian(a, e2, lat0),
                }
            }
            // Polar Stereographic variants A, B and C.
            9810 | 9829 | 9830 => Method::Polar(Polar::new(method, &p, &p0, e, a)?),
            9809 => Method::ObliqueStereo(ObliqueStereo::new(
                e,
                a,
                p(8801)? * D2R,
                p(8802)? * D2R,
                p(8805)?,
                p0(8806),
                p0(8807),
            )),
            // Hotine Oblique Mercator variants A and B.
            9812 | 9815 => Method::Hotine(Hotine::new(method == 9815, &p, &p0, e, a)?),
            // Lambert Azimuthal Equal Area (ellipsoidal and spherical).
            9820 | 1027 => Method::Laea(Laea::new(
                if method == 1027 { 0.0 } else { e },
                // The spherical form uses the radius of the authalic sphere.
                if method == 1027 {
                    a * (qsfn(e, e2, FRAC_PI_2) / 2.0).sqrt()
                } else {
                    a
                },
                p(8801)? * D2R,
                p(8802)? * D2R,
                p0(8806),
                p0(8807),
            )),
            9822 => Method::Albers(Albers::new(
                e,
                a,
                p(8821)? * D2R,
                p(8822)? * D2R,
                p(8823)? * D2R,
                p(8824)? * D2R,
                p0(8826),
                p0(8827),
            )),
            1052 => {
                let lat0 = p(8801)? * D2R;
                let h0 = p(1039)?;
                let s = lat0.sin();
                let nu0 = a / (1.0 - e2 * s * s).sqrt();
                let rho0 = a * (1.0 - e2) / (1.0 - e2 * s * s).powf(1.5);
                Method::ColombiaUrban {
                    lat0,
                    lon0: p(8802)? * D2R,
                    fe: p0(8806),
                    fn_: p0(8807),
                    a_: 1.0 + h0 / nu0,
                    b_: lat0.tan() / (2.0 * rho0 * nu0),
                    c_: 1.0 + h0 / a,
                    d_: rho0 * (1.0 + h0 / (a * (1.0 - e2))),
                    h0,
                    rho0,
                }
            }
            9819 | 1041 => Method::Krovak(Krovak::new(method == 1041, &p, &p0, e, a)?),
            m => return Err(ProjectionError::UnsupportedMethod(m)),
        };
        Ok(Projection {
            ellipsoid: ell,
            e,
            e2,
            m,
            flip: (false, false),
        })
    }

    /// Latitude and longitude (degrees) to (easting, northing) in metres.
    pub fn forward(&self, lat: f64, lon: f64) -> Result<(f64, f64), ProjectionError> {
        if !lat.is_finite() || !lon.is_finite() || lat.abs() > 90.0 {
            return Err(ProjectionError::OutOfDomain);
        }
        let r = self.native(lat * D2R, lon * D2R)?;
        let r = (
            if self.flip.0 { -r.0 } else { r.0 },
            if self.flip.1 { -r.1 } else { r.1 },
        );
        if r.0.is_finite() && r.1.is_finite() {
            Ok(r)
        } else {
            Err(ProjectionError::OutOfDomain)
        }
    }

    /// The method's own forward, in radians.
    fn native(&self, phi: f64, lam: f64) -> Result<(f64, f64), ProjectionError> {
        let (e, e2, a) = (self.e, self.e2, self.ellipsoid.a);
        Ok(match &self.m {
            Method::Tm(t) => t.forward(phi, lam),
            Method::Lcc(l) => l.forward(e, phi, lam),
            Method::Mercator {
                lon0,
                k,
                fe,
                fn_,
                spherical,
            } => {
                if phi.abs() >= FRAC_PI_2 {
                    return Err(ProjectionError::OutOfDomain);
                }
                let dl = wrap(lam - lon0);
                let y = if *spherical {
                    (FRAC_PI_4 + phi / 2.0).tan().ln()
                } else {
                    -tsfn(e, phi).ln()
                };
                (fe + a * k * dl, fn_ + a * k * y)
            }
            Method::Cassini { lon0, fe, fn_, m0 } => {
                let (s, c) = phi.sin_cos();
                let aa = wrap(lam - lon0) * c;
                let t = (s / c).powi(2);
                let cc = e2 * c * c / (1.0 - e2);
                let nu = a / (1.0 - e2 * s * s).sqrt();
                let x = nu
                    * (aa - t * aa.powi(3) / 6.0 - (8.0 - t + 8.0 * cc) * t * aa.powi(5) / 120.0);
                let y = meridian(a, e2, phi) - m0
                    + nu * (s / c) * (aa * aa / 2.0 + (5.0 - t + 6.0 * cc) * aa.powi(4) / 24.0);
                (fe + x, fn_ + y)
            }
            Method::Polar(pp) => pp.forward(e, phi, lam),
            Method::ObliqueStereo(o) => o.forward(e, phi, lam),
            Method::Hotine(h) => h.forward(e, phi, lam)?,
            Method::Laea(l) => l.forward(phi, lam),
            Method::Albers(al) => al.forward(e, e2, phi, lam),
            Method::ColombiaUrban {
                lat0,
                lon0,
                fe,
                fn_,
                a_,
                b_,
                h0,
                rho0,
                ..
            } => {
                let s = phi.sin();
                let nu = a / (1.0 - e2 * s * s).sqrt();
                let l = wrap(lam - lon0) * nu * phi.cos();
                let sm = (0.5 * (phi + lat0)).sin();
                let rho_m = a * (1.0 - e2) / (1.0 - e2 * sm * sm).powf(1.5);
                let g = 1.0 + h0 / rho_m;
                (fe + a_ * l, fn_ + g * rho0 * ((phi - lat0) + b_ * l * l))
            }
            Method::Krovak(k) => k.forward(e, phi, lam),
        })
    }

    /// Newton steps on the forward, for the methods whose inverse is a
    /// truncated series (Cassini-Soldner and Colombia Urban lose a
    /// centimetre some hundreds of kilometres from their origin).
    fn refine(&self, x: f64, y: f64, mut phi: f64, mut lam: f64) -> (f64, f64) {
        let h = 1e-7;
        for _ in 0..4 {
            let (Ok(f), Ok(fp), Ok(fl)) = (
                self.native(phi, lam),
                self.native(phi + h, lam),
                self.native(phi, lam + h),
            ) else {
                break;
            };
            let (rx, ry) = (x - f.0, y - f.1);
            if rx.abs() < 1e-6 && ry.abs() < 1e-6 {
                break;
            }
            let (a, b) = ((fp.0 - f.0) / h, (fl.0 - f.0) / h);
            let (c, d) = ((fp.1 - f.1) / h, (fl.1 - f.1) / h);
            let det = a * d - b * c;
            if det.abs() < 1e-30 {
                break;
            }
            phi += (d * rx - b * ry) / det;
            lam += (a * ry - c * rx) / det;
        }
        (phi, lam)
    }

    /// (easting, northing) in metres to latitude and longitude (degrees).
    pub fn inverse(&self, x: f64, y: f64) -> Result<(f64, f64), ProjectionError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(ProjectionError::OutOfDomain);
        }
        let x = if self.flip.0 { -x } else { x };
        let y = if self.flip.1 { -y } else { y };
        let (e, e2, a) = (self.e, self.e2, self.ellipsoid.a);
        let (phi, lam) = match &self.m {
            Method::Tm(t) => t.inverse(x, y),
            Method::Lcc(l) => l.inverse(e, x, y),
            Method::Mercator {
                lon0,
                k,
                fe,
                fn_,
                spherical,
            } => {
                let lam = (x - fe) / (a * k) + lon0;
                let t = (-(y - fn_) / (a * k)).exp();
                let phi = if *spherical {
                    FRAC_PI_2 - 2.0 * t.atan()
                } else {
                    phi_from_ts(e, t)
                };
                (phi, lam)
            }
            Method::Cassini {
                lon0, fe, fn_, m0, ..
            } => {
                let m1 = m0 + (y - fn_);
                let phi1 = footpoint(a, e2, m1);
                let (s, c) = phi1.sin_cos();
                let t = (s / c).powi(2);
                let nu = a / (1.0 - e2 * s * s).sqrt();
                let rho = a * (1.0 - e2) / (1.0 - e2 * s * s).powf(1.5);
                let d = (x - fe) / nu;
                let phi =
                    phi1 - (nu * s / c / rho) * (d * d / 2.0 - (1.0 + 3.0 * t) * d.powi(4) / 24.0);
                let lam =
                    lon0 + (d - t * d.powi(3) / 3.0 + (1.0 + 3.0 * t) * t * d.powi(5) / 15.0) / c;
                self.refine(x, y, phi, lam)
            }
            Method::Polar(pp) => pp.inverse(e, x, y),
            Method::ObliqueStereo(o) => o.inverse(e, x, y),
            Method::Hotine(h) => h.inverse(e, x, y),
            Method::Laea(l) => l.inverse(x, y),
            Method::Albers(al) => al.inverse(x, y),
            Method::ColombiaUrban {
                lon0,
                fe,
                fn_,
                b_,
                c_,
                d_,
                lat0,
                ..
            } => {
                let xx = (x - fe) / c_;
                let phi = lat0 + (y - fn_) / d_ - b_ * xx * xx;
                let s = phi.sin();
                let nu = a / (1.0 - e2 * s * s).sqrt();
                self.refine(x, y, phi, lon0 + xx / (nu * phi.cos()))
            }
            Method::Krovak(k) => k.inverse(e, x, y),
        };
        let (lat, lon) = (phi / D2R, wrap(lam) / D2R);
        if lat.is_finite() && lon.is_finite() && lat.abs() <= 90.0 + 1e-9 {
            Ok((lat.clamp(-90.0, 90.0), lon))
        } else {
            Err(ProjectionError::OutOfDomain)
        }
    }
}

/// An angle wrapped into [-π, π].
fn wrap(l: f64) -> f64 {
    if (-PI..=PI).contains(&l) {
        l
    } else {
        let w = (l + PI).rem_euclid(2.0 * PI) - PI;
        if w == -PI && l > 0.0 { PI } else { w }
    }
}

/// `t` of the conformal projections (GN 7-2), `tan(π/4 − φ/2) / ((1 − e
/// sinφ)/(1 + e sinφ))^(e/2)`.
fn tsfn(e: f64, phi: f64) -> f64 {
    let s = phi.sin();
    (FRAC_PI_4 - phi / 2.0).tan() / ((1.0 - e * s) / (1.0 + e * s)).powf(e / 2.0)
}

/// The latitude whose `t` is `t`.
fn phi_from_ts(e: f64, t: f64) -> f64 {
    let mut phi = FRAC_PI_2 - 2.0 * t.atan();
    for _ in 0..30 {
        let s = phi.sin();
        let next = FRAC_PI_2 - 2.0 * (t * ((1.0 - e * s) / (1.0 + e * s)).powf(e / 2.0)).atan();
        let done = (next - phi).abs() < 1e-14;
        phi = next;
        if done {
            break;
        }
    }
    phi
}

/// The meridian arc from the equator to latitude `phi`.
fn meridian(a: f64, e2: f64, phi: f64) -> f64 {
    let e4 = e2 * e2;
    let e6 = e4 * e2;
    a * ((1.0 - e2 / 4.0 - 3.0 * e4 / 64.0 - 5.0 * e6 / 256.0) * phi
        - (3.0 * e2 / 8.0 + 3.0 * e4 / 32.0 + 45.0 * e6 / 1024.0) * (2.0 * phi).sin()
        + (15.0 * e4 / 256.0 + 45.0 * e6 / 1024.0) * (4.0 * phi).sin()
        - (35.0 * e6 / 3072.0) * (6.0 * phi).sin())
}

/// The latitude whose meridian arc is `m`: the series of GN 7-2, then
/// Newton steps on the arc.
fn footpoint(a: f64, e2: f64, m: f64) -> f64 {
    let mu = m / (a * (1.0 - e2 / 4.0 - 3.0 * e2 * e2 / 64.0 - 5.0 * e2.powi(3) / 256.0));
    let mut phi = footpoint_series(e2, mu);
    for _ in 0..5 {
        let s = phi.sin();
        let rho = a * (1.0 - e2) / (1.0 - e2 * s * s).powf(1.5);
        let d = (m - meridian(a, e2, phi)) / rho;
        phi += d;
        if d.abs() < 1e-15 {
            break;
        }
    }
    phi
}

fn footpoint_series(e2: f64, mu: f64) -> f64 {
    let s = (1.0 - e2).sqrt();
    let e1 = (1.0 - s) / (1.0 + s);
    mu + (3.0 * e1 / 2.0 - 27.0 * e1.powi(3) / 32.0) * (2.0 * mu).sin()
        + (21.0 * e1 * e1 / 16.0 - 55.0 * e1.powi(4) / 32.0) * (4.0 * mu).sin()
        + (151.0 * e1.powi(3) / 96.0) * (6.0 * mu).sin()
        + (1097.0 * e1.powi(4) / 512.0) * (8.0 * mu).sin()
}

/// `q` of the equal-area projections.
fn qsfn(e: f64, e2: f64, phi: f64) -> f64 {
    let s = phi.sin();
    if e < 1e-12 {
        return 2.0 * s;
    }
    (1.0 - e2) * (s / (1.0 - e2 * s * s) - (1.0 / (2.0 * e)) * ((1.0 - e * s) / (1.0 + e * s)).ln())
}

/// The latitude whose `q` is `q`, from the authalic latitude `beta` as
/// first guess (Snyder 3-16; the series of GN 7-2 stops near a millimetre).
fn authalic_inverse(e: f64, q: f64, beta: f64) -> f64 {
    let e2 = e * e;
    let e4 = e2 * e2;
    let e6 = e4 * e2;
    let mut phi = beta
        + (e2 / 3.0 + 31.0 * e4 / 180.0 + 517.0 * e6 / 5040.0) * (2.0 * beta).sin()
        + (23.0 * e4 / 360.0 + 251.0 * e6 / 3780.0) * (4.0 * beta).sin()
        + (761.0 * e6 / 45360.0) * (6.0 * beta).sin();
    if e < 1e-12 {
        return phi;
    }
    for _ in 0..10 {
        let (s, c) = phi.sin_cos();
        if c.abs() < 1e-12 {
            break;
        }
        let w = 1.0 - e2 * s * s;
        let d = w * w / (2.0 * c)
            * (q / (1.0 - e2) - s / w + (1.0 / (2.0 * e)) * ((1.0 - e * s) / (1.0 + e * s)).ln());
        phi += d;
        if d.abs() < 1e-15 {
            break;
        }
    }
    phi
}

/// Transverse Mercator by the Krüger series (Karney 2011, 6th order).
#[derive(Debug, Clone)]
struct Tm {
    lon0: f64,
    k0: f64,
    fe: f64,
    fn_: f64,
    south: bool,
    e: f64,
    /// Rectifying radius.
    big_a: f64,
    alpha: [f64; 6],
    beta: [f64; 6],
    /// The northing of the latitude of origin, scaled.
    m0: f64,
}

impl Tm {
    fn new(ell: Ellipsoid, lat0: f64, lon0: f64, k0: f64, fe: f64, fn_: f64, south: bool) -> Tm {
        let f = ell.f;
        let n = f / (2.0 - f);
        let n2 = n * n;
        let n3 = n2 * n;
        let n4 = n3 * n;
        let n5 = n4 * n;
        let n6 = n5 * n;
        let big_a = ell.a / (1.0 + n) * (1.0 + n2 / 4.0 + n4 / 64.0 + n6 / 256.0);
        let alpha = [
            n / 2.0 - 2.0 * n2 / 3.0 + 5.0 * n3 / 16.0 + 41.0 * n4 / 180.0 - 127.0 * n5 / 288.0
                + 7891.0 * n6 / 37800.0,
            13.0 * n2 / 48.0 - 3.0 * n3 / 5.0 + 557.0 * n4 / 1440.0 + 281.0 * n5 / 630.0
                - 1983433.0 * n6 / 1935360.0,
            61.0 * n3 / 240.0 - 103.0 * n4 / 140.0
                + 15061.0 * n5 / 26880.0
                + 167603.0 * n6 / 181440.0,
            49561.0 * n4 / 161280.0 - 179.0 * n5 / 168.0 + 6601661.0 * n6 / 7257600.0,
            34729.0 * n5 / 80640.0 - 3418889.0 * n6 / 1995840.0,
            212378941.0 * n6 / 319334400.0,
        ];
        let beta = [
            n / 2.0 - 2.0 * n2 / 3.0 + 37.0 * n3 / 96.0 - n4 / 360.0 - 81.0 * n5 / 512.0
                + 96199.0 * n6 / 604800.0,
            n2 / 48.0 + n3 / 15.0 - 437.0 * n4 / 1440.0 + 46.0 * n5 / 105.0
                - 1118711.0 * n6 / 3870720.0,
            17.0 * n3 / 480.0 - 37.0 * n4 / 840.0 - 209.0 * n5 / 4480.0 + 5569.0 * n6 / 90720.0,
            4397.0 * n4 / 161280.0 - 11.0 * n5 / 504.0 - 830251.0 * n6 / 7257600.0,
            4583.0 * n5 / 161280.0 - 108847.0 * n6 / 3991680.0,
            20648693.0 * n6 / 638668800.0,
        ];
        let mut tm = Tm {
            lon0,
            k0,
            fe,
            fn_,
            south,
            e: ell.e(),
            big_a,
            alpha,
            beta,
            m0: 0.0,
        };
        tm.m0 = tm.xi_eta(lat0, 0.0).0 * big_a;
        tm
    }

    /// The Gauss-Krüger ξ and η of a point (unscaled).
    fn xi_eta(&self, phi: f64, dl: f64) -> (f64, f64) {
        let tau = phi.tan();
        let tau_p = if phi.abs() >= FRAC_PI_2 {
            tau
        } else {
            let sigma = (self.e * (self.e * tau / (1.0 + tau * tau).sqrt()).atanh()).sinh();
            tau * (1.0 + sigma * sigma).sqrt() - sigma * (1.0 + tau * tau).sqrt()
        };
        let (sl, cl) = dl.sin_cos();
        let (xi_p, eta_p) = if phi.abs() >= FRAC_PI_2 {
            (phi.signum() * FRAC_PI_2, 0.0)
        } else {
            (
                tau_p.atan2(cl),
                (sl / (tau_p * tau_p + cl * cl).sqrt()).asinh(),
            )
        };
        let mut xi = xi_p;
        let mut eta = eta_p;
        for (j, al) in self.alpha.iter().enumerate() {
            let k = 2.0 * (j as f64 + 1.0);
            xi += al * (k * xi_p).sin() * (k * eta_p).cosh();
            eta += al * (k * xi_p).cos() * (k * eta_p).sinh();
        }
        (xi, eta)
    }

    fn forward(&self, phi: f64, lam: f64) -> (f64, f64) {
        let (xi, eta) = self.xi_eta(phi, wrap(lam - self.lon0));
        let x = self.k0 * self.big_a * eta;
        let y = self.k0 * (self.big_a * xi - self.m0);
        if self.south {
            (self.fe - x, self.fn_ - y)
        } else {
            (self.fe + x, self.fn_ + y)
        }
    }

    fn inverse(&self, x: f64, y: f64) -> (f64, f64) {
        let (dx, dy) = if self.south {
            (self.fe - x, self.fn_ - y)
        } else {
            (x - self.fe, y - self.fn_)
        };
        let xi = (dy / self.k0 + self.m0) / self.big_a;
        let eta = dx / (self.k0 * self.big_a);
        let mut xi_p = xi;
        let mut eta_p = eta;
        for (j, b) in self.beta.iter().enumerate() {
            let k = 2.0 * (j as f64 + 1.0);
            xi_p -= b * (k * xi).sin() * (k * eta).cosh();
            eta_p -= b * (k * xi).cos() * (k * eta).sinh();
        }
        let lam = eta_p.sinh().atan2(xi_p.cos());
        let tau_p = xi_p.sin() / (eta_p.sinh().powi(2) + xi_p.cos().powi(2)).sqrt();
        let phi = tau_to_phi(self.e, tau_p);
        (phi, lam + self.lon0)
    }
}

/// The latitude of the conformal latitude's tangent `tau_p` (Karney).
fn tau_to_phi(e: f64, tau_p: f64) -> f64 {
    if !tau_p.is_finite() {
        return tau_p.signum() * FRAC_PI_2;
    }
    let e2 = e * e;
    let mut tau = tau_p / (1.0 - e2);
    for _ in 0..10 {
        let s1 = (1.0 + tau * tau).sqrt();
        let sigma = (e * (e * tau / s1).atanh()).sinh();
        let tau_i = tau * (1.0 + sigma * sigma).sqrt() - sigma * s1;
        let d = (tau_p - tau_i) / (1.0 + tau_i * tau_i).sqrt() * (1.0 + (1.0 - e2) * tau * tau)
            / ((1.0 - e2) * s1);
        tau += d;
        if d.abs() < 1e-15 * tau.abs().max(1.0) {
            break;
        }
    }
    tau.atan()
}

/// Lambert Conic Conformal.
#[derive(Debug, Clone)]
struct Lcc {
    n: f64,
    /// a·F (and k0 for the 1SP forms).
    af: f64,
    lon0: f64,
    /// The radius at the latitude of the (false) origin.
    r0: f64,
    fe: f64,
    fn_: f64,
    west: bool,
    /// The Belgian angle α (radians).
    belgium: f64,
}

impl Lcc {
    fn m(e: f64, phi: f64) -> f64 {
        phi.cos() / (1.0 - e * e * phi.sin().powi(2)).sqrt()
    }

    /// 1SP forms: natural origin `lat0` gives `n`, the false origin
    /// `latf` gives the northing origin.
    #[allow(clippy::too_many_arguments)]
    fn one(
        e: f64,
        a: f64,
        lat0: f64,
        latf: f64,
        lon0: f64,
        k0: f64,
        fe: f64,
        fn_: f64,
        west: bool,
    ) -> Lcc {
        let n = lat0.sin();
        let f = Lcc::m(e, lat0) / (n * tsfn(e, lat0).powf(n));
        let af = a * f * k0;
        Lcc {
            n,
            af,
            lon0,
            r0: af * tsfn(e, latf).powf(n),
            fe,
            fn_,
            west,
            belgium: 0.0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn two(e: f64, a: f64, latf: f64, lonf: f64, lat1: f64, lat2: f64, ef: f64, nf: f64) -> Lcc {
        let (m1, m2) = (Lcc::m(e, lat1), Lcc::m(e, lat2));
        let (t1, t2) = (tsfn(e, lat1), tsfn(e, lat2));
        let n = if (lat1 - lat2).abs() < 1e-12 {
            lat1.sin()
        } else {
            (m1.ln() - m2.ln()) / (t1.ln() - t2.ln())
        };
        let af = a * m1 / (n * t1.powf(n));
        Lcc {
            n,
            af,
            lon0: lonf,
            r0: af * tsfn(e, latf).powf(n),
            fe: ef,
            fn_: nf,
            west: false,
            belgium: 0.0,
        }
    }

    fn forward(&self, e: f64, phi: f64, lam: f64) -> (f64, f64) {
        let r = if (phi.abs() - FRAC_PI_2).abs() < 1e-15 {
            if phi * self.n > 0.0 {
                0.0
            } else {
                f64::INFINITY
            }
        } else {
            self.af * tsfn(e, phi).powf(self.n)
        };
        let theta = self.n * wrap(lam - self.lon0) - self.belgium;
        let x = r * theta.sin();
        let y = self.r0 - r * theta.cos();
        (
            if self.west { self.fe - x } else { self.fe + x },
            self.fn_ + y,
        )
    }

    fn inverse(&self, e: f64, x: f64, y: f64) -> (f64, f64) {
        let dx = if self.west { self.fe - x } else { x - self.fe };
        let dy = self.r0 - (y - self.fn_);
        let s = self.n.signum();
        let r = s * (dx * dx + dy * dy).sqrt();
        let theta = (dx * s).atan2(dy * s);
        let phi = if r == 0.0 {
            s * FRAC_PI_2
        } else {
            phi_from_ts(e, (r / self.af).powf(1.0 / self.n))
        };
        (phi, (theta + self.belgium) / self.n + self.lon0)
    }
}

/// Polar Stereographic.
#[derive(Debug, Clone)]
struct Polar {
    north: bool,
    lon0: f64,
    /// ρ = scale · t.
    scale: f64,
    fe: f64,
    fn_: f64,
    /// Variant C: ρ at the standard parallel.
    rho_f: f64,
}

impl Polar {
    fn new(
        method: u32,
        p: &dyn Fn(u32) -> Result<f64, ProjectionError>,
        p0: &dyn Fn(u32) -> f64,
        e: f64,
        a: f64,
    ) -> Result<Polar, ProjectionError> {
        let k = ((1.0 + e).powf(1.0 + e) * (1.0 - e).powf(1.0 - e)).sqrt();
        Ok(match method {
            9810 => {
                let lat0 = p(8801)?;
                Polar {
                    north: lat0 > 0.0,
                    lon0: p(8802)? * D2R,
                    scale: 2.0 * a * p(8805)? / k,
                    fe: p0(8806),
                    fn_: p0(8807),
                    rho_f: 0.0,
                }
            }
            _ => {
                let latc = p(8832)? * D2R;
                let north = latc > 0.0;
                let pc = if north { latc } else { -latc };
                let tc = tsfn(e, pc);
                let mc = Lcc::m(e, pc);
                let scale = if (pc - FRAC_PI_2).abs() < 1e-12 {
                    2.0 * a / k
                } else {
                    a * mc / tc
                };
                let (fe, fn_, rho_f) = if method == 9830 {
                    (p0(8826), p0(8827), a * mc)
                } else {
                    (p0(8806), p0(8807), 0.0)
                };
                Polar {
                    north,
                    lon0: p(8833)? * D2R,
                    scale,
                    fe,
                    fn_,
                    rho_f,
                }
            }
        })
    }

    fn forward(&self, e: f64, phi: f64, lam: f64) -> (f64, f64) {
        let t = if self.north {
            tsfn(e, phi)
        } else {
            tsfn(e, -phi)
        };
        let rho = self.scale * t;
        let dl = lam - self.lon0;
        let x = self.fe + rho * dl.sin();
        if self.north {
            (x, self.fn_ + self.rho_f - rho * dl.cos())
        } else {
            (x, self.fn_ - self.rho_f + rho * dl.cos())
        }
    }

    fn inverse(&self, e: f64, x: f64, y: f64) -> (f64, f64) {
        let dx = x - self.fe;
        let dy = if self.north {
            y - self.fn_ - self.rho_f
        } else {
            y - self.fn_ + self.rho_f
        };
        let rho = (dx * dx + dy * dy).sqrt();
        let phi = phi_from_ts(e, rho / self.scale);
        if self.north {
            (phi, self.lon0 + dx.atan2(-dy))
        } else {
            (-phi, self.lon0 + dx.atan2(dy))
        }
    }
}

/// Oblique Stereographic (the double projection of GN 7-2).
#[derive(Debug, Clone)]
struct ObliqueStereo {
    lon0: f64,
    n: f64,
    c: f64,
    chi0: f64,
    two_rk: f64,
    fe: f64,
    fn_: f64,
}

impl ObliqueStereo {
    fn new(e: f64, a: f64, lat0: f64, lon0: f64, k0: f64, fe: f64, fn_: f64) -> ObliqueStereo {
        let e2 = e * e;
        let s0 = lat0.sin();
        let rho0 = a * (1.0 - e2) / (1.0 - e2 * s0 * s0).powf(1.5);
        let nu0 = a / (1.0 - e2 * s0 * s0).sqrt();
        let r = (rho0 * nu0).sqrt();
        let n = (1.0 + e2 * lat0.cos().powi(4) / (1.0 - e2)).sqrt();
        let s1 = (1.0 + s0) / (1.0 - s0);
        let s2 = (1.0 - e * s0) / (1.0 + e * s0);
        let w1 = (s1 * s2.powf(e)).powf(n);
        let sin_chi0 = (w1 - 1.0) / (w1 + 1.0);
        let c = (n + s0) * (1.0 - sin_chi0) / ((n - s0) * (1.0 + sin_chi0));
        let w2 = c * w1;
        let chi0 = ((w2 - 1.0) / (w2 + 1.0)).asin();
        ObliqueStereo {
            lon0,
            n,
            c,
            chi0,
            two_rk: 2.0 * r * k0,
            fe,
            fn_,
        }
    }

    fn forward(&self, e: f64, phi: f64, lam: f64) -> (f64, f64) {
        let dl = self.n * wrap(lam - self.lon0);
        let s = phi.sin();
        let sa = (1.0 + s) / (1.0 - s);
        let sb = (1.0 - e * s) / (1.0 + e * s);
        let w = self.c * (sa * sb.powf(e)).powf(self.n);
        let chi = ((w - 1.0) / (w + 1.0)).asin();
        let (sc, cc) = chi.sin_cos();
        let (s0, c0) = self.chi0.sin_cos();
        let b = 1.0 + sc * s0 + cc * c0 * dl.cos();
        (
            self.fe + self.two_rk * cc * dl.sin() / b,
            self.fn_ + self.two_rk * (sc * c0 - cc * s0 * dl.cos()) / b,
        )
    }

    fn inverse(&self, e: f64, x: f64, y: f64) -> (f64, f64) {
        let e2 = e * e;
        let (dx, dy) = (x - self.fe, y - self.fn_);
        let g = self.two_rk * (FRAC_PI_4 - self.chi0 / 2.0).tan();
        let h = 2.0 * self.two_rk * self.chi0.tan() + g;
        let i = dx.atan2(h + dy);
        let j = dx.atan2(g - dy) - i;
        let chi = self.chi0 + 2.0 * ((dy - dx * (j / 2.0).tan()) / self.two_rk).atan();
        let lam = (j + 2.0 * i) / self.n + self.lon0;
        let sc = chi.sin();
        let psi = 0.5 * ((1.0 + sc) / (self.c * (1.0 - sc))).ln() / self.n;
        let mut phi = 2.0 * psi.exp().atan() - FRAC_PI_2;
        for _ in 0..30 {
            let s = phi.sin();
            let psi_i = ((phi / 2.0 + FRAC_PI_4).tan()
                * ((1.0 - e * s) / (1.0 + e * s)).powf(e / 2.0))
            .ln();
            let next = phi - (psi_i - psi) * phi.cos() * (1.0 - e2 * s * s) / (1.0 - e2);
            let done = (next - phi).abs() < 1e-14;
            phi = next;
            if done {
                break;
            }
        }
        (phi, lam)
    }
}

/// Hotine Oblique Mercator, variants A and B.
#[derive(Debug, Clone)]
struct Hotine {
    big_a: f64,
    b: f64,
    h: f64,
    gamma0: f64,
    lon0: f64,
    uc: f64,
    gammac: f64,
    fe: f64,
    fn_: f64,
}

impl Hotine {
    fn new(
        variant_b: bool,
        p: &dyn Fn(u32) -> Result<f64, ProjectionError>,
        p0: &dyn Fn(u32) -> f64,
        e: f64,
        a: f64,
    ) -> Result<Hotine, ProjectionError> {
        let e2 = e * e;
        let latc = p(8811)? * D2R;
        let lonc = p(8812)? * D2R;
        let alphac = p(8813)? * D2R;
        let gammac = p(8814)? * D2R;
        let kc = p(8815)?;
        let (fe, fn_) = if variant_b {
            (p0(8816), p0(8817))
        } else {
            (p0(8806), p0(8807))
        };
        let s = latc.sin();
        let b = (1.0 + e2 * latc.cos().powi(4) / (1.0 - e2)).sqrt();
        let big_a = a * b * kc * (1.0 - e2).sqrt() / (1.0 - e2 * s * s);
        let t0 = tsfn(e, latc);
        let d = b * (1.0 - e2).sqrt() / (latc.cos() * (1.0 - e2 * s * s).sqrt());
        let d2 = (d * d - 1.0).max(0.0);
        let f = d + d2.sqrt() * latc.signum();
        let h = f * t0.powf(b);
        let g = (f - 1.0 / f) / 2.0;
        let gamma0 = (alphac.sin() / d).clamp(-1.0, 1.0).asin();
        let lon0 = lonc - (g * gamma0.tan()).clamp(-1.0, 1.0).asin() / b;
        let uc = if !variant_b {
            0.0
        } else if (alphac.abs() - FRAC_PI_2).abs() < 1e-12 {
            big_a * (lonc - lon0)
        } else {
            (big_a / b) * d2.sqrt().atan2(alphac.cos())
        };
        // GN 7-2 subtracts |uc|·sign(φc).
        let uc = uc.abs() * latc.signum();
        Ok(Hotine {
            big_a,
            b,
            h,
            gamma0,
            lon0,
            uc,
            gammac,
            fe,
            fn_,
        })
    }

    fn forward(&self, e: f64, phi: f64, lam: f64) -> Result<(f64, f64), ProjectionError> {
        let t = tsfn(e, phi);
        let q = self.h / t.powf(self.b);
        let s = (q - 1.0 / q) / 2.0;
        let tt = (q + 1.0 / q) / 2.0;
        let bl = self.b * wrap(lam - self.lon0);
        let v = bl.sin();
        let u_ = (-v * self.gamma0.cos() + s * self.gamma0.sin()) / tt;
        if u_.abs() >= 1.0 {
            return Err(ProjectionError::OutOfDomain);
        }
        let vv = self.big_a * ((1.0 - u_) / (1.0 + u_)).ln() / (2.0 * self.b);
        let mut u =
            self.big_a * (s * self.gamma0.cos() + v * self.gamma0.sin()).atan2(bl.cos()) / self.b;
        u -= self.uc;
        let (sg, cg) = self.gammac.sin_cos();
        Ok((vv * cg + u * sg + self.fe, u * cg - vv * sg + self.fn_))
    }

    fn inverse(&self, e: f64, x: f64, y: f64) -> (f64, f64) {
        let (dx, dy) = (x - self.fe, y - self.fn_);
        let (sg, cg) = self.gammac.sin_cos();
        let v = dx * cg - dy * sg;
        let u = dy * cg + dx * sg + self.uc;
        let q = (-self.b * v / self.big_a).exp();
        let s = (q - 1.0 / q) / 2.0;
        let tt = (q + 1.0 / q) / 2.0;
        let vv = (self.b * u / self.big_a).sin();
        let uu = (vv * self.gamma0.cos() + s * self.gamma0.sin()) / tt;
        let t = (self.h / ((1.0 + uu) / (1.0 - uu)).sqrt()).powf(1.0 / self.b);
        let phi = phi_from_ts(e, t);
        let lam = self.lon0
            - (s * self.gamma0.cos() - vv * self.gamma0.sin())
                .atan2((self.b * u / self.big_a).cos())
                / self.b;
        (phi, lam)
    }
}

/// Lambert Azimuthal Equal Area.
#[derive(Debug, Clone)]
struct Laea {
    lat0: f64,
    lon0: f64,
    a: f64,
    qp: f64,
    beta0: f64,
    rq: f64,
    d: f64,
    fe: f64,
    fn_: f64,
    e: f64,
}

impl Laea {
    fn new(e: f64, a: f64, lat0: f64, lon0: f64, fe: f64, fn_: f64) -> Laea {
        let e2 = e * e;
        let qp = qsfn(e, e2, FRAC_PI_2);
        let q0 = qsfn(e, e2, lat0);
        let beta0 = (q0 / qp).clamp(-1.0, 1.0).asin();
        let rq = a * (qp / 2.0).sqrt();
        let d = a * (lat0.cos() / (1.0 - e2 * lat0.sin().powi(2)).sqrt()) / (rq * beta0.cos());
        Laea {
            lat0,
            lon0,
            a,
            qp,
            beta0,
            rq,
            d,
            fe,
            fn_,
            e,
        }
    }

    fn polar(&self) -> Option<bool> {
        if (self.lat0.abs() - FRAC_PI_2).abs() < 1e-12 {
            Some(self.lat0 > 0.0)
        } else {
            None
        }
    }

    fn forward(&self, phi: f64, lam: f64) -> (f64, f64) {
        let q = qsfn(self.e, self.e * self.e, phi);
        let dl = wrap(lam - self.lon0);
        if let Some(north) = self.polar() {
            let rho = self.a
                * if north {
                    (self.qp - q).max(0.0).sqrt()
                } else {
                    (self.qp + q).max(0.0).sqrt()
                };
            return if north {
                (self.fe + rho * dl.sin(), self.fn_ - rho * dl.cos())
            } else {
                (self.fe + rho * dl.sin(), self.fn_ + rho * dl.cos())
            };
        }
        let beta = (q / self.qp).clamp(-1.0, 1.0).asin();
        let (sb0, cb0) = self.beta0.sin_cos();
        let (sb, cb) = beta.sin_cos();
        let b = self.rq * (2.0 / (1.0 + sb0 * sb + cb0 * cb * dl.cos())).sqrt();
        (
            self.fe + b * self.d * cb * dl.sin(),
            self.fn_ + (b / self.d) * (cb0 * sb - sb0 * cb * dl.cos()),
        )
    }

    fn inverse(&self, x: f64, y: f64) -> (f64, f64) {
        let e = self.e;
        let (dx, dy) = (x - self.fe, y - self.fn_);
        if let Some(north) = self.polar() {
            let rho = (dx * dx + dy * dy).sqrt();
            let q = if north {
                self.qp - (rho / self.a).powi(2)
            } else {
                (rho / self.a).powi(2) - self.qp
            };
            let beta = (q / self.qp).clamp(-1.0, 1.0).asin();
            let lam = if north { dx.atan2(-dy) } else { dx.atan2(dy) };
            return (
                authalic_inverse(e, self.qp * beta.sin(), beta),
                self.lon0 + lam,
            );
        }
        let rho = ((dx / self.d).powi(2) + (self.d * dy).powi(2)).sqrt();
        if rho == 0.0 {
            return (self.lat0, self.lon0);
        }
        let c = 2.0 * (rho / (2.0 * self.rq)).clamp(-1.0, 1.0).asin();
        let (sb0, cb0) = self.beta0.sin_cos();
        let (sc, ccos) = c.sin_cos();
        let beta = (ccos * sb0 + self.d * dy * sc * cb0 / rho)
            .clamp(-1.0, 1.0)
            .asin();
        let lam = self.lon0
            + (dx * sc).atan2(self.d * rho * cb0 * ccos - self.d * self.d * dy * sb0 * sc);
        (authalic_inverse(e, self.qp * beta.sin(), beta), lam)
    }
}

/// Albers Equal Area.
#[derive(Debug, Clone)]
struct Albers {
    a: f64,
    n: f64,
    c: f64,
    rho0: f64,
    lon0: f64,
    fe: f64,
    fn_: f64,
    qp: f64,
    e: f64,
}

impl Albers {
    #[allow(clippy::too_many_arguments)]
    fn new(e: f64, a: f64, latf: f64, lonf: f64, lat1: f64, lat2: f64, ef: f64, nf: f64) -> Albers {
        let e2 = e * e;
        let (m1, m2) = (Lcc::m(e, lat1), Lcc::m(e, lat2));
        let (q1, q2, qf) = (qsfn(e, e2, lat1), qsfn(e, e2, lat2), qsfn(e, e2, latf));
        let n = if (lat1 - lat2).abs() < 1e-12 {
            lat1.sin()
        } else {
            (m1 * m1 - m2 * m2) / (q2 - q1)
        };
        let c = m1 * m1 + n * q1;
        let rho0 = a * (c - n * qf).max(0.0).sqrt() / n;
        Albers {
            a,
            n,
            c,
            rho0,
            lon0: lonf,
            fe: ef,
            fn_: nf,
            qp: qsfn(e, e2, FRAC_PI_2),
            e,
        }
    }

    fn forward(&self, e: f64, e2: f64, phi: f64, lam: f64) -> (f64, f64) {
        let q = qsfn(e, e2, phi);
        let rho = self.a * (self.c - self.n * q).max(0.0).sqrt() / self.n;
        let theta = self.n * wrap(lam - self.lon0);
        (
            self.fe + rho * theta.sin(),
            self.fn_ + self.rho0 - rho * theta.cos(),
        )
    }

    fn inverse(&self, x: f64, y: f64) -> (f64, f64) {
        let dx = x - self.fe;
        let dy = self.rho0 - (y - self.fn_);
        let s = self.n.signum();
        let rho = (dx * dx + dy * dy).sqrt();
        let theta = (dx * s).atan2(dy * s);
        let q = (self.c - (rho * self.n / self.a).powi(2)) / self.n;
        let beta = (q / self.qp).clamp(-1.0, 1.0).asin();
        (
            authalic_inverse(self.e, q, beta),
            self.lon0 + theta / self.n,
        )
    }
}

/// Krovak, and Krovak (North Orientated).
#[derive(Debug, Clone)]
struct Krovak {
    north: bool,
    lon0: f64,
    alpha_c: f64,
    b: f64,
    t0: f64,
    n: f64,
    r0: f64,
    lat_p: f64,
    fe: f64,
    fn_: f64,
}

impl Krovak {
    fn new(
        north: bool,
        p: &dyn Fn(u32) -> Result<f64, ProjectionError>,
        p0: &dyn Fn(u32) -> f64,
        e: f64,
        a: f64,
    ) -> Result<Krovak, ProjectionError> {
        let e2 = e * e;
        let latc = p(8811)? * D2R;
        let lon0 = p(8833)? * D2R;
        let alpha_c = p(1036)? * D2R;
        let lat_p = p(8818)? * D2R;
        let kp = p(8819)?;
        let s = latc.sin();
        let big_a = a * (1.0 - e2).sqrt() / (1.0 - e2 * s * s);
        let b = (1.0 + e2 * latc.cos().powi(4) / (1.0 - e2)).sqrt();
        let gamma0 = (s / b).asin();
        let t0 = (FRAC_PI_4 + gamma0 / 2.0).tan()
            * ((1.0 + e * s) / (1.0 - e * s)).powf(e * b / 2.0)
            / (FRAC_PI_4 + latc / 2.0).tan().powf(b);
        let n = lat_p.sin();
        let r0 = kp * big_a / lat_p.tan();
        Ok(Krovak {
            north,
            lon0,
            alpha_c,
            b,
            t0,
            n,
            r0,
            lat_p,
            fe: p0(8806),
            fn_: p0(8807),
        })
    }

    fn forward(&self, e: f64, phi: f64, lam: f64) -> (f64, f64) {
        let s = phi.sin();
        let u = 2.0
            * ((self.t0 * (phi / 2.0 + FRAC_PI_4).tan().powf(self.b)
                / ((1.0 + e * s) / (1.0 - e * s)).powf(e * self.b / 2.0))
            .atan()
                - FRAC_PI_4);
        let v = self.b * (self.lon0 - lam);
        let t = (self.alpha_c.cos() * u.sin() + self.alpha_c.sin() * u.cos() * v.cos()).asin();
        let d = (u.cos() * v.sin() / t.cos()).asin();
        let theta = self.n * d;
        let r = self.r0 * (FRAC_PI_4 + self.lat_p / 2.0).tan().powf(self.n)
            / (t / 2.0 + FRAC_PI_4).tan().powf(self.n);
        let xp = r * theta.cos();
        let yp = r * theta.sin();
        if self.north {
            (-(yp + self.fe), -(xp + self.fn_))
        } else {
            // Westing and southing.
            (yp + self.fe, xp + self.fn_)
        }
    }

    fn inverse(&self, e: f64, x: f64, y: f64) -> (f64, f64) {
        let (yp, xp) = if self.north {
            (-x - self.fe, -y - self.fn_)
        } else {
            (x - self.fe, y - self.fn_)
        };
        let r = (xp * xp + yp * yp).sqrt();
        let theta = yp.atan2(xp);
        let d = theta / self.lat_p.sin();
        let t = 2.0
            * (((self.r0 / r).powf(1.0 / self.n) * (FRAC_PI_4 + self.lat_p / 2.0).tan()).atan()
                - FRAC_PI_4);
        let u = (self.alpha_c.cos() * t.sin() - self.alpha_c.sin() * t.cos() * d.cos()).asin();
        let v = (t.cos() * d.sin() / u.cos()).asin();
        let lam = self.lon0 - v / self.b;
        let mut phi = u;
        for _ in 0..30 {
            let s = phi.sin();
            let next = 2.0
                * ((self.t0.powf(-1.0 / self.b)
                    * (u / 2.0 + FRAC_PI_4).tan().powf(1.0 / self.b)
                    * ((1.0 + e * s) / (1.0 - e * s)).powf(e / 2.0))
                .atan()
                    - FRAC_PI_4);
            let done = (next - phi).abs() < 1e-14;
            phi = next;
            if done {
                break;
            }
        }
        (phi, lam)
    }
}
