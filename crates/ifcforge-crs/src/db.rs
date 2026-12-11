// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The EPSG tables built into the library (`data/*.tsv`, see `NOTICE.md`).
//!
//! The tables stay as the text they are embedded as; an index of codes to
//! line offsets is built the first time a table is searched (some 60 KiB),
//! and a row is split into fields only when it is read.

use std::sync::OnceLock;

static CRS: &str = include_str!("../data/crs.tsv");
static DATUM: &str = include_str!("../data/datum.tsv");
static HELMERT: &str = include_str!("../data/helmert.tsv");

/// The version of the EPSG Dataset the tables come from.
pub fn version() -> &'static str {
    // First line: "# EPSG Dataset v12.029 (2025-10-02), from PROJ ...".
    let line = CRS.lines().next().unwrap_or("");
    line.trim_start_matches("# ").trim_end_matches('.')
}

/// Line offsets of a table, sorted by code (the tables are written sorted).
struct Index {
    codes: Vec<u32>,
    starts: Vec<u32>,
}

impl Index {
    fn build(text: &str) -> Index {
        let mut codes = Vec::new();
        let mut starts = Vec::new();
        let mut at = 0usize;
        for line in text.split_inclusive('\n') {
            if !line.starts_with('#') {
                if let Some(code) = line.split('\t').next().and_then(|c| c.parse().ok()) {
                    codes.push(code);
                    starts.push(at as u32);
                }
            }
            at += line.len();
        }
        Index { codes, starts }
    }

    fn find<'a>(&self, text: &'a str, code: u32) -> Option<&'a str> {
        let i = self.codes.binary_search(&code).ok()?;
        Some(line_at(text, self.starts[i] as usize))
    }

    fn rows<'a>(&'a self, text: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.starts.iter().map(move |&s| line_at(text, s as usize))
    }

    /// The rows whose code is `code` (a table may hold several).
    fn all<'a>(&'a self, text: &'a str, code: u32) -> impl Iterator<Item = &'a str> + 'a {
        let lo = self.codes.partition_point(|&c| c < code);
        let hi = self.codes.partition_point(|&c| c <= code);
        (lo..hi).map(move |i| line_at(text, self.starts[i] as usize))
    }
}

fn line_at(text: &str, start: usize) -> &str {
    let rest = &text[start..];
    rest.split('\n').next().unwrap_or("")
}

fn crs_index() -> &'static Index {
    static I: OnceLock<Index> = OnceLock::new();
    I.get_or_init(|| Index::build(CRS))
}

fn datum_index() -> &'static Index {
    static I: OnceLock<Index> = OnceLock::new();
    I.get_or_init(|| Index::build(DATUM))
}

/// Helmert rows are indexed by their source CRS (second column).
fn helmert_index() -> &'static Index {
    static I: OnceLock<Index> = OnceLock::new();
    I.get_or_init(|| {
        let mut rows: Vec<(u32, u32)> = Vec::new();
        let mut at = 0usize;
        for line in HELMERT.split_inclusive('\n') {
            if !line.starts_with('#') {
                if let Some(src) = line.split('\t').nth(1).and_then(|c| c.parse().ok()) {
                    rows.push((src, at as u32));
                }
            }
            at += line.len();
        }
        rows.sort();
        Index {
            codes: rows.iter().map(|r| r.0).collect(),
            starts: rows.iter().map(|r| r.1).collect(),
        }
    })
}

/// The kind of a coordinate reference system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CrsKind {
    /// Map coordinates (easting, northing) by a map projection.
    Projected,
    /// Latitude and longitude.
    Geographic2D,
    /// Latitude, longitude and ellipsoidal height.
    Geographic3D,
    /// Earth-centred X, Y, Z.
    Geocentric,
    /// Heights (or depths) above a vertical datum.
    Vertical,
    /// A horizontal CRS with a vertical CRS.
    Compound,
    /// A local engineering system.
    Engineering,
}

