// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Writing IFCX, on the buildingSMART samples (scripts/fetch-samples.sh)
//! and the published schemas (scripts/fetch-schemas.sh): every node a
//! child names exists, every attribute has a schema (imported or in the
//! file), the objects keep their `GlobalId` as path, and the meshes are
//! well formed. `IFCFORGE_IFCX_OUT=dir` also writes the files there.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use ifcforge_ifcx::{WriteOptions, ids, write_ifcx};
use ifcforge_model::{Model, OpenOptions, SchemaLibrary};
use serde_json::Value as Json;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn required(var: &str) -> bool {
    std::env::var(var).is_ok_and(|v| v == "1")
}

/// The attributes the imported buildingSMART schemas define.
const IMPORTED: &[&str] = &[
    "bsi::ifc::class",
    "bsi::ifc::material",
    "bsi::ifc::presentation::diffuseColor",
    "bsi::ifc::presentation::opacity",
    "usd::usdgeom::mesh",
    "usd::usdgeom::visibility",
    "usd::xformop",
    "bsi::ifc::prop::Name",
    "bsi::ifc::prop::Description",
    "bsi::ifc::prop::UsageType",
    "bsi::ifc::prop::RefElevation",
    "bsi::ifc::prop::ElevationOfRefHeight",
    "bsi::ifc::prop::ElevationOfTerrain",
    "bsi::ifc::prop::NumberOfStoreys",
    "bsi::ifc::prop::IsExternal",
    "bsi::ifc::prop::Volume",
    "bsi::ifc::prop::NetVolume",
    "bsi::ifc::prop::Height",
    "bsi::ifc::prop::Width",
    "bsi::ifc::prop::Length",
    "bsi::ifc::prop::Depth",
    "bsi::ifc::prop::NetArea",
    "bsi::ifc::prop::NetSideArea",
    "bsi::ifc::prop::CrossSectionArea",
    "bsi::ifc::prop::Station",
    "bsi::ifc::prop::TypeName",
];

/// Writes a sample; None when the sample or its schema is missing.
fn write(name: &str) -> Option<(Model, Json, String)> {
    let path = root().join("samples").join(name);
    if !path.exists() {
        assert!(!required("IFCFORGE_REQUIRE_SAMPLES"), "{name} is missing");
        return None;
    }
    let mut lib = SchemaLibrary::new(root().join("schemas"));
    let model = match Model::open(&path, &mut lib, OpenOptions::default()) {
        Ok(m) => m,
        Err(e) => {
            assert!(!required("IFCFORGE_REQUIRE_SCHEMAS"), "{name}: {e}");
            return None;
        }
    };
    let options = WriteOptions {
        id: name.replace(".ifc", ".ifcx"),
        timestamp: "2026-12-12T00:00:00Z".into(),
        ..WriteOptions::default()
    };
    let (bytes, summary) = write_ifcx(&model, Vec::new(), &options, None).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    if let Ok(dir) = std::env::var("IFCFORGE_IFCX_OUT") {
        std::fs::write(PathBuf::from(dir).join(&options.id), &text).unwrap();
    }
    assert!(summary.objects > 0, "{summary:?}");
    let json: Json = serde_json::from_str(&text).expect("JSON");
    Some((model, json, text))
}

/// The checks every written file passes.
fn well_formed(name: &str, json: &Json) {
    assert_eq!(json["header"]["ifcxVersion"], "ifcx_alpha");
    let data = json["data"].as_array().unwrap();
    let schemas = json["schemas"].as_object().unwrap();
    let paths: HashSet<&str> = data.iter().map(|n| n["path"].as_str().unwrap()).collect();
    for n in data {
        for field in ["children", "inherits"] {
            if let Some(m) = n[field].as_object() {
                for (k, v) in m {
                    assert!(
                        k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
                        "{name}: child name {k}"
                    );
                    let p = v.as_str().unwrap();
                    assert!(
                        paths.contains(p),
                        "{name}: {field} {k} -> {p} is not a node"
                    );
                }
            }
        }
        if let Some(a) = n["attributes"].as_object() {
            for (k, v) in a {
                assert!(
                    IMPORTED.contains(&k.as_str()) || schemas.contains_key(k),
                    "{name}: attribute {k} has no schema"
                );
                if let Some(d) = schemas.get(k) {
                    check_value(name, k, &d["value"], v);
                }
                if k == "usd::usdgeom::mesh" {
                    let points = v["points"].as_array().unwrap();
                    let idx = v["faceVertexIndices"].as_array().unwrap();
                    assert_eq!(idx.len() % 3, 0);
                    assert!(
                        idx.iter()
                            .all(|i| (i.as_u64().unwrap() as usize) < points.len())
                    );
                    assert!(points.iter().all(|p| p.as_array().unwrap().len() == 3));
                }
                if k == "usd::xformop" {
                    let m = v["transform"].as_array().unwrap();
                    assert_eq!(m.len(), 4);
                    assert_eq!(m[3][3], 1);
                }
            }
        }
    }
}

