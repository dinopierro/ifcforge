// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Federation by shape (scripts/fetch-samples.sh, scripts/fetch-schemas.sh):
//! the same building written by another program, where every GlobalId and
//! every element name differs, is recognised element by element from its
//! geometry: the same class, bounds and volume.

use std::collections::HashSet;
use std::path::PathBuf;

use ifcforge_geometry::{Coordinates, Engine, Options, federation_shapes};
use ifcforge_model::federate::{ElementMerge, FederateOptions, SpatialMerge, federate};
use ifcforge_model::{Model, OpenOptions, SchemaLibrary, Value};

const ARC: &str = "4.0.2.1__Simple-Scene__Building-Architecture.ifc";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn setup() -> Option<SchemaLibrary> {
    let required = |v: &str| std::env::var(v).is_ok_and(|v| v == "1");
    let dir = root().join("schemas");
    if !dir.join("IFC4_ADD2_TC1.exp").exists() {
        assert!(!required("IFCFORGE_REQUIRE_SCHEMAS"), "schemas are missing");
        return None;
    }
    if !root().join("samples").join(ARC).exists() {
        assert!(!required("IFCFORGE_REQUIRE_SAMPLES"), "samples are missing");
        return None;
    }
    Some(SchemaLibrary::new(dir))
}

