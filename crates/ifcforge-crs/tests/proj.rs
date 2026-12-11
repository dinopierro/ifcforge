// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The projections against PROJ. `tests/data/proj.tsv` holds points that
//! PROJ projected (code, method, latitude, longitude on the base CRS,
//! easting, northing in the CRS's unit); `IFCFORGE_PROJ_REFERENCE` names a
//! fuller file of the same form (written by `scripts/build-epsg.py
//! --reference`).

use ifcforge_crs::{Projection, crs};
use std::collections::BTreeMap;

/// Per method: points, worst forward and worst inverse error (metres).
type ByMethod = BTreeMap<u32, (usize, f64, f64)>;

fn compare(text: &str) -> (usize, ByMethod, Vec<String>) {
    let mut by_method = ByMethod::new();
    let mut unsupported = 0;
    let mut bad = Vec::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let f: Vec<&str> = line.split('\t').collect();
        let code: u32 = f[0].parse().unwrap();
        let v: Vec<f64> = f[2..6].iter().map(|x| x.parse().unwrap()).collect();
        let c = crs(code).unwrap();
        let unit = c.length_unit().unwrap();
        // EPSG's own worked example agrees with us there, PROJ 9.3 leaves
        // out the 29.2985" of the Belgian variant.
        if c.method == 9803 {
            continue;
        }
        let mut v = v;
        let first: Vec<_> = c.axes().map(|a| a.direction).collect();
        // PROJ (always_xy) puts easting first but keeps south-west
        // orientated axes in the CRS's order; we give the east-west one
        // first.
        if first.first() == Some(&"south") && first.get(1) == Some(&"west") {
            v.swap(2, 3);
        }
        // EASE-Grid: axes along meridians, in an order PROJ keeps.
        if first.iter().any(|d| d.contains("along")) && c.method == 1027 {
            continue;
        }
        let Ok(p) = Projection::new(&c) else {
            unsupported += 1;
            continue;
        };
        let (x, y) = p.forward(v[0], v[1]).unwrap();
        let fwd = ((x / unit - v[2]).powi(2) + (y / unit - v[3]).powi(2)).sqrt() * unit;
        let (la, lo) = p.inverse(v[2] * unit, v[3] * unit).unwrap();
        let mut dlon = (lo - v[1]).abs();
        if dlon > 180.0 {
            dlon = 360.0 - dlon;
        }
        // In metres on the ground.
        let inv = ((la - v[0]).abs().max(dlon * v[0].to_radians().cos())) * 111_000.0;
        let m = by_method.entry(c.method).or_default();
        m.0 += 1;
        m.1 = m.1.max(fwd);
        m.2 = m.2.max(inv);
        if fwd > 0.001 || inv > 0.001 {
            bad.push(format!(
                "EPSG:{code} method {} at {:?}: forward {fwd:.6} m, inverse {inv:.6} m",
                c.method,
                &v[..2]
            ));
        }
    }
    (unsupported, by_method, bad)
}

#[test]
fn projections_agree_with_proj() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/proj.tsv"))
        .unwrap();
    let (_, by_method, bad) = compare(&text);
    assert!(by_method.len() >= 15, "{by_method:?}");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn full_reference() {
    let Ok(path) = std::env::var("IFCFORGE_PROJ_REFERENCE") else {
        return;
    };
    let text = std::fs::read_to_string(path).unwrap();
    let (unsupported, by_method, bad) = compare(&text);
    for (m, (n, f, i)) in &by_method {
        println!("method {m}: {n} points, forward {f:.6} m, inverse {i:.6} m");
    }
    println!("unsupported points: {unsupported}");
    for b in bad
        .iter()
        .filter(|b| !b.contains("method 9822") && !b.contains("method 9820"))
        .take(60)
    {
        println!("{b}");
    }
    assert!(bad.is_empty(), "{} points differ", bad.len());
}

/// Helmert transformations against PROJ: `tests/data/helmert.tsv` holds
/// (transformation, source CRS, latitude, longitude, and the WGS 84
/// latitude and longitude PROJ gives); `IFCFORGE_HELMERT_REFERENCE` names a
/// fuller file of the same form.
fn compare_helmert(text: &str) -> (usize, f64, Vec<String>) {
    use ifcforge_crs::datum::{from_geocentric, to_geocentric};
    use ifcforge_crs::{Ellipsoid, helmert_from};
    let mut n = 0;
    let mut worst: f64 = 0.0;
    let mut bad = Vec::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let f: Vec<&str> = line.split('\t').collect();
        let code: u32 = f[0].parse().unwrap();
        let src: u32 = f[1].parse().unwrap();
        let v: Vec<f64> = f[2..6].iter().map(|x| x.parse().unwrap()).collect();
        let h = helmert_from(src).find(|h| h.code == code).unwrap();
        let ell = crs(src)
            .unwrap()
            .geodetic_datum()
            .unwrap()
            .ellipsoid
            .unwrap();
        let p = h.apply(to_geocentric(ell, v[0], v[1], 0.0), false);
        let (la, lo, hh) = from_geocentric(Ellipsoid::WGS84, p);
        let d = (la - v[2])
            .abs()
            .max((lo - v[3]).abs() * v[2].to_radians().cos())
            * 111_000.0;
        // And back, with the height the transformation gave.
        let q = h.apply(to_geocentric(Ellipsoid::WGS84, la, lo, hh), true);
        let (bla, blo, _) = from_geocentric(ell, q);
        let back = (bla - v[0])
            .abs()
            .max((blo - v[1]).abs() * v[0].to_radians().cos())
            * 111_000.0;
        n += 1;
        worst = worst.max(d);
        if d > 0.001 || back > 0.001 {
            bad.push(format!(
                "EPSG:{code} from EPSG:{src}: {d:.6} m, back {back:.6} m"
            ));
        }
    }
    (n, worst, bad)
}

#[test]
fn helmert_agrees_with_proj() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/helmert.tsv"
    ))
    .unwrap();
    let (n, _, bad) = compare_helmert(&text);
    assert!(n >= 20, "{n}");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn full_helmert_reference() {
    let Ok(path) = std::env::var("IFCFORGE_HELMERT_REFERENCE") else {
        return;
    };
    let (n, worst, bad) = compare_helmert(&std::fs::read_to_string(path).unwrap());
    println!("{n} transformations, worst {worst:.6} m");
    for b in bad.iter().take(30) {
        println!("{b}");
    }
    assert!(bad.is_empty(), "{} differ", bad.len());
}
