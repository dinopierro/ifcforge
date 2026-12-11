// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Geometry from primitives in IFC2X3, IFC4 and IFC4X3: every operation
//! of the JSON API, checked against exact volumes and bounds by the
//! geometry engine, then the whole model against the schema and the
//! buildingSMART rules.

use std::f64::consts::PI;
use std::path::PathBuf;

use ifcforge_author::{Author, run};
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

struct T<'a> {
    m: &'a mut Model,
    a: &'a mut Author,
    schema: &'static str,
}

impl T<'_> {
    fn call(&mut self, op: &str, args: Json) -> Json {
        run(self.m, self.a, op, &args.to_string())
            .unwrap_or_else(|e| panic!("{}: {op} {args}: {e}", self.schema))
    }

    fn fails(&mut self, op: &str, args: Json, needle: &str) {
        match run(self.m, self.a, op, &args.to_string()) {
            Ok(v) => panic!("{}: {op} {args}: expected an error, got {v}", self.schema),
            Err(e) => assert!(
                e.to_string().contains(needle),
                "{}: {op}: {e} lacks {needle:?}",
                self.schema
            ),
        }
    }

    fn item(&mut self, op: &str, args: Json) -> u64 {
        let v = self.call(op, args);
        v["item"].as_u64().unwrap_or_else(|| panic!("{op}: {v}"))
    }

    fn measure(&mut self, item: u64) -> Json {
        self.call("measure", json!({ "item": item }))
    }

    /// Checks the volume of an item within `rel`.
    fn volume(&mut self, what: &str, item: u64, expected: f64, rel: f64) -> Json {
        let m = self.measure(item);
        let v = m["volume"]
            .as_f64()
            .unwrap_or_else(|| panic!("{}: {what}: not closed: {m}", self.schema));
        assert!(
            (v - expected).abs() <= rel * expected.abs(),
            "{}: {what}: volume {v}, expected {expected}",
            self.schema
        );
        m
    }

    /// An element with these items, so the representation is checked too.
    fn element(&mut self, entity: &str, items: &[u64]) -> u64 {
        let v = self.call(
            "element",
            json!({ "entity": entity, "items": items, "placement": { "absolute": true } }),
        );
        v["element"].as_u64().unwrap()
    }
}

fn near(a: &Json, b: [f64; 3], what: &str) {
    for k in 0..3 {
        let v = a[k].as_f64().unwrap_or(f64::NAN);
        assert!((v - b[k]).abs() < 1e-6, "{what}: {a} != {b:?}");
    }
}

/// A 3 x 3 patch of degree 2 spanning a parallelogram, its centre raised
/// by `lift` along `up`.
fn patch(o: [f64; 3], du: [f64; 3], dv: [f64; 3], lift: f64, up: [f64; 3]) -> Json {
    let rows: Vec<Vec<[f64; 3]>> = (0..3)
        .map(|i| {
            (0..3)
                .map(|j| {
                    let (s, t) = (i as f64 / 2.0, j as f64 / 2.0);
                    let l = if i == 1 && j == 1 { lift } else { 0.0 };
                    [
                        o[0] + du[0] * s + dv[0] * t + up[0] * l,
                        o[1] + du[1] * s + dv[1] * t + up[1] * l,
                        o[2] + du[2] * s + dv[2] * t + up[2] * l,
                    ]
                })
                .collect()
        })
        .collect();
    json!({ "degree": [2, 2], "points": rows })
}

