// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Georeferencing from WGS 84 to map coordinates and back, the choice of a
//! CRS at a place, and the `IfcMapConversion` of a site.

use ifcforge_crs::*;

/// WGS 84 to map coordinates, against PROJ 9.3.0 where PROJ uses a
/// Helmert transformation (or none) without grids: Turin, Amsterdam,
/// Zurich, London, Frankfurt, Atlanta.
#[test]
fn from_wgs84_matches_proj() {
    for (code, lat, lon, x, y, tol) in [
        (
            3003,
            45.0703,
            7.6869,
            1396659.8557487014,
            4991618.23007238,
            0.001,
        ),
        (
            28992,
            52.3731,
            4.8922,
            121290.51440293598,
            487362.2765797711,
            0.001,
        ),
        (
            2056,
            47.3769,
            8.5417,
            2683303.8937390875,
            1247925.6278982032,
            0.001,
        ),
        (
            27700,
            51.5074,
            -0.1278,
            530028.7469491747,
            180380.09425125568,
            0.001,
        ),
        (
            31467,
            50.1109,
            8.6821,
            3477334.8112219083,
            5552790.75307998,
            0.001,
        ),
        (
            25832,
            45.0703,
            7.6869,
            396634.27569877345,
            4991598.530320928,
            0.001,
        ),
        (
            6707,
            45.0703,
            7.6869,
            396634.27569877345,
            4991598.530320928,
            0.001,
        ),
        // US survey feet.
        (
            2240,
            33.75,
            -84.39,
            2228700.2665025266,
            1364166.672347744,
            0.001,
        ),
    ] {
        let c = crs(code).unwrap();
        let (e, n, s) = from_wgs84(&c, lat, lon).unwrap();
        assert!(
            (e - x).abs() < tol && (n - y).abs() < tol,
            "EPSG:{code}: {e} {n}, PROJ {x} {y} ({s:?})"
        );
        // And back, to a millimetre: a datum transformation in 2D drops
        // the height it changes, as PROJ does.
        let w = to_wgs84(&c, e, n).unwrap();
        assert!(
            (w.lat - lat).abs() < 2e-8 && (w.lon - lon).abs() < 2e-8,
            "EPSG:{code}: {w:?}"
        );
    }
}

#[test]
fn datum_transformation_is_reported() {
    let w = to_wgs84(&crs(3003).unwrap(), 1396659.8557, 4991618.2301).unwrap();
    assert!(w.transformed && w.transformation.is_some(), "{w:?}");
    // On WGS 84 itself nothing is applied.
    let w = to_wgs84(&crs(32632).unwrap(), 396634.0, 4991598.0).unwrap();
    assert!(w.transformed && w.transformation.is_none(), "{w:?}");
}

#[test]
fn lookup_by_code_urn_and_name() {
    for (text, code) in [
        ("EPSG:25832", 25832),
        ("epsg:25832", 25832),
        ("EPSG::25832", 25832),
        ("urn:ogc:def:crs:EPSG::25832", 25832),
        ("urn:ogc:def:crs:EPSG:9.8:25832", 25832),
        ("http://www.opengis.net/def/crs/EPSG/0/25832", 25832),
        ("EPSG:7415", 7415),
        ("EPSG:25832+5783", 25832),
        ("ETRS89 / UTM zone 32N", 25832),
        ("Amersfoort / RD New", 28992),
    ] {
        assert_eq!(lookup(text).map(|c| c.code), Some(code), "{text}");
    }
    for text in ["EPSG:0000", "EPSG:12invalid", "WKT", "", "EPSG:"] {
        assert!(lookup(text).is_none(), "{text}");
    }
    let c = crs(7415).unwrap();
    assert_eq!(c.kind, CrsKind::Compound);
    assert_eq!(c.length_unit(), Some(1.0));
    assert_eq!(c.horizontal().unwrap().code, 28992);
    assert!((crs(2240).unwrap().length_unit().unwrap() - 1200.0 / 3937.0).abs() < 1e-16);
    assert_eq!(crs(28992).unwrap().length_unit(), Some(1.0));
    assert!(version().starts_with("EPSG Dataset v12"));
}

