// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Builds the same small model in IFC2X3, IFC4 and IFC4X3 with every
//! authoring operation, then checks that it is valid (instances and
//! rules) and that the geometry engine finds the expected shapes and
//! georeferencing.

use std::path::PathBuf;

use ifcforge_author::{Author, run};
use ifcforge_geometry::{Engine, Options};
use ifcforge_model::{Model, SchemaLibrary};
use serde_json::{Value as Json, json};

const SCHEMAS: [&str; 3] = ["IFC2X3_TC1", "IFC4_ADD2_TC1", "IFC4X3_ADD2"];

fn schemas() -> Option<SchemaLibrary> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    if SCHEMAS
        .iter()
        .any(|id| !dir.join(format!("{id}.exp")).exists())
    {
        assert!(
            std::env::var("IFCFORGE_REQUIRE_SCHEMAS").as_deref() != Ok("1"),
            "schemas are missing"
        );
        return None;
    }
    Some(SchemaLibrary::new(&dir))
}

fn call(m: &mut Model, a: &mut Author, op: &str, args: Json) -> Json {
    run(m, a, op, &args.to_string()).unwrap_or_else(|e| panic!("{op}: {e}"))
}

fn id(v: &Json, key: &str) -> u64 {
    v[key].as_u64().unwrap_or_else(|| panic!("{key} in {v}"))
}

fn volume(engine: &Engine, product: u64) -> f64 {
    let shape = engine.product_shape(product).unwrap().unwrap();
    shape.pieces.iter().map(|p| p.mesh.volume()).sum()
}

/// A unit cube from (0, 0, 0), as positions and indices facing outward.
fn cube() -> Json {
    json!({
        "positions": [0,0,0, 1,0,0, 1,1,0, 0,1,0, 0,0,1, 1,0,1, 1,1,1, 0,1,1],
        "indices": [0,2,1, 0,3,2, 4,5,6, 4,6,7, 0,1,5, 0,5,4, 1,2,6, 1,6,5, 2,3,7, 2,7,6, 3,0,4, 3,4,7]
    })
}