#[test]
fn geometry_from_primitives_in_every_schema() {
    let Some(mut lib) = schemas() else { return };
    let rules = ifcforge_rules::Rules::builtin();
    for schema in SCHEMAS {
        let mut m = Model::new(lib.by_id(schema).unwrap());
        let mut a = Author::default();
        let mut t = T {
            m: &mut m,
            a: &mut a,
            schema,
        };
        t.call("setup", json!({"seed": "42", "time": 1_700_000_000}));
        t.call("project", json!({ "unit": "mm" }));
        let ifc4 = schema != "IFC2X3_TC1";
        let mut solids: Vec<(&str, u64)> = Vec::new();

        // CSG primitives.
        let bx = t.item("box", json!({ "size": [2, 1, 0.5] }));
        let mb = t.volume("box", bx, 1.0, 1e-9);
        near(&mb["bounds"]["max"], [2.0, 1.0, 0.5], "box bounds");
        near(&mb["centroid"], [1.0, 0.5, 0.25], "box centroid");
        let cyl = t.item("cylinder", json!({ "radius": 0.5, "height": 2 }));
        t.volume("cylinder", cyl, PI * 0.25 * 2.0, 0.01);
        let sph = t.item(
            "sphere",
            json!({ "radius": 1, "position": { "location": [0, 0, 5] } }),
        );
        let ms = t.volume("sphere", sph, 4.0 / 3.0 * PI, 0.02);
        near(&ms["centroid"], [0.0, 0.0, 5.0], "sphere centroid");
        let cone = t.item("cone", json!({ "radius": 1, "height": 3 }));
        t.volume("cone", cone, PI, 0.02);
        let pyr = t.item("pyramid", json!({ "size": [2, 2], "height": 3 }));
        t.volume("pyramid", pyr, 4.0, 1e-9);
        t.fails("box", json!({ "size": [1, -1, 1] }), "positive");
        t.fails("sphere", json!({}), "radius");
        solids.extend([
            ("IfcBuildingElementProxy", bx),
            ("IfcColumn", cyl),
            ("IfcBuildingElementProxy", sph),
        ]);
        solids.extend([
            ("IfcBuildingElementProxy", cone),
            ("IfcBuildingElementProxy", pyr),
        ]);

        // A torus, revolved: 2 pi^2 R r^2.
        let torus = t.item(
            "revolution",
            json!({
                "profile": { "circle": 0.25, "center": [1, 0] },
                "axis": { "location": [0, 0], "direction": [0, 1] }
            }),
        );
        t.volume("torus", torus, 2.0 * PI * PI * 0.0625, 0.02);
        let half = t.item(
            "revolution",
            json!({
                "profile": { "rectangle": [1, 1], "center": [1.5, 0.5] },
                "axis": { "direction": [0, 1] },
                "angle": 180
            }),
        );
        // A half ring from radius 1 to 2, 1 high.
        t.volume("half ring", half, PI / 2.0 * (4.0 - 1.0), 0.02);
        solids.extend([
            ("IfcBuildingElementProxy", torus),
            ("IfcBuildingElementProxy", half),
        ]);

        // Curves and profiles: a half disk from an arc and a line.
        let arc = t.item("circle", json!({ "radius": 1, "start": -90, "end": 90 }));
        let line = t.item("polyline", json!({ "points": [[0, 1], [0, -1]] }));
        let d = t.item("compositeCurve", json!({ "segments": [arc, line] }));
        let half_disk = t.item(
            "extrusion",
            json!({ "profile": { "curve": d }, "depth": 1 }),
        );
        t.volume("half disk", half_disk, PI / 2.0, 0.01);
        // A quarter disk with an exact rational arc.
        let q = t.call(
            "nurbsCurve",
            json!({
                "degree": 2,
                "points": [[1, 0], [1, 1], [0, 1]],
                "weights": [1, std::f64::consts::FRAC_1_SQRT_2, 1]
            }),
        );
        assert_eq!(
            q["notes"].as_array().unwrap().is_empty(),
            ifc4,
            "{schema}: {q}"
        );
        let back = t.item("polyline", json!({ "points": [[0, 1], [0, 0], [1, 0]] }));
        let qd = t.item("compositeCurve", json!({ "segments": [q["item"], back] }));
        let quarter = t.item(
            "extrusion",
            json!({ "profile": { "curve": qd }, "depth": 2 }),
        );
        t.volume("quarter disk", quarter, PI / 2.0, 0.01);
        solids.extend([("IfcSlab", half_disk), ("IfcSlab", quarter)]);

        // A pipe along a polyline, and a sweep along a curve.
        let path = t.item("polyline", json!({ "points": [[0, 0, 0], [3, 0, 0]] }));
        let pipe = t.item(
            "pipe",
            json!({ "path": path, "radius": 0.1, "innerRadius": 0.05 }),
        );
        t.volume("pipe", pipe, PI * (0.01 - 0.0025) * 3.0, 0.02);
        solids.push(("IfcBuildingElementProxy", pipe));
        if ifc4 {
            let up = t.item("polyline", json!({ "points": [[0, 0, 0], [0, 0, 2]] }));
            let sweep = t.item(
                "sweep",
                json!({ "profile": { "rectangle": [0.2, 0.3] }, "path": up }),
            );
            t.volume("sweep", sweep, 0.12, 1e-6);
            solids.push(("IfcMember", sweep));
        } else {
            let up = t.item("polyline", json!({ "points": [[0, 0, 0], [0, 0, 2]] }));
            t.fails(
                "sweep",
                json!({ "profile": { "rectangle": [0.2, 0.3] }, "path": up }),
                "IfcFixedReferenceSweptAreaSolid",
            );
        }

        // Faceted breps: a unit cube, and a square face with a hole.
        let cube = t.item(
            "brep",
            json!({ "faces": [
                { "outer": [[0,0,0],[0,1,0],[1,1,0],[1,0,0]] },
                { "outer": [[0,0,1],[1,0,1],[1,1,1],[0,1,1]] },
                { "outer": [[0,0,0],[1,0,0],[1,0,1],[0,0,1]] },
                { "outer": [[1,0,0],[1,1,0],[1,1,1],[1,0,1]] },
                { "outer": [[1,1,0],[0,1,0],[0,1,1],[1,1,1]] },
                { "outer": [[0,1,0],[0,0,0],[0,0,1],[0,1,1]] }
            ] }),
        );
        t.volume("brep cube", cube, 1.0, 1e-9);
        let sheet = t.item(
            "brep",
            json!({ "faces": [{
                "outer": [[0,0,0],[2,0,0],[2,2,0],[0,2,0]],
                "holes": [[[0.5,0.5,0],[1.5,0.5,0],[1.5,1.5,0],[0.5,1.5,0]]]
            }] }),
        );
        let ms = t.measure(sheet);
        assert!(ms["volume"].is_null(), "{schema}: {ms}");
        assert!(
            (ms["area"].as_f64().unwrap() - 3.0).abs() < 1e-9,
            "{schema}: {ms}"
        );
        solids.push(("IfcBuildingElementProxy", cube));

        // NURBS surfaces closing a cube whose top bulges: 1 + lift / 9.
        let lift = 0.9;
        let faces = [
            patch([0., 0., 0.], [0., 1., 0.], [1., 0., 0.], 0.0, [0., 0., 0.]),
            patch([0., 0., 1.], [1., 0., 0.], [0., 1., 0.], lift, [0., 0., 1.]),
            patch([0., 0., 0.], [1., 0., 0.], [0., 0., 1.], 0.0, [0., 0., 0.]),
            patch([1., 0., 0.], [0., 1., 0.], [0., 0., 1.], 0.0, [0., 0., 0.]),
            patch([1., 1., 0.], [-1., 0., 0.], [0., 0., 1.], 0.0, [0., 0., 0.]),
            patch([0., 1., 0.], [0., -1., 0.], [0., 0., 1.], 0.0, [0., 0., 0.]),
        ];
        let mut ids = Vec::new();
        for f in faces {
            let v = t.call("nurbsSurface", f);
            assert_eq!(v["notes"].as_array().unwrap().is_empty(), ifc4, "{v}");
            ids.push(v["item"].as_u64().unwrap());
        }
        let top = t.measure(ids[1]);
        assert!(top["area"].as_f64().unwrap() > 1.0, "{schema}: {top}");
        let pillow = t.call("advancedBrep", json!({ "faces": ids }));
        let pillow = pillow["item"].as_u64().unwrap();
        t.volume("NURBS solid", pillow, 1.0 + lift / 9.0, 0.01);
        t.fails(
            "advancedBrep",
            json!({ "faces": &ids[..5] }),
            "do not enclose a volume",
        );
        solids.push(("IfcBuildingElementProxy", pillow));
        if ifc4 {
            solids.push(("IfcCovering", ids[1]));
        }

        // Transformations: scale 2, a quarter turn about Z, then a move.
        let moved = t.item(
            "transform",
            json!({ "item": bx, "scale": 2, "rotate": { "axis": [0, 0, 1], "angle": 90 }, "translate": [5, 0, 0] }),
        );
        let mm = t.volume("moved box", moved, 8.0, 1e-9);
        near(&mm["bounds"]["min"], [3.0, 0.0, 0.0], "moved box min");
        near(&mm["bounds"]["max"], [5.0, 4.0, 1.0], "moved box max");
        let moved_quarter = t.item(
            "transform",
            json!({ "item": quarter, "rotate": { "axis": [1, 0, 0], "angle": 90, "center": [0, 0, 0] }, "translate": [0, 0, 10] }),
        );
        let mq = t.volume("moved quarter disk", moved_quarter, PI / 2.0, 0.01);
        near(
            &mq["bounds"]["min"],
            [0.0, -2.0, 10.0],
            "moved quarter disk min",
        );
        let moved_pillow = t.item(
            "transform",
            json!({ "item": pillow, "scale": 0.5, "translate": [0, 0, -3] }),
        );
        t.volume(
            "moved NURBS solid",
            moved_pillow,
            (1.0 + lift / 9.0) / 8.0,
            0.01,
        );
        let moved_cube = t.item(
            "transform",
            json!({ "item": cube, "rotate": { "axis": [1, 1, 1], "angle": 45 } }),
        );
        t.volume("turned brep", moved_cube, 1.0, 1e-9);
        solids.extend([
            ("IfcBuildingElementProxy", moved),
            ("IfcBuildingElementProxy", moved_quarter),
        ]);
        solids.extend([
            ("IfcBuildingElementProxy", moved_pillow),
            ("IfcBuildingElementProxy", moved_cube),
        ]);

        // Booleans and clipping.
        let block = t.item("box", json!({ "size": [2, 2, 2] }));
        let drill = t.item(
            "cylinder",
            json!({ "radius": 0.5, "height": 3, "position": { "location": [1, 1, -0.5] } }),
        );
        let drilled = t.item(
            "boolean",
            json!({ "op": "difference", "first": block, "second": drill }),
        );
        t.volume("drilled block", drilled, 8.0 - PI * 0.25 * 2.0, 0.01);
        let other = t.item(
            "box",
            json!({ "size": [2, 2, 2], "position": { "location": [1, 0, 0] } }),
        );
        let union = t.item(
            "boolean",
            json!({ "op": "union", "first": block, "second": other }),
        );
        t.volume("union", union, 12.0, 1e-6);
        let both = t.item(
            "boolean",
            json!({ "op": "intersection", "first": block, "second": other }),
        );
        t.volume("intersection", both, 4.0, 1e-6);
        let nested = t.item(
            "boolean",
            json!({ "op": "difference", "first": union, "second": drill }),
        );
        t.volume("nested", nested, 12.0 - PI * 0.25 * 2.0, 0.01);
        let clipped = t.call(
            "clip",
            json!({ "item": block, "location": [0, 0, 1], "normal": [0, 0, 1] }),
        );
        let cm = t.volume(
            "clipped block",
            clipped["item"].as_u64().unwrap(),
            4.0,
            1e-6,
        );
        near(&cm["bounds"]["max"], [2.0, 2.0, 1.0], "clipped block max");
        let wall = t.item(
            "extrusion",
            json!({ "profile": { "rectangle": [4, 0.3], "center": [2, 0] }, "depth": 3 }),
        );
        let gable = t.call(
            "clip",
            json!({ "item": wall, "location": [0, 0, 2], "normal": [0.5, 0, 1] }),
        );
        let gable_item = gable["item"].as_u64().unwrap();
        assert_eq!(
            t.m.entity_name(gable_item).unwrap().to_ascii_uppercase(),
            "IFCBOOLEANCLIPPINGRESULT",
            "{schema}"
        );
        // Below z = 2 - x / 2 over x from 0 to 4: (2 + 0) / 2 * 4 * 0.3.
        t.volume("gable wall", gable_item, 1.2, 1e-6);
        let tess = t.item("tessellate", json!({ "item": drilled, "brep": true }));
        t.volume("tessellated", tess, 8.0 - PI * 0.25 * 2.0, 0.01);
        t.fails(
            "boolean",
            json!({ "op": "xor", "first": block, "second": drill }),
            "difference, union or intersection",
        );
        t.fails(
            "boolean",
            json!({ "op": "difference", "first": clipped["halfSpace"], "second": block }),
            "second operand",
        );
        solids.extend([
            ("IfcBuildingElementProxy", drilled),
            ("IfcBuildingElementProxy", union),
        ]);
        solids.extend([
            ("IfcBuildingElementProxy", both),
            ("IfcBuildingElementProxy", nested),
        ]);
        solids.extend([
            ("IfcSlab", clipped["item"].as_u64().unwrap()),
            ("IfcWall", gable_item),
        ]);
        solids.push(("IfcBuildingElementProxy", tess));

        // Mapped instances of one definition.
        let i1 = t.call(
            "instance",
            json!({ "items": [bx], "translate": [0, 10, 0] }),
        );
        let i2 = t.call(
            "instance",
            json!({ "map": i1["map"], "scale": 0.5, "rotate": { "angle": 30 } }),
        );
        let mi = t.volume("instance", i1["item"].as_u64().unwrap(), 1.0, 1e-9);
        near(&mi["bounds"]["min"], [0.0, 10.0, 0.0], "instance min");
        t.volume("scaled instance", i2["item"].as_u64().unwrap(), 0.125, 1e-9);
        solids.extend([
            ("IfcBuildingElementProxy", i1["item"].as_u64().unwrap()),
            ("IfcBuildingElementProxy", i2["item"].as_u64().unwrap()),
        ]);

        // Meshes back, and errors.
        let mesh = t.call("itemMesh", json!({ "item": bx }));
        assert_eq!(mesh["positions"].as_array().unwrap().len() % 3, 0);
        assert!(mesh["indices"].as_array().unwrap().len() >= 36);
        t.fails("measure", json!({ "item": 999_999 }), "does not exist");
        t.fails("transform", json!({ "item": bx, "scale": 0 }), "positive");

        // Every item in an element; the model valid, rules included.
        for (entity, item) in &solids {
            t.element(entity, &[*item]);
        }
        if let Some(dir) = std::env::var_os("IFCFORGE_WRITE_SHAPES") {
            let out = PathBuf::from(dir).join(format!("shapes-{schema}.ifc"));
            m.save(&out).unwrap();
            eprintln!("wrote {}", out.display());
        }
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
    }
}