impl CrsKind {
    fn from_tag(t: &str) -> Option<CrsKind> {
        Some(match t {
            "P" => CrsKind::Projected,
            "G" => CrsKind::Geographic2D,
            "H" => CrsKind::Geographic3D,
            "X" => CrsKind::Geocentric,
            "V" => CrsKind::Vertical,
            "C" => CrsKind::Compound,
            "E" => CrsKind::Engineering,
            _ => return None,
        })
    }

    /// The name EPSG (and PROJ) give the kind, e.g. `projected CRS`.
    pub fn name(self) -> &'static str {
        match self {
            CrsKind::Projected => "projected CRS",
            CrsKind::Geographic2D => "geographic 2D CRS",
            CrsKind::Geographic3D => "geographic 3D CRS",
            CrsKind::Geocentric => "geocentric CRS",
            CrsKind::Vertical => "vertical CRS",
            CrsKind::Compound => "compound CRS",
            CrsKind::Engineering => "engineering CRS",
        }
    }

    /// The name pyproj gives the kind (`CRS.type_name`), e.g. `Projected
    /// CRS`.
    pub fn type_name(self) -> &'static str {
        match self {
            CrsKind::Projected => "Projected CRS",
            CrsKind::Geographic2D => "Geographic 2D CRS",
            CrsKind::Geographic3D => "Geographic 3D CRS",
            CrsKind::Geocentric => "Geocentric CRS",
            CrsKind::Vertical => "Vertical CRS",
            CrsKind::Compound => "Compound CRS",
            CrsKind::Engineering => "Engineering CRS",
        }
    }

    /// Geographic 2D or 3D.
    pub fn is_geographic(self) -> bool {
        matches!(self, CrsKind::Geographic2D | CrsKind::Geographic3D)
    }
}

/// A rectangle of latitudes and longitudes, in degrees. `west` is greater
/// than `east` for an area across the antimeridian.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Extent {
    pub south: f64,
    pub west: f64,
    pub north: f64,
    pub east: f64,
}

impl Extent {
    fn parse(s: &str) -> Option<Extent> {
        let mut it = s.split(' ').map(|v| v.parse::<f64>());
        Some(Extent {
            south: it.next()?.ok()?,
            west: it.next()?.ok()?,
            north: it.next()?.ok()?,
            east: it.next()?.ok()?,
        })
    }

    /// The point lies inside (edges included).
    pub fn contains(&self, lat: f64, lon: f64) -> bool {
        if lat < self.south || lat > self.north {
            return false;
        }
        if self.west <= self.east {
            lon >= self.west && lon <= self.east
        } else {
            lon >= self.west || lon <= self.east
        }
    }

    /// The width in degrees of longitude.
    pub fn width(&self) -> f64 {
        if self.west <= self.east {
            self.east - self.west
        } else {
            360.0 - self.west + self.east
        }
    }

    /// The area on a unit sphere, to compare the sizes of extents.
    pub fn size(&self) -> f64 {
        let r = std::f64::consts::PI / 180.0;
        self.width() * r * ((self.north * r).sin() - (self.south * r).sin()).abs()
    }
}

/// An axis of a coordinate system: its direction and the factor of its
/// unit to metres (lengths) or radians (angles).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Axis {
    pub direction: &'static str,
    pub factor: f64,
}

/// A coordinate reference system of the EPSG Dataset.
#[derive(Debug, Clone, Copy)]
pub struct Crs {
    pub code: u32,
    pub kind: CrsKind,
    pub deprecated: bool,
    pub name: &'static str,
    /// The base geographic CRS (projected), the datum (geographic,
    /// geocentric, vertical, engineering), or the horizontal CRS
    /// (compound).
    pub base: u32,
    /// The vertical CRS of a compound CRS.
    pub vertical: u32,
    /// The EPSG code of the projection method (projected).
    pub method: u32,
    params: &'static str,
    axes: &'static str,
    /// Where the CRS may be used.
    pub extent: Option<Extent>,
    /// The name of the area of use.
    pub area: &'static str,
}