/// A value against a value description of the file's schemas.
fn check_value(name: &str, key: &str, d: &Json, v: &Json) {
    let ok = match d["dataType"].as_str().unwrap() {
        "Real" => v.is_number(),
        "Integer" => v.is_i64() || v.is_u64(),
        "Boolean" => v.is_boolean(),
        "String" => v.is_string(),
        "Array" => {
            for x in v.as_array().unwrap() {
                check_value(name, key, &d["arrayRestrictions"]["value"], x);
            }
            true
        }
        "Object" => {
            for (k, sub) in d["objectRestrictions"]["values"].as_object().unwrap() {
                check_value(name, key, sub, &v[k]);
            }
            true
        }
        other => panic!("{name}: {key}: data type {other}"),
    };
    assert!(ok, "{name}: {key} = {v} is not {d}");
}

#[test]
fn every_sample_writes_well_formed_ifcx() {
    let list = std::fs::read_to_string(root().join("crates/ifcforge-step/samples.tsv")).unwrap();
    let mut done = 0;
    for name in list
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split('\t').next())
    {
        let Some((_, json, _)) = write(name) else {
            continue;
        };
        well_formed(name, &json);
        done += 1;
    }
    eprintln!("{done} samples written as IFCX");
}

#[test]
fn objects_keep_their_identity_and_structure() {
    let name = "4.3.2.0__Simple-Scene__Building-Architecture.ifc";
    let Some((model, json, _)) = write(name) else {
        return;
    };
    let data = json["data"].as_array().unwrap();
    let by_path: HashMap<&str, &Json> = data
        .iter()
        .map(|n| (n["path"].as_str().unwrap(), n))
        .collect();
    // The project of the sample, as the buildingSMART IFC5 example of the
    // same scene writes it, under the root (the first node).
    let project = "979fc9ff-61c8-47d8-9280-131984bfcf28";
    let root = &data[0];
    assert!(
        root["children"]
            .as_object()
            .unwrap()
            .values()
            .any(|v| v == project)
    );
    assert_eq!(
        by_path[project]["attributes"]["bsi::ifc::class"]["code"],
        "IfcProject"
    );
    // Every product with a GlobalId is a node with its class.
    for p in model.instances_of("IfcProduct", true).unwrap() {
        if model.is_kind_of(p, "IfcOpeningElement").unwrap() {
            continue;
        }
        let ifcforge_step::Value::String(g) = model.get(p, "GlobalId").unwrap() else {
            continue;
        };
        let path = ids::guid_to_uuid(&g).unwrap();
        let node = by_path
            .get(path.as_str())
            .unwrap_or_else(|| panic!("{g} is not written"));
        let class = node["attributes"]["bsi::ifc::class"]["code"]
            .as_str()
            .unwrap();
        assert_eq!(class, model.entity_name(p).unwrap());
    }
    // Walls have a body, a colour, a material and their properties.
    let walls = model.instances_of("IfcWall", true).unwrap();
    assert!(!walls.is_empty());
    let mut bodies = 0;
    for w in walls {
        let ifcforge_step::Value::String(g) = model.get(w, "GlobalId").unwrap() else {
            continue;
        };
        let node = by_path[ids::guid_to_uuid(&g).unwrap().as_str()];
        if let Some(c) = node["children"].as_object() {
            for (k, p) in c {
                if k.starts_with("Body") {
                    let b = by_path[p.as_str().unwrap()];
                    assert!(b["attributes"]["usd::usdgeom::mesh"].is_object());
                    bodies += 1;
                    let style = b["inherits"]["style"].as_str().unwrap();
                    assert!(
                        by_path[style]["attributes"]["bsi::ifc::presentation::diffuseColor"]
                            .is_array()
                    );
                }
            }
        }
        assert!(node["inherits"]["material"].is_string(), "{node}");
    }
    assert!(bodies > 0);
}

/// Reads IFCX text into an IFC4.3 model.
fn read_back(text: &str) -> Option<(Model, ifcforge_ifcx::ReadSummary)> {
    let mut lib = SchemaLibrary::new(root().join("schemas"));
    let ir = match lib.by_id("IFC4X3_ADD2") {
        Ok(ir) => ir,
        Err(e) => {
            assert!(!required("IFCFORGE_REQUIRE_SCHEMAS"), "{e}");
            return None;
        }
    };
    Some(
        ifcforge_ifcx::read_ifcx(
            &[&text.as_bytes().to_vec() as &dyn ifcforge_step::ByteSource],
            ir,
            OpenOptions::default(),
        )
        .expect("read"),
    )
}

/// Every product with geometry, by GlobalId: its bounding box in the
/// world, metres.
fn boxes(model: &Model) -> HashMap<String, [f64; 6]> {
    let engine = ifcforge_geometry::Engine::new(
        model,
        ifcforge_geometry::Options {
            coordinates: ifcforge_geometry::Coordinates::Project,
            spaces: true,
            ..ifcforge_geometry::Options::default()
        },
    );
    let mut out = HashMap::new();
    for p in engine.products() {
        let Ok(Some(shape)) = engine.product_shape(p) else {
            continue;
        };
        let mut b = [f64::MAX, f64::MAX, f64::MAX, f64::MIN, f64::MIN, f64::MIN];
        for piece in &shape.pieces {
            for v in &piece.mesh.positions {
                let q = shape.placement.point(*v);
                for (k, x) in [q.x, q.y, q.z].into_iter().enumerate() {
                    b[k] = b[k].min(x);
                    b[k + 3] = b[k + 3].max(x);
                }
            }
        }
        if b[0] <= b[3] {
            if let ifcforge_step::Value::String(g) = model.get(p, "GlobalId").unwrap() {
                out.insert(g, b);
            }
        }
    }
    out
}