#[test]
fn candidates_at_a_place() {
    // Turin.
    let c = candidates(45.0703, 7.6869, true);
    let codes: Vec<u32> = c.iter().map(|c| c.code).collect();
    for want in [3003, 25832, 32632, 6707, 7791] {
        assert!(codes.contains(&want), "EPSG:{want} not in {codes:?}");
    }
    // The most local first: an Italian grid before the European UTM zone.
    let pos = |code| codes.iter().position(|&c| c == code).unwrap();
    assert!(pos(3003) < pos(25832));
    assert!(
        c.iter()
            .all(|c| c.length_unit() == Some(1.0) && !c.deprecated)
    );
    assert_eq!(utm(45.0703, 7.6869), Some(32632));
    assert_eq!(utm(-33.9, 18.4), Some(32734));
    assert_eq!(utm(60.0, 5.0), Some(32632));
    assert_eq!(utm(78.0, 15.0), Some(32633));
    assert_eq!(utm(85.0, 0.0), None);
}

#[test]
fn grid_convergence_and_scale() {
    let c = crs(32632).unwrap();
    // On the central meridian: no convergence, the scale of the zone.
    let g = grid(&c, 45.0, 9.0).unwrap();
    assert!(
        g.convergence.abs() < 1e-6 && (g.scale - 0.9996).abs() < 1e-6,
        "{g:?}"
    );
    // West of it the meridians lean towards the central one going north:
    // true north lies east of grid north.
    let g = grid(&c, 45.0703, 7.6869).unwrap();
    assert!(g.convergence > 0.9 && g.convergence < 1.0, "{g:?}");
}

#[test]
fn map_conversion_round_trip() {
    let c = crs(25832).unwrap();
    for (north, unit) in [
        ([0.0, 1.0], 1.0),
        ([0.5f64.sin(), 0.5f64.cos()], 0.001),
        ([-1.0, 0.0], 0.3048),
    ] {
        let site = Site {
            lat: 45.0703,
            lon: 7.6869,
            height: 239.0,
            true_north: north,
        };
        let mc = map_conversion(&c, &site, unit).unwrap();
        assert!((mc.scale - unit).abs() < 1e-12);
        assert!((mc.x_axis_abscissa.hypot(mc.x_axis_ordinate) - 1.0).abs() < 1e-12);
        let (back, w) = site_of(&c, &mc).unwrap();
        assert!(
            (back.lat - site.lat).abs() < 1e-9 && (back.lon - site.lon).abs() < 1e-9,
            "{back:?}"
        );
        assert!(
            (back.true_north[0] - north[0]).abs() < 1e-9
                && (back.true_north[1] - north[1]).abs() < 1e-9,
            "{back:?}"
        );
        assert!(w.transformed);
    }
    // A project whose Y axis points to true north: X is turned by the
    // convergence on the grid.
    let mc = map_conversion(
        &c,
        &Site {
            lat: 45.0703,
            lon: 7.6869,
            height: 0.0,
            true_north: [0.0, 1.0],
        },
        1.0,
    )
    .unwrap();
    let g = grid(&c, 45.0703, 7.6869).unwrap();
    let angle = mc.x_axis_ordinate.atan2(mc.x_axis_abscissa).to_degrees();
    assert!((angle + g.convergence).abs() < 1e-9, "{angle} {g:?}");
}

#[test]
fn compound_plane_angles() {
    assert_eq!(to_compound(45.0703), [45, 4, 13, 80_000]);
    assert_eq!(to_compound(-7.5), [-7, -30, 0, 0]);
    assert!((from_compound(&[45, 4, 13, 80_000]) - 45.0703).abs() < 1e-12);
    assert!((from_compound(&[-7, -30]) + 7.5).abs() < 1e-12);
}