impl Crs {
    fn parse(line: &'static str) -> Option<Crs> {
        let f: Vec<&'static str> = line.split('\t').collect();
        if f.len() < 10 {
            return None;
        }
        let (base, vertical) = match f[4].split_once('+') {
            Some((h, v)) => (h.parse().unwrap_or(0), v.parse().unwrap_or(0)),
            None => (f[4].parse().unwrap_or(0), 0),
        };
        Some(Crs {
            code: f[0].parse().ok()?,
            kind: CrsKind::from_tag(f[1])?,
            deprecated: f[2] == "1",
            name: f[3],
            base,
            vertical,
            method: f[5].parse().unwrap_or(0),
            params: f[6],
            axes: f[7],
            extent: Extent::parse(f[8]),
            area: f[9],
        })
    }

    /// A parameter of the projection, by its EPSG parameter code, in
    /// degrees, metres or unity.
    pub fn param(&self, code: u32) -> Option<f64> {
        self.params.split(';').find_map(|p| {
            let (c, v) = p.split_once('=')?;
            if c.parse::<u32>().ok()? == code {
                v.parse().ok()
            } else {
                None
            }
        })
    }

    /// The parameters of the projection, `(EPSG parameter code, value)`.
    pub fn params(&self) -> impl Iterator<Item = (u32, f64)> + '_ {
        self.params.split(';').filter_map(|p| {
            let (c, v) = p.split_once('=')?;
            Some((c.parse().ok()?, v.parse().ok()?))
        })
    }

    /// The axes of the coordinate system, in order.
    pub fn axes(&self) -> impl Iterator<Item = Axis> + '_ {
        self.axes.split(',').filter_map(|a| {
            let (d, f) = a.rsplit_once(':')?;
            Some(Axis {
                direction: d,
                factor: f.parse().ok()?,
            })
        })
    }

    /// The factor of the horizontal axes' unit to metres, when they share
    /// one length unit (`None` for a geographic CRS or mixed units).
    /// A compound CRS answers for its horizontal CRS.
    pub fn length_unit(&self) -> Option<f64> {
        if self.kind == CrsKind::Compound {
            return crs(self.base)?.length_unit();
        }
        if self.kind != CrsKind::Projected {
            return None;
        }
        let mut unit = None;
        for a in self.axes() {
            let d = a.direction;
            if matches!(d, "east" | "west" | "north" | "south")
                || d.starts_with("North")
                || d.starts_with("South")
            {
                match unit {
                    None => unit = Some(a.factor),
                    Some(u) if u == a.factor => {}
                    Some(_) => return None,
                }
            }
        }
        unit
    }

    /// The first axis points north or south (latitude or northing first).
    pub fn north_first(&self) -> bool {
        self.axes()
            .next()
            .is_some_and(|a| a.direction == "north" || a.direction == "south")
    }

    /// The geodetic datum of a geographic, geocentric or projected CRS
    /// (through its base), or of the horizontal part of a compound CRS.
    pub fn geodetic_datum(&self) -> Option<Datum> {
        match self.kind {
            CrsKind::Geographic2D | CrsKind::Geographic3D | CrsKind::Geocentric => datum(self.base),
            CrsKind::Projected | CrsKind::Compound => crs(self.base)?.geodetic_datum(),
            _ => None,
        }
    }

    /// The geographic CRS a projected CRS is based on (itself when it is
    /// geographic; the horizontal one's for a compound CRS).
    pub fn geographic(&self) -> Option<Crs> {
        match self.kind {
            CrsKind::Geographic2D | CrsKind::Geographic3D => Some(*self),
            CrsKind::Projected | CrsKind::Compound => crs(self.base)?.geographic(),
            _ => None,
        }
    }

    /// The horizontal CRS: itself, or the horizontal part of a compound
    /// CRS.
    pub fn horizontal(&self) -> Option<Crs> {
        match self.kind {
            CrsKind::Compound => crs(self.base)?.horizontal(),
            CrsKind::Projected | CrsKind::Geographic2D | CrsKind::Geographic3D => Some(*self),
            _ => None,
        }
    }

    /// `EPSG:<code>`.
    pub fn id(&self) -> String {
        format!("EPSG:{}", self.code)
    }
}