#[test]
fn ifcx_reads_back_into_a_valid_model() {
    for name in [
        "4.3.2.0__Simple-Scene__Building-Architecture.ifc",
        "4.0.2.1__ISO_Spec_-_ReferenceView_V1.2__wall-with-opening-and-window.ifc",
    ] {
        let Some((model, _, text)) = write(name) else {
            continue;
        };
        let Some((back, summary)) = read_back(&text) else {
            return;
        };
        assert!(summary.objects > 0 && summary.meshes > 0, "{summary:?}");
        let report = back.validate_with(true, None).unwrap();
        assert!(
            report.is_valid(),
            "{name}: {:?} {:?}",
            report
                .instances
                .diagnostics
                .list
                .iter()
                .take(5)
                .collect::<Vec<_>>(),
            report
                .rules
                .as_ref()
                .map(|r| r.failures.iter().take(5).collect::<Vec<_>>())
        );
        // The same objects, in the same places.
        let a = boxes(&model);
        let b = boxes(&back);
        assert!(!a.is_empty());
        for (g, x) in &a {
            let y = b
                .get(g)
                .unwrap_or_else(|| panic!("{name}: {g} has no geometry"));
            let d = x
                .iter()
                .zip(y)
                .map(|(p, q)| (p - q).abs())
                .fold(0.0, f64::max);
            assert!(d < 1e-3, "{name}: {g} moved by {d}: {x:?} {y:?}");
        }
        // Names, properties and materials came back.
        for p in model.instances_of("IfcWall", true).unwrap() {
            let g = model.get(p, "GlobalId").unwrap();
            let q = back
                .instances_of("IfcWall", true)
                .unwrap()
                .into_iter()
                .find(|&q| back.get(q, "GlobalId").unwrap() == g)
                .unwrap();
            assert_eq!(model.get(p, "Name").unwrap(), back.get(q, "Name").unwrap());
        }
        assert!(summary.materials > 0, "{summary:?}");
        assert!(summary.properties > 0, "{summary:?}");
    }
}

/// The buildingSMART IFC5 examples, when `IFCFORGE_IFCX_EXAMPLES` names a
/// folder holding them (they are not part of the repository).
#[test]
fn ifc5_examples_read() {
    let Ok(dir) = std::env::var("IFCFORGE_IFCX_EXAMPLES") else {
        return;
    };
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "ifcx") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let Some((back, summary)) = read_back(&text) else {
            return;
        };
        let report = back.validate_with(false, None).unwrap();
        eprintln!(
            "{}: {} objects, {} meshes, valid {}, {:?}",
            path.display(),
            summary.objects,
            summary.meshes,
            report.is_valid(),
            report
                .instances
                .diagnostics
                .list
                .iter()
                .take(3)
                .collect::<Vec<_>>()
        );
        assert!(
            report.instances.diagnostics.errors == 0,
            "{}",
            path.display()
        );
    }
}

#[test]
fn ifcx_is_checked_as_ifc4x3() {
    let Some((_, _, text)) = write("4.3.2.0__Simple-Scene__Building-Architecture.ifc") else {
        return;
    };
    let mut lib = SchemaLibrary::new(root().join("schemas"));
    let Ok(ir) = lib.by_id(ifcforge_ifcx::SCHEMA) else {
        return;
    };
    let bytes = text.as_bytes().to_vec();
    let source: &dyn ifcforge_step::ByteSource = &bytes;
    assert!(ifcforge_ifcx::is_ifcx_source(source));
    let (step, model, summary) = ifcforge_ifcx::to_step(
        &[source],
        ir,
        OpenOptions {
            memory_budget: Some(1 << 20),
            ..OpenOptions::default()
        },
    )
    .expect("converted");
    assert!(!model.is_empty() && summary.objects > 0);
    let express = std::fs::read_to_string(root().join("schemas/IFC4X3_ADD2.exp")).unwrap();
    let mut provide = |_: &'static ifcforge_schema::registry::SchemaEntry| {
        Ok(ifcforge_check::SchemaText {
            text: express.clone(),
            source: "IFC4X3_ADD2.exp".into(),
        })
    };
    let options = ifcforge_check::CheckOptions {
        file_name: "model.ifcx".into(),
        rules: true,
        ..ifcforge_check::CheckOptions::default()
    };
    let report = ifcforge_check::check(&step, &options, &mut provide);
    assert_eq!(
        report.result.outcome,
        ifcforge_check::Outcome::Valid,
        "{}",
        report.summary_text()
    );
    assert!(ifcforge_ifcx::check_note(&summary).contains("IFC4X3_ADD2"));
}