/// The model with every GlobalId changed, and the name of every element
/// (`elements`) prefixed.
fn other_program(text: &str, elements: &HashSet<u64>) -> String {
    let mut out = String::with_capacity(text.len() + 4096);
    for line in text.lines() {
        let mut line = line.to_string();
        if let Some(i) = line.find("('")
            && line.len() > i + 24
            && line.as_bytes()[i + 24] == b'\''
        {
            let mut g: Vec<u8> = line[i + 2..i + 24].bytes().collect();
            g[21] = if g[21] == b'A' { b'B' } else { b'A' };
            line = format!(
                "{}{}{}",
                &line[..i + 2],
                String::from_utf8(g).unwrap(),
                &line[i + 24..]
            );
            let id = line[1..]
                .split('=')
                .next()
                .and_then(|n| n.trim().parse::<u64>().ok());
            if id.is_some_and(|id| elements.contains(&id))
                && let Some(j) = line[i + 25..].find(",'")
            {
                line.insert_str(i + 25 + j + 2, "copy ");
            }
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// The elements of a model that have geometry.
fn shaped(m: &Model) -> usize {
    let engine = Engine::new(
        m,
        Options {
            coordinates: Coordinates::Project,
            openings: false,
            ..Options::default()
        },
    );
    m.instances_of("IfcElement", true)
        .unwrap()
        .into_iter()
        .filter(|&e| {
            engine
                .product_shape(e)
                .ok()
                .flatten()
                .is_some_and(|s| !s.pieces.is_empty())
        })
        .count()
}

#[test]
fn the_same_elements_by_shape() {
    let Some(mut lib) = setup() else { return };
    let text = std::fs::read_to_string(root().join("samples").join(ARC)).unwrap();
    let a = Model::open_source(
        Box::new(text.clone().into_bytes()),
        &mut lib,
        OpenOptions::default(),
    )
    .unwrap();
    let elements: HashSet<u64> = a
        .instances_of("IfcElement", true)
        .unwrap()
        .into_iter()
        .collect();
    let other = other_program(&text, &elements);
    assert!(other.contains("'copy "));
    let b = Model::open_source(
        Box::new(other.into_bytes()),
        &mut lib,
        OpenOptions::default(),
    )
    .unwrap();
    let total = a.instances_of("IfcElement", true).unwrap().len();
    let with_shape = shaped(&a);
    assert!(with_shape > 0);

    let run = |lib: &mut SchemaLibrary, elements| {
        let options = FederateOptions {
            spatial: SpatialMerge::Name,
            elements,
            shapes: Some(federation_shapes()),
            ..FederateOptions::default()
        };
        let mut provide = |id: &str| lib.by_id(id);
        federate(&[&a, &b], &mut provide, &options).unwrap()
    };
    // By name and place: the names differ, nothing is merged.
    let (m, report) = run(&mut lib, ElementMerge::Position);
    assert_eq!(report.files[1].elements_merged, 0, "{}", report.to_json());
    assert_eq!(m.instances_of("IfcElement", true).unwrap().len(), 2 * total);
    // By shape: every element with geometry is the same.
    let (m, report) = run(&mut lib, ElementMerge::Shape);
    println!("{}", report.to_json());
    assert_eq!(report.files[1].elements_merged as usize, with_shape);
    assert_eq!(
        m.instances_of("IfcElement", true).unwrap().len(),
        2 * total - with_shape
    );
    // Every GlobalId once, and the merged elements keep the base's names.
    let roots = m.instances_of("IfcRoot", true).unwrap();
    let unique: HashSet<String> = roots
        .iter()
        .filter_map(|&i| match m.get(i, "GlobalId") {
            Ok(Value::String(s)) => Some(s),
            _ => None,
        })
        .collect();
    assert_eq!(roots.len(), unique.len());
    let copies = m
        .instances_of("IfcElement", true)
        .unwrap()
        .into_iter()
        .filter(|&e| matches!(m.get(e, "Name"), Ok(Value::String(s)) if s.starts_with("copy ")))
        .count();
    assert_eq!(copies, total - with_shape);
    // The shapes of the result are those of the base.
    assert_eq!(
        shaped(&m),
        with_shape + (total - with_shape).min(shaped(&b) - with_shape)
    );
}

/// The bounds of every element with geometry of `m` whose id is in
/// `range`, in project coordinates.
fn bounds(m: &Model, range: std::ops::Range<u64>) -> Vec<[f64; 6]> {
    let shapes = federation_shapes();
    let mut size = shapes(m);
    let mut out: Vec<[f64; 6]> = m
        .instances_of("IfcElement", true)
        .unwrap()
        .into_iter()
        .filter(|e| range.contains(e))
        .filter_map(&mut size)
        .map(|z| [z.lo[0], z.lo[1], z.lo[2], z.hi[0], z.hi[1], z.hi[2]])
        .collect();
    out.sort_by(|a, b| a.partial_cmp(b).unwrap());
    out
}

#[test]
fn merged_storeys_at_another_place_keep_what_they_place() {
    let Some(mut lib) = setup() else { return };
    let text = std::fs::read_to_string(root().join("samples").join(ARC)).unwrap();
    let a = Model::open_source(
        Box::new(text.clone().into_bytes()),
        &mut lib,
        OpenOptions::default(),
    )
    .unwrap();
    // The same building with its site 7 m further east, and other
    // GlobalIds for every element.
    let site = a.instances_of("IfcSite", true).unwrap()[0];
    let Ok(Value::Ref(placement)) = a.get(site, "ObjectPlacement") else {
        panic!("a site with no placement")
    };
    let elements: HashSet<u64> = a
        .instances_of("IfcElement", true)
        .unwrap()
        .into_iter()
        .collect();
    let mut moved = String::new();
    for line in other_program(&text, &elements).lines() {
        if line.starts_with(&format!("#{placement}=")) {
            let (head, _) = line.rsplit_once(",#").unwrap();
            moved.push_str(&format!("{head},#999901);\n"));
            moved.push_str("#999901=IFCAXIS2PLACEMENT3D(#999902,$,$);\n");
            moved.push_str("#999902=IFCCARTESIANPOINT((7000.,0.,0.));\n");
        } else {
            moved.push_str(line);
            moved.push('\n');
        }
    }
    // Spatial elements have other GlobalIds too: merged by name.
    let b = Model::open_source(
        Box::new(moved.into_bytes()),
        &mut lib,
        OpenOptions::default(),
    )
    .unwrap();
    let options = FederateOptions {
        spatial: SpatialMerge::Name,
        elements: ElementMerge::Keep,
        ..FederateOptions::default()
    };
    let mut provide = |id: &str| lib.by_id(id);
    let (m, report) = federate(&[&a, &b], &mut provide, &options).unwrap();
    assert!(report.files[1].spatial_merged > 0, "{}", report.to_json());
    assert!(
        report.warnings.iter().any(|w| w.contains("another place")),
        "{:?}",
        report.warnings
    );
    let offset = report.files[1].id_offset;
    let in_b = bounds(&b, 0..u64::MAX);
    let in_m = bounds(&m, offset + 1..u64::MAX);
    assert_eq!(in_b.len(), in_m.len());
    assert!(!in_b.is_empty());
    for (x, y) in in_b.iter().zip(&in_m) {
        assert!(
            x.iter().zip(y).all(|(p, q)| (p - q).abs() < 1e-6),
            "{x:?} became {y:?}"
        );
    }
    // And they are 7 m from the base's.
    let in_a = bounds(&a, 0..u64::MAX);
    assert!((in_b[0][0] - in_a[0][0] - 7.0).abs() < 1e-6 || in_b != in_a);
}

/// Every product with geometry of `m`, by `GlobalId`: its bounds in map
/// coordinates (metres).
fn map_bounds(m: &Model) -> std::collections::HashMap<String, [f64; 6]> {
    let engine = Engine::new(
        m,
        Options {
            coordinates: Coordinates::Map,
            openings: false,
            ..Options::default()
        },
    );
    let mut out = std::collections::HashMap::new();
    for p in engine.products() {
        let Ok(Some(shape)) = engine.product_shape(p) else {
            continue;
        };
        let mut b = [f64::MAX, f64::MAX, f64::MAX, f64::MIN, f64::MIN, f64::MIN];
        for piece in &shape.pieces {
            for v in &piece.mesh.positions {
                let q = shape.placement.point(*v);
                for (i, x) in [q.x, q.y, q.z].into_iter().enumerate() {
                    b[i] = b[i].min(x);
                    b[i + 3] = b[i + 3].max(x);
                }
            }
        }
        if b[0] <= b[3]
            && let Ok(Value::String(g)) = m.get(p, "GlobalId")
        {
            out.insert(g, b);
        }
    }
    out
}

#[test]
fn models_georeferenced_otherwise_stay_in_place() {
    let Some(mut lib) = setup() else { return };
    // The buildings of the scene are rotated by 30° on the map and have
    // another origin than the infrastructure.
    let names = [
        "4.3.2.0__Simple-Scene__Building-Architecture.ifc",
        "4.3.2.0__Simple-Scene__Infra-Road.ifc",
        "4.3.2.0__Simple-Scene__Infra-Bridge.ifc",
        "4.3.2.0__Simple-Scene__Building-Landscaping.ifc",
        "4.3.2.0__Simple-Scene__Building-Hvac.ifc",
        "4.3.2.0__Simple-Scene__Building-Structural.ifc",
        "4.3.2.0__Simple-Scene__Infra-Electrical.ifc",
        "4.3.2.0__Simple-Scene__Infra-Landscaping.ifc",
        "4.3.2.0__Simple-Scene__Infra-Plumbing.ifc",
        "4.3.2.0__Simple-Scene__Infra-Rail.ifc",
    ];
    let models: Vec<Model> = names
        .iter()
        .map(|n| {
            Model::open(
                root().join("samples").join(n),
                &mut lib,
                OpenOptions::default(),
            )
            .unwrap()
        })
        .collect();
    let refs: Vec<&Model> = models.iter().collect();
    // Spatial elements merged by name (one site for the scene), elements
    // by shape: what is merged must be where each file puts it.
    let options = FederateOptions {
        spatial: SpatialMerge::Name,
        elements: ElementMerge::Shape,
        shapes: Some(federation_shapes()),
        ..FederateOptions::default()
    };
    let mut provide = |id: &str| lib.by_id(id);
    let (m, report) = federate(&refs, &mut provide, &options).unwrap();
    assert!(m.validate_with(true, None).unwrap().is_valid());
    assert!(report.files[1].georeferenced && report.files[2].georeferenced);
    assert!(!report.files[3].georeferenced);
    let after = map_bounds(&m);
    let mut compared = 0;
    for (k, model) in models.iter().enumerate() {
        for (g, b) in map_bounds(model) {
            let Some(a) = after.get(&g) else { continue };
            let d = a
                .iter()
                .zip(&b)
                .map(|(x, y)| (x - y).abs())
                .fold(0.0, f64::max);
            assert!(d < 0.01, "{}: {g} moved by {d} m", names[k]);
            compared += 1;
        }
    }
    assert!(compared > 200, "{compared}");
}