/// The kind of a datum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DatumKind {
    GeodeticFrame,
    DynamicGeodeticFrame,
    GeodeticEnsemble,
    VerticalFrame,
    VerticalEnsemble,
    Engineering,
}

impl DatumKind {
    /// The name PROJ gives the kind, e.g. `Geodetic Reference Frame`.
    pub fn name(self) -> &'static str {
        match self {
            DatumKind::GeodeticFrame => "Geodetic Reference Frame",
            DatumKind::DynamicGeodeticFrame => "Dynamic Geodetic Reference Frame",
            DatumKind::GeodeticEnsemble | DatumKind::VerticalEnsemble => "Datum Ensemble",
            DatumKind::VerticalFrame => "Vertical Reference Frame",
            DatumKind::Engineering => "Engineering Datum",
        }
    }

    pub fn is_geodetic(self) -> bool {
        matches!(
            self,
            DatumKind::GeodeticFrame
                | DatumKind::DynamicGeodeticFrame
                | DatumKind::GeodeticEnsemble
        )
    }

    pub fn is_vertical(self) -> bool {
        matches!(self, DatumKind::VerticalFrame | DatumKind::VerticalEnsemble)
    }
}

/// An ellipsoid by its semi-major axis (metres) and flattening.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ellipsoid {
    pub a: f64,
    /// Flattening (0 for a sphere).
    pub f: f64,
}

impl Ellipsoid {
    pub const WGS84: Ellipsoid = Ellipsoid {
        a: 6378137.0,
        f: 1.0 / 298.257223563,
    };

    /// The first eccentricity squared.
    pub fn e2(&self) -> f64 {
        self.f * (2.0 - self.f)
    }

    pub fn e(&self) -> f64 {
        self.e2().sqrt()
    }
}

/// A datum of the EPSG Dataset.
#[derive(Debug, Clone, Copy)]
pub struct Datum {
    pub code: u32,
    pub kind: DatumKind,
    pub deprecated: bool,
    pub name: &'static str,
    /// The ellipsoid (geodetic datums).
    pub ellipsoid: Option<Ellipsoid>,
    /// The longitude of the prime meridian from Greenwich, in degrees.
    pub prime_meridian: f64,
}

impl Datum {
    fn parse(line: &'static str) -> Option<Datum> {
        let f: Vec<&'static str> = line.split('\t').collect();
        if f.len() < 7 {
            return None;
        }
        let kind = match f[1] {
            "G" => DatumKind::GeodeticFrame,
            "D" => DatumKind::DynamicGeodeticFrame,
            "N" => DatumKind::GeodeticEnsemble,
            "V" => DatumKind::VerticalFrame,
            "W" => DatumKind::VerticalEnsemble,
            "E" => DatumKind::Engineering,
            _ => return None,
        };
        let ellipsoid = match (f[4].parse::<f64>(), f[5].parse::<f64>()) {
            (Ok(a), Ok(inv_f)) => Some(Ellipsoid {
                a,
                f: if inv_f == 0.0 { 0.0 } else { 1.0 / inv_f },
            }),
            _ => None,
        };
        Some(Datum {
            code: f[0].parse().ok()?,
            kind,
            deprecated: f[2] == "1",
            name: f[3],
            ellipsoid,
            prime_meridian: f[6].parse().unwrap_or(0.0),
        })
    }
}

/// A coordinate reference system by its EPSG code.
pub fn crs(code: u32) -> Option<Crs> {
    crs_index().find(CRS, code).and_then(Crs::parse)
}

/// A datum by its EPSG code.
pub fn datum(code: u32) -> Option<Datum> {
    datum_index().find(DATUM, code).and_then(Datum::parse)
}

/// Every coordinate reference system, in the order of their codes.
pub fn all_crs() -> impl Iterator<Item = Crs> {
    crs_index().rows(CRS).filter_map(Crs::parse)
}

