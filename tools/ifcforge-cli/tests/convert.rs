// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! `ifcforge convert`: every format, read back valid by `ifcforge check`.

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn run(args: &[&str]) -> i32 {
    let out = Command::new(env!("CARGO_BIN_EXE_ifcforge"))
        .args(args)
        .output()
        .expect("the binary runs");
    if !out.status.success() {
        eprintln!("{}", String::from_utf8_lossy(&out.stderr));
    }
    out.status.code().unwrap_or(-1)
}

#[test]
fn converts_between_every_format() {
    let root = root();
    let schemas = root.join("schemas");
    let sample = root
        .join("samples/4.0.2.1__ISO_Spec_-_ReferenceView_V1.2__wall-with-opening-and-window.ifc");
    if !schemas.join("IFC4_ADD2_TC1.exp").is_file() || !sample.is_file() {
        assert!(
            std::env::var_os("IFCFORGE_REQUIRE_SAMPLES").is_none()
                && std::env::var_os("IFCFORGE_REQUIRE_SCHEMAS").is_none(),
            "schemas or samples missing"
        );
        return;
    }
    let dir = std::env::temp_dir().join(format!("ifcforge-convert-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let s = schemas.to_str().unwrap();
    let mut input = sample.clone();
    for (name, format) in [
        ("a.ifcZIP", None),
        ("b.ifcXML", None),
        ("c.ifc", None),
        ("d.zip", Some("ifczip-xml")),
        ("e.xml", Some("ifcxml-2x3")),
    ] {
        let out = dir.join(name);
        let mut args = vec![
            "convert",
            input.to_str().unwrap(),
            out.to_str().unwrap(),
            "--schemas",
            s,
            "--offline",
            "--memory",
            "1",
            "--validate",
            "-q",
        ];
        if let Some(f) = format {
            args.extend(["--format", f]);
        }
        assert_eq!(run(&args), 0, "convert to {name}");
        assert!(!dir.join(format!("{name}.part")).exists());
        let o = out.to_str().unwrap();
        assert_eq!(
            // Conformance to the schema; the buildingSMART rules find a
            // rounded conversion factor in this sample.
            run(&[
                "check",
                o,
                "--schemas",
                s,
                "--offline",
                "--no-buildingsmart",
                "--no-geometry",
                "--no-report",
                "-q"
            ]),
            0,
            "{name} is valid"
        );
        input = out;
    }
    // Wrong uses.
    let c = dir.join("c.ifc");
    let c = c.to_str().unwrap();
    assert_eq!(run(&["convert", c, c, "--schemas", s, "-q"]), 2);
    let unknown = dir.join("x.dat");
    assert_eq!(
        run(&[
            "convert",
            c,
            unknown.to_str().unwrap(),
            "--schemas",
            s,
            "-q"
        ]),
        2
    );
    assert_eq!(run(&["convert", c]), 3);
    // Migration to the other generations, with the reports.
    if schemas.join("IFC2X3_TC1.exp").is_file() && schemas.join("IFC4X3_ADD2.exp").is_file() {
        let reports = dir.join("reports");
        for (name, target) in [("old.ifc", "IFC2X3"), ("new.ifcZIP", "IFC4X3_ADD2")] {
            let out = dir.join(name);
            let args = [
                "convert",
                c,
                out.to_str().unwrap(),
                "--schema",
                target,
                "--report",
                reports.to_str().unwrap(),
                "--schemas",
                s,
                "--offline",
                "--memory",
                "1",
                "--validate",
                "-q",
            ];
            assert_eq!(run(&args), 0, "migrate to {target}");
            let json =
                std::fs::read_to_string(reports.join(format!("{name}.migration.json"))).unwrap();
            assert!(json.contains("\"target_schema\""), "{json}");
            assert!(reports.join(format!("{name}.migration.html")).is_file());
            assert_eq!(
                run(&[
                    "check",
                    out.to_str().unwrap(),
                    "--schemas",
                    s,
                    "--offline",
                    "--no-buildingsmart",
                    "--no-geometry",
                    "--no-report",
                    "-q"
                ]),
                0,
                "{name} is valid"
            );
        }
        assert_eq!(run(&["convert", c, "z.ifc", "--schema", "IFC9", "-q"]), 2);
        // Registry ids: their known deviations are accepted (lenient).
        let diff = Command::new(env!("CARGO_BIN_EXE_ifcforge"))
            .args(["schema", "diff", "IFC4_ADD2_TC1", "IFC2X3_TC1"])
            .env("IFCFORGE_SCHEMAS", &schemas)
            .output()
            .unwrap();
        assert!(diff.status.success());
        assert!(String::from_utf8_lossy(&diff.stdout).contains("LOSS EntityDropped"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}
