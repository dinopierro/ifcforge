// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The `crs` command.

use std::process::Command;

fn run(args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ifcforge"))
        .args(args)
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn info_find_and_convert() {
    let (ok, out) = run(&["crs", "info", "EPSG:25832"]);
    assert!(
        ok && out.contains("ETRS89 / UTM zone 32N") && out.contains("EPSG:9807"),
        "{out}"
    );
    let (ok, out) = run(&["crs", "find", "45.0703", "7.6869"]);
    assert!(
        ok && out.contains("EPSG:3003") && out.contains("UTM: EPSG:32632"),
        "{out}"
    );
    let (ok, out) = run(&["crs", "to-map", "EPSG:25832", "45.0703", "7.6869"]);
    assert!(
        ok && out.contains("easting     396634.2757") && out.contains("northing    4991598.530"),
        "{out}"
    );
    let (ok, out) = run(&[
        "crs",
        "to-latlon",
        "EPSG:25832",
        "396634.2757",
        "4991598.5303",
    ]);
    assert!(ok && out.contains("(45° 4′ 13.0"), "{out}");
    let (ok, out) = run(&[
        "crs",
        "map-conversion",
        "EPSG:28992",
        "52.3731",
        "4.8922",
        "--unit",
        "mm",
    ]);
    assert!(
        ok && out.contains("Scale              0.001")
            && out.contains("RefLatitude        (52, 22, 23, 160000)"),
        "{out}"
    );
    let (ok, _) = run(&["crs", "info", "EPSG:1"]);
    assert!(!ok);
}