/// Every datum, in the order of their codes.
pub fn all_datums() -> impl Iterator<Item = Datum> {
    datum_index().rows(DATUM).filter_map(Datum::parse)
}

/// The Helmert parameters of a transformation to WGS 84.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Helmert {
    /// The EPSG code of the transformation.
    pub code: u32,
    /// The geographic CRS it starts from.
    pub source: u32,
    /// 9603 geocentric translations, 9606 position vector, 9607
    /// coordinate frame, 9636 and 1063 Molodensky-Badekas.
    pub method: u32,
    /// Accuracy in metres, when given.
    pub accuracy: Option<f64>,
    /// Translations in metres.
    pub t: [f64; 3],
    /// Rotations in arc-seconds, in the convention of `method`.
    pub r: [f64; 3],
    /// Scale difference in parts per million.
    pub ppm: f64,
    /// The evaluation point of Molodensky-Badekas, in metres.
    pub pivot: [f64; 3],
    pub extent: Option<Extent>,
    /// E.g. `Amersfoort to WGS 84 (4)`.
    pub name: &'static str,
}

impl Helmert {
    fn parse(line: &'static str) -> Option<Helmert> {
        let f: Vec<&'static str> = line.split('\t').collect();
        if f.len() < 15 {
            return None;
        }
        let n = |i: usize| f[i].parse::<f64>().unwrap_or(0.0);
        Some(Helmert {
            code: f[0].parse().ok()?,
            source: f[1].parse().ok()?,
            method: f[2].parse().ok()?,
            accuracy: f[3].parse().ok(),
            t: [n(4), n(5), n(6)],
            r: [n(7), n(8), n(9)],
            ppm: n(10),
            pivot: [n(11), n(12), n(13)],
            extent: Extent::parse(f[14]),
            name: f.get(15).copied().unwrap_or(""),
        })
    }
}

/// The Helmert transformations from a geographic CRS to WGS 84.
pub fn helmert_from(source: u32) -> impl Iterator<Item = Helmert> {
    helmert_index()
        .all(HELMERT, source)
        .filter_map(Helmert::parse)
}

/// A name in the form used to compare names: lower-case letters and
/// digits only, so that `WGS 84`, `WGS84` and `wgs_84` are equal.
pub fn normalise_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The coordinate reference system an identifier names: `EPSG:25832`,
/// `EPSG::25832`, `urn:ogc:def:crs:EPSG::25832`,
/// `http://www.opengis.net/def/crs/EPSG/0/25832`, or the exact name of a
/// CRS (`ETRS89 / UTM zone 32N`, current CRS before deprecated ones).
/// A compound of two codes (`EPSG:25832+5783`) gives the horizontal one.
pub fn lookup(text: &str) -> Option<Crs> {
    let t = text.trim();
    if let Some(code) = epsg_code(t) {
        return crs(code);
    }
    let key = normalise_name(t);
    if key.is_empty() {
        return None;
    }
    let mut found: Option<Crs> = None;
    for c in all_crs() {
        if normalise_name(c.name) == key {
            if !c.deprecated {
                return Some(c);
            }
            found.get_or_insert(c);
        }
    }
    found
}

/// The EPSG code of an identifier (see [`lookup`]), the horizontal one of
/// `EPSG:a+b`.
pub fn epsg_code(t: &str) -> Option<u32> {
    let lower = t.trim().to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("epsg") {
        r
    } else if let Some(i) = lower.find(":epsg:") {
        &lower[i + 5..]
    } else {
        // http://www.opengis.net/def/crs/EPSG/0/<code>
        let i = lower.find("/epsg/")?;
        lower[i + 6..].split_once('/')?.1
    };
    let digits = rest.trim_start_matches([':', ' ']);
    let digits = digits.rsplit(':').next().unwrap_or(digits);
    let head = digits.split('+').next()?.trim();
    if head.is_empty() || !head.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    head.parse().ok()
}