#[test]
fn the_same_model_in_every_schema() {
    let Some(mut lib) = schemas() else { return };
    let rules = ifcforge_rules::Rules::builtin();
    for schema in SCHEMAS {
        let mut m = Model::new(lib.by_id(schema).unwrap());
        let mut a = Author::default();
        call(
            &mut m,
            &mut a,
            "setup",
            json!({"seed": "0123456789abcdef0123456789abcdef", "time": 1_700_000_000}),
        );
        let p = call(
            &mut m,
            &mut a,
            "project",
            json!({"name": "Test", "unit": "mm", "storeys": [{"name": "Ground", "elevation": 0}, {"name": "First", "elevation": 3}]}),
        );
        let storeys: Vec<u64> = p["storeys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap())
            .collect();
        assert_eq!(storeys.len(), 2);

        // A wall of 5 x 0.3 x 3 m with a 1 x 2 m opening and a window.
        let body = call(
            &mut m,
            &mut a,
            "extrusion",
            json!({"profile": {"rectangle": [5.0, 0.3]}, "depth": 3.0}),
        );
        let wall = call(
            &mut m,
            &mut a,
            "element",
            json!({"entity": "IfcWall", "name": "Wall", "container": storeys[0], "items": [id(&body, "item")], "predefinedType": "SOLIDWALL"}),
        );
        let hole = call(
            &mut m,
            &mut a,
            "extrusion",
            json!({"profile": {"rectangle": [1.0, 0.5]}, "depth": 2.0}),
        );
        let opening = call(
            &mut m,
            &mut a,
            "opening",
            json!({"host": id(&wall, "element"), "items": [id(&hole, "item")], "placement": {"location": [0.0, 0.0, 0.5]}}),
        );
        let window = call(
            &mut m,
            &mut a,
            "element",
            json!({"entity": "IfcWindow", "name": "Window", "container": storeys[0]}),
        );
        call(
            &mut m,
            &mut a,
            "fill",
            json!({"opening": id(&opening, "element"), "element": id(&window, "element")}),
        );
        call(
            &mut m,
            &mut a,
            "color",
            json!({"items": [id(&body, "item")], "color": [0.8, 0.2, 0.1], "transparency": 0.25}),
        );
        call(
            &mut m,
            &mut a,
            "properties",
            json!({"objects": [id(&wall, "element")], "name": "Pset_WallCommon", "properties": {
                "IsExternal": true, "Reference": {"type": "IfcIdentifier", "value": "W1"}, "ThermalTransmittance": {"type": "IfcThermalTransmittanceMeasure", "value": 0.3}
            }}),
        );

        // A cube mesh on the first floor, a polygon slab with a hole, a space.
        let mesh = call(&mut m, &mut a, "mesh", cube());
        let proxy = call(
            &mut m,
            &mut a,
            "element",
            json!({"entity": "IfcBuildingElementProxy", "container": storeys[1], "items": [id(&mesh, "item")], "placement": {"location": [10.0, 0.0, 0.0]}}),
        );
        let slab_body = call(
            &mut m,
            &mut a,
            "extrusion",
            json!({"profile": {"polygon": [[0,0],[4,0],[4,4],[0,4]], "holes": [[[1,1],[1,2],[2,2],[2,1]]]}, "depth": 0.2}),
        );
        let slab = call(
            &mut m,
            &mut a,
            "element",
            json!({"entity": "IfcSlab", "container": storeys[1], "items": [id(&slab_body, "item")], "placement": {"location": [0, 10, 0]}}),
        );
        let room = call(
            &mut m,
            &mut a,
            "extrusion",
            json!({"profile": {"rectangle": [4.0, 3.0]}, "depth": 2.7}),
        );
        let space = call(
            &mut m,
            &mut a,
            "spatial",
            json!({"entity": "IfcSpace", "name": "Room", "parent": storeys[0], "items": [id(&room, "item")]}),
        );
        assert!(id(&space, "element") > 0);
        let geo = call(
            &mut m,
            &mut a,
            "georeference",
            json!({"crs": "EPSG:32632", "latitude": 45.07, "longitude": 7.69, "height": 240.0, "trueNorth": 10.0}),
        );
        assert!(
            (geo["eastings"].as_f64().unwrap() - 396_400.0).abs() < 1000.0,
            "{geo}"
        );
        if schema == "IFC2X3_TC1" {
            assert!(wall["notes"].as_array().unwrap().len() == 1, "{wall}");
        } else {
            assert!(wall["notes"].as_array().unwrap().is_empty(), "{wall}");
        }

        // Valid, rules included, and no error from the buildingSMART rules.
        let v = m.validate(true).unwrap();
        assert!(v.is_valid(), "{schema}: {v:#?}");
        let errors: Vec<String> = rules
            .run(&m)
            .iter()
            .flat_map(|r| {
                r.errors()
                    .filter(|o| o.severity == ifcforge_rules::Severity::Error)
                    .map(move |o| format!("{}: {o:?}", r.code))
            })
            .collect();
        assert!(errors.is_empty(), "{schema}: {errors:#?}");

        // The engine reads it back.
        let engine = Engine::new(&m, Options::default());
        let w = volume(&engine, id(&wall, "element"));
        assert!((w - (4.5 - 0.6)).abs() < 1e-6, "{schema}: wall volume {w}");
        let c = volume(&engine, id(&proxy, "element"));
        assert!((c - 1.0).abs() < 1e-9, "{schema}: cube volume {c}");
        let s = volume(&engine, id(&slab, "element"));
        assert!(
            (s - (16.0 - 1.0) * 0.2).abs() < 1e-9,
            "{schema}: slab volume {s}"
        );
        let loc = &engine.location;
        assert!(loc.georeference.is_some(), "{schema}: not georeferenced");

        // Global ids are unique.
        let mut gids = std::collections::BTreeSet::new();
        for root in m.instances_of("IfcRoot", true).unwrap() {
            let ifcforge_model::Value::String(g) = m.get(root, "GlobalId").unwrap() else {
                panic!()
            };
            assert_eq!(g.len(), 22);
            assert!(gids.insert(g));
        }
    }
}

#[test]
fn mistakes_are_reported() {
    let Some(mut lib) = schemas() else { return };
    let mut m = Model::new(lib.by_id("IFC4_ADD2_TC1").unwrap());
    let mut a = Author::default();
    let e = |m: &mut Model, a: &mut Author, op: &str, j: Json| {
        run(m, a, op, &j.to_string()).unwrap_err().to_string()
    };
    assert!(
        e(&mut m, &mut a, "element", json!({"entity": "IfcWall"})).contains("create a project")
    );
    assert!(e(&mut m, &mut a, "nothing", json!({})).contains("unknown operation"));
    assert!(e(&mut m, &mut a, "project", json!({"unit": "yd"})).contains("unit"));
    call(&mut m, &mut a, "project", json!({}));
    assert!(e(&mut m, &mut a, "project", json!({})).contains("already has a project"));
    assert!(
        e(
            &mut m,
            &mut a,
            "extrusion",
            json!({"profile": {"circle": 1, "rectangle": [1, 1]}, "depth": 1})
        )
        .contains("exactly one")
    );
    assert!(
        e(
            &mut m,
            &mut a,
            "mesh",
            json!({"positions": [0, 0, 0], "indices": [0, 1, 2]})
        )
        .contains("past")
    );
    assert!(
        e(
            &mut m,
            &mut a,
            "element",
            json!({"entity": "IfcPropertySet"})
        )
        .contains("not a product")
    );
    assert!(
        e(
            &mut m,
            &mut a,
            "georeference",
            json!({"crs": "EPSG:0", "latitude": 0, "longitude": 0})
        )
        .contains("no EPSG")
    );
    assert!(
        e(
            &mut m,
            &mut a,
            "element",
            json!({"entity": "IfcWall", "colour": 1})
        )
        .contains("unknown field")
    );
}
