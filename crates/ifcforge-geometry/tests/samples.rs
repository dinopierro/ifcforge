// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The geometry engine on the buildingSMART samples (scripts/fetch-samples.sh)
//! with the published schemas (scripts/fetch-schemas.sh).

use std::path::PathBuf;

use ifcforge_geometry::{Coordinates, Curve, Engine, GeorefMethod, Options, Vec2, Vec3};
use ifcforge_model::{Model, OpenOptions, SchemaLibrary};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn required(var: &str) -> bool {
    std::env::var(var).is_ok_and(|v| v == "1")
}

fn print() -> bool {
    required("IFCFORGE_PRINT_GEOMETRY")
}

/// The sample files present (all of them when required).
fn samples() -> Vec<(String, PathBuf)> {
    let root = root();
    let list = std::fs::read_to_string(root.join("crates/ifcforge-step/samples.tsv")).unwrap();
    let mut out = Vec::new();
    for name in list
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split('\t').next())
    {
        let path = root.join("samples").join(name);
        if path.exists() {
            out.push((name.to_string(), path));
        } else {
            assert!(
                !required("IFCFORGE_REQUIRE_SAMPLES"),
                "{} is missing",
                path.display()
            );
        }
    }
    out
}

fn library() -> Option<SchemaLibrary> {
    let dir = root().join("schemas");
    if dir.join("IFC4_ADD2_TC1.exp").exists() {
        Some(SchemaLibrary::new(dir))
    } else {
        assert!(!required("IFCFORGE_REQUIRE_SCHEMAS"), "schemas are missing");
        None
    }
}

#[test]
fn placements_and_georeferencing() {
    let Some(mut lib) = library() else { return };
    let mut georeferenced = 0;
    for (name, path) in samples() {
        let model = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
        let engine = Engine::new(&model, Options::default());
        let loc = &engine.location;
        if print() {
            println!(
                "{name}: units {} m, {} rad",
                engine.units.length, engine.units.angle
            );
            println!("  {loc:?}");
        }
        if let Some(g) = &loc.georeference {
            georeferenced += 1;
            assert!(matches!(
                g.method,
                GeorefMethod::MapConversion | GeorefMethod::PropertySets
            ));
            assert!(g.to_map.is_some(), "{name}");
            let crs = g.crs.as_ref().expect("a CRS");
            assert!(!crs.name.is_empty(), "{name}");
        }
        // Every product placement resolves to a finite transformation, and
        // map coordinates are the project ones converted.
        let project = Engine::new(
            &model,
            Options {
                coordinates: Coordinates::Project,
                ..Options::default()
            },
        );
        for id in model.instances_of("IfcProduct", true).unwrap() {
            let p = project
                .product_placement(id)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(p.is_finite());
            let m = engine.product_placement(id).unwrap();
            if let Some(to_map) = loc.georeference.as_ref().and_then(|g| g.to_map) {
                let world_inv = loc.world.inverse().unwrap();
                let expected = to_map.then_after(&world_inv).point(p.t);
                assert!((expected - m.t).length() < 1e-6, "{name} #{id}");
            }
        }
    }
    if print() {
        println!("{georeferenced} georeferenced samples");
    }
}

#[test]
fn shapes_of_every_product() {
    let Some(mut lib) = library() else { return };
    let mut totals = (0usize, 0usize, 0usize);
    for (name, path) in samples() {
        let model = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
        let engine = Engine::new(&model, Options::default());
        let (mut shapes, mut tris, mut errors) = (0usize, 0usize, Vec::new());
        for id in model.instances_of("IfcProduct", true).unwrap() {
            let Some(shape) = engine
                .product_shape(id)
                .unwrap_or_else(|e| panic!("{name}: {e}"))
            else {
                continue;
            };
            shapes += 1;
            for p in &shape.pieces {
                tris += p.mesh.triangles.len();
                assert!(
                    p.mesh.positions.iter().all(|q| q.is_finite()),
                    "{name} #{id}"
                );
                let n = p.mesh.positions.len() as u32;
                assert!(
                    p.mesh.triangles.iter().flatten().all(|&i| i < n),
                    "{name} #{id}"
                );
            }
            errors.extend(shape.errors.iter().map(|e| e.to_string()));
        }
        if print() {
            println!(
                "{name}: {shapes} shapes, {tris} triangles, {} errors",
                errors.len()
            );
            for e in errors.iter().take(5) {
                println!("  {e}");
            }
        }
        totals.0 += shapes;
        totals.1 += tris;
        totals.2 += errors.len();
    }
    if print() {
        println!(
            "total: {} shapes, {} triangles, {} errors",
            totals.0, totals.1, totals.2
        );
    }
}

#[test]
fn opening_is_cut_from_the_wall() {
    let Some(mut lib) = library() else { return };
    let name = "4.0.2.1__ISO_Spec_-_ReferenceView_V1.2__wall-with-opening-and-window.ifc";
    let Some((_, path)) = samples().into_iter().find(|(n, _)| n == name) else {
        return;
    };
    let model = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
    let volume = |openings: bool| {
        let e = Engine::new(
            &model,
            Options {
                openings,
                ..Options::default()
            },
        );
        let wall = model.instances_of("IfcWall", true).unwrap()[0];
        let s = e.product_shape(wall).unwrap().unwrap();
        s.pieces.iter().map(|p| p.mesh.volume()).sum::<f64>()
    };
    let (full, cut) = (volume(false), volume(true));
    // The opening: let the file tell its size through the engine too.
    let e = Engine::new(&model, Options::default());
    let opening = model.instances_of("IfcOpeningElement", true).unwrap()[0];
    let o = e.product_shape(opening).unwrap().unwrap();
    let ov: f64 = o.pieces.iter().map(|p| p.mesh.volume()).sum();
    if print() {
        println!("wall {full} m³, opening {ov} m³, cut wall {cut} m³");
    }
    assert!((cut - (full - ov)).abs() < 1e-6);
    assert!(cut > 0.0);
}

/// tests/data/alignment.ifc: a line (100 m), a clothoid (60 m, A = √12000)
/// and a circular arc (R = 200 m, 50 m), with a constant 2 % gradient
/// from an elevation of 10 m.
#[test]
fn alignment_curves_and_linear_placement() {
    let Some(mut lib) = library() else { return };
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/alignment.ifc");
    let model = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
    let engine = Engine::new(&model, Options::default());
    let r = engine.reader();
    // The horizontal curve: continuous, and ends where the arc does.
    let horizontal = engine.curve(&r.inst(41).unwrap()).unwrap();
    let Curve::Sampled(frames) = &horizontal else {
        panic!("not sampled")
    };
    for w in frames.windows(2) {
        // Chords as long as the distance between them: no jumps.
        let chord = (w[1].1.t - w[0].1.t).length();
        assert!(
            chord <= w[1].0 - w[0].0 + 1e-9 && chord > (w[1].0 - w[0].0) * 0.999,
            "gap at {}",
            w[0].0
        );
        assert!(w[1].0 > w[0].0);
    }
    let (d_end, end) = frames.last().unwrap();
    assert!((d_end - 210.0).abs() < 1e-9);
    let (h, phi, rad) = (0.15f64, 50.0 / 200.0, 200.0);
    let p2 = Vec3 {
        x: 159.8651405519832,
        y: 2.9951820231331165,
        z: 0.0,
    };
    let centre = p2
        + Vec3 {
            x: -h.sin(),
            y: h.cos(),
            z: 0.0,
        } * rad;
    let expected = centre
        + Vec3 {
            x: (h + phi).sin(),
            y: -(h + phi).cos(),
            z: 0.0,
        } * rad;
    assert!(
        (end.t - expected).length() < 1e-6,
        "{:?} vs {expected:?}",
        end.t
    );
    // Linear placement at 180 m, 2 m to the left: towards the centre.
    let p = engine.product_placement(90).unwrap();
    let a = h + 20.0 / rad;
    let on_arc = centre
        + Vec3 {
            x: a.sin(),
            y: -a.cos(),
            z: 0.0,
        } * rad;
    let left = (centre - on_arc).normalized().unwrap();
    // Elevation by horizontal distance.
    let z = 10.0 + 180.0 * 0.02;
    let want = on_arc + left * 2.0 + Vec3 { x: 0.0, y: 0.0, z };
    assert!((p.t - want).length() < 1e-3, "{:?} vs {want:?}", p.t);
    // The placement follows the tangent.
    assert!(
        (p.x.xy().normalized().unwrap().dot(Vec2 {
            x: a.cos(),
            y: a.sin()
        }) - 1.0)
            .abs()
            < 1e-4
    );
    // A 2 × 1 section swept over 50 m.
    let beam = engine.product_shape(88).unwrap().unwrap();
    assert!(beam.errors.is_empty(), "{:?}", beam.errors);
    let v: f64 = beam.pieces.iter().map(|p| p.mesh.volume()).sum();
    assert!((v - 100.0).abs() < 0.05, "{v}");
}

/// tests/data/advanced-brep.ifc: a cylinder (r = 1 m, h = 2 m) bounded by
/// a cylindrical face with a seam and two planar faces.
#[test]
fn advanced_brep_cylinder() {
    let Some(mut lib) = library() else { return };
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/advanced-brep.ifc");
    let model = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
    let engine = Engine::new(&model, Options::default());
    let shape = engine.product_shape(83).unwrap().unwrap();
    assert!(shape.errors.is_empty(), "{:?}", shape.errors);
    let v: f64 = shape.pieces.iter().map(|p| p.mesh.volume()).sum();
    let a: f64 = shape.pieces.iter().map(|p| p.mesh.area()).sum();
    let pi = std::f64::consts::PI;
    assert!((v - 2.0 * pi).abs() < 0.01, "volume {v}");
    // The faces meet along their edges: the mesh is closed.
    let mut m = ifcforge_geometry::Mesh::default();
    for p in &shape.pieces {
        m.append(&p.mesh);
    }
    assert_eq!(m.open_edge_count(), 0);
    assert!((a - 6.0 * pi).abs() < 0.03, "area {a}");
}

/// Colours: an item's style first, then the product's material (the first
/// coloured material of a layer set), then its type's material; a material
/// no representation styles takes the one surface colour named as it.
#[test]
fn colours_from_materials_and_types() {
    let Some(mut lib) = library() else { return };
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/material-colours.ifc");
    let model = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
    let engine = Engine::new(&model, Options::default());
    let colour = |id| {
        let shape = engine.product_shape(id).unwrap().unwrap();
        assert!(shape.errors.is_empty(), "{:?}", shape.errors);
        shape.pieces[0].color.map(|c| [c.r, c.g, c.b, c.a])
    };
    assert_eq!(
        colour(100),
        Some([1.0, 0.0, 0.0, 1.0]),
        "layer set: the brick layer"
    );
    assert_eq!(colour(200), Some([0.0, 0.0, 1.0, 0.5]), "the type's glass");
    assert_eq!(
        colour(300),
        Some([0.0, 1.0, 0.0, 1.0]),
        "the item's own style"
    );
    assert_eq!(colour(400), None, "no colour anywhere");
    assert_eq!(
        colour(500),
        Some([0.5, 0.5, 0.5, 0.75]),
        "the surface style named as the material"
    );
    assert_eq!(colour(600), None, "two different styles of that name");
}

/// A sectioned spine (two 1 x 1 sections 2 m apart), a sectioned surface
/// (a 2 m line swept 10 m) and a polygonal swept disk whose corner is
/// rounded with a 1 m fillet.
#[test]
fn sections_and_fillets() {
    let Some(mut lib) = library() else { return };
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/sections.ifc");
    let model = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
    let engine = Engine::new(&model, Options::default());
    let mesh = |id| {
        let shape = engine.product_shape(id).unwrap().unwrap();
        assert!(shape.errors.is_empty(), "{:?}", shape.errors);
        let mut m = ifcforge_geometry::Mesh::default();
        for p in &shape.pieces {
            m.append(&p.mesh);
        }
        m
    };
    let spine = mesh(100).volume();
    assert!((spine - 2.0).abs() < 1e-9, "spine volume {spine}");
    let surface = mesh(200).area();
    assert!((surface - 20.0).abs() < 1e-9, "surface area {surface}");
    let disk = mesh(300);
    let axis = 9.0 + 9.0 + std::f64::consts::FRAC_PI_2;
    let expected = std::f64::consts::PI * 0.01 * axis;
    let v = disk.volume();
    assert!(
        (v - expected).abs() < 0.02 * expected,
        "disk volume {v}, expected {expected}"
    );
    // The corner is rounded: nothing comes within 0.2 m of (10, 0).
    let corner = disk
        .positions
        .iter()
        .map(|p| ((p.x - 10.0).powi(2) + p.y.powi(2)).sqrt())
        .fold(f64::INFINITY, f64::min);
    assert!(corner > 0.2, "corner distance {corner}");
}

/// tests/data/regressions.ifc: cases where comparing with other engines
/// found errors, checked against their exact volumes and areas.
#[test]
fn regressions_found_by_comparison() {
    let Some(mut lib) = library() else { return };
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/regressions.ifc");
    let model = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
    let engine = Engine::new(&model, Options::default());
    let mesh = |id| {
        let shape = engine.product_shape(id).unwrap().unwrap();
        assert!(shape.errors.is_empty(), "#{id}: {:?}", shape.errors);
        let mut m = ifcforge_geometry::Mesh::default();
        for p in &shape.pieces {
            m.append(&p.mesh);
        }
        m
    };
    let near = |what: &str, got: f64, want: f64, rel: f64| {
        assert!(
            (got - want).abs() <= rel * want.abs(),
            "{what}: {got}, expected {want}"
        );
    };
    let pi = std::f64::consts::PI;
    // An elliptic sector whose straight side runs against its line.
    let sector = mesh(100);
    near(
        "sector volume",
        sector.volume(),
        pi / 8.0 * 0.5 * 2.0,
        0.005,
    );
    near("sector area", sector.area(), 4.939_501_653, 0.005);
    // A placement missing from the file: meshed where the product's own
    // coordinates are, with the error.
    let unplaced = engine.product_shape(110).unwrap().unwrap();
    assert_eq!(unplaced.errors.len(), 1);
    assert!(
        unplaced.errors[0].message.contains("99999"),
        "{:?}",
        unplaced.errors
    );
    let mut m = ifcforge_geometry::Mesh::default();
    for p in &unplaced.pieces {
        m.append(&p.mesh);
    }
    near("unplaced volume", m.volume(), sector.volume(), 1e-9);
    // A bar on a composite curve whose segments repeat their joints.
    let bar = mesh(200);
    near(
        "bar volume",
        bar.volume(),
        pi * 0.0025 * (2.0 + 0.1 * pi),
        0.01,
    );
    // Bilinear B-spline sides facing inwards (SameSense false): the prism
    // is closed outwards, its quarter turn leaving 2/3 m³.
    let prism = mesh(300);
    near("prism volume", prism.volume(), 2.0 / 3.0, 0.005);
    // A door cut by two blocks that touch: no face left between them.
    let wall = mesh(400);
    near("wall volume", wall.volume(), 1.98, 1e-9);
    near("wall area", wall.area(), 23.44, 1e-9);
    // A wall's part is cut by the wall's opening.
    let part = mesh(501);
    near("part volume", part.volume(), 0.99, 1e-9);
    near("part area", part.area(), 21.62, 1e-9);
    // A clipping plane flush with the end face, tilted within the
    // tolerance: nothing is cut and the beam stays closed.
    let beam = mesh(800);
    near("flush clipping volume", beam.volume(), 0.2, 1e-9);
    // An outer bound crossing itself at a notch, with a hole: the hole is
    // cut (the notch's lobe left out).
    let slab = mesh(700);
    near("self-crossing face area", slab.area(), 86.5, 1e-9);
    // A face with a hole written as two faces on one plane (as Revit
    // does: one bounded by the hole, one by the outer boundary): a frame.
    let frame = mesh(990);
    near(
        "frame volume",
        frame.volume(),
        (1.04 * 1.35 - 0.88 * 1.19) * 0.035,
        1e-9,
    );
    near("frame area", frame.area(), 1.0258, 1e-9);
    assert_eq!(frame.open_edge_count(), 0);
    // An opening through a wall, tilted within the tolerance, so that its
    // faces meet the wall's faces only near the opening: cut through.
    let wall = mesh(991);
    near("tilted opening volume", wall.volume(), 10.791, 1e-5);
    near("tilted opening area", wall.area(), 82.44, 1e-5);
    assert_eq!(wall.open_edge_count(), 0);
    // A wall cut by 27 openings, some of them a rounding apart, whose
    // corners would drift apart cut after cut: closed.
    let cut = mesh(3000);
    assert_eq!(cut.open_edge_count(), 0);
    near("wall with openings volume", cut.volume(), 62.19202, 1e-4);
    // A cube cut by a closed shell folded flat: nothing is removed.
    let flat_cut = mesh(4000);
    assert_eq!(flat_cut.open_edge_count(), 0);
    near("cube cut flat volume", flat_cut.volume(), 1.0, 1e-9);
    near("cube cut flat area", flat_cut.area(), 6.0, 1e-9);
    // A slab with a hole of 64 sides and a round opening through it:
    // left as it is, without the slivers between the two.
    let slab = mesh(4180);
    assert_eq!(slab.open_edge_count(), 0);
    assert!(
        slab.triangles.len() < 400,
        "{} triangles",
        slab.triangles.len()
    );
    near(
        "slab with a matching opening volume",
        slab.volume(),
        0.193726903019,
        1e-9,
    );
    // A faceted brep whose top face is written 60 um off the others,
    // beyond what the model precision (10 um) closes: closed within the
    // tolerance of Boolean operations.
    let apart = mesh(4299);
    assert_eq!(apart.open_edge_count(), 0);
    // The faces joined, with no face added between them.
    near("faces apart area", apart.area(), 6.0, 1e-4);
    near("faces apart volume", apart.volume(), 1.0, 1e-4);
}

/// The shape of a product in a test file: its pieces, without errors.
fn pieces_of(engine: &Engine, id: u64) -> Vec<ifcforge_geometry::Piece> {
    let shape = engine.product_shape(id).unwrap().unwrap();
    assert!(shape.errors.is_empty(), "#{id}: {:?}", shape.errors);
    shape.pieces
}

fn joined(pieces: &[ifcforge_geometry::Piece]) -> ifcforge_geometry::Mesh {
    let mut m = ifcforge_geometry::Mesh::default();
    for p in pieces {
        m.append(&p.mesh);
    }
    m
}

fn near(what: &str, got: f64, want: f64, rel: f64) {
    assert!(
        (got - want).abs() <= rel * want.abs(),
        "{what}: {got}, expected {want}"
    );
}

/// tests/data/coverage.ifc: curves in the parameter space of surfaces,
/// surfaces bounded by curves, colours by face, and a surface cut by a
/// solid.
#[test]
fn surfaces_bounded_by_curves_and_coloured_faces() {
    let Some(mut lib) = library() else { return };
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/coverage.ifc");
    let model = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
    let engine = Engine::new(&model, Options::default());
    let pi = std::f64::consts::PI;
    let area = |id| joined(&pieces_of(&engine, id)).area();
    // A quarter cylinder bounded by a pcurve.
    near("pcurve-bounded cylinder", area(100), pi, 0.002);
    // A plane bounded by 2D curves, with a circular hole.
    near("curve-bounded plane", area(200), 4.0 - pi / 4.0, 0.002);
    // A sphere with an implicit outer boundary and a hole by a pcurve.
    near("sphere with a hole", area(300), 4.0 * pi - pi / 4.0, 0.003);
    // A cylindrical band bounded by surface curves.
    near("band", area(600), 4.0 * pi, 0.002);
    // Two colours over the faces of a cube, with the map's opacity.
    let cube = pieces_of(&engine, 400);
    assert_eq!(cube.len(), 2);
    for p in &cube {
        let c = p.color.expect("a colour");
        assert_eq!(c.a, 0.5);
        let want = if c.r == 1.0 { 2.0 } else { 4.0 };
        near("coloured faces", p.mesh.area(), want, 1e-12);
    }
    near("coloured cube", joined(&cube).volume(), 1.0, 1e-12);
    // An open surface less a block: the surface is trimmed, without caps.
    near("cut surface", area(500), 3.0, 1e-9);
    // A face with a subedge, and corners on a curve and on a surface.
    let square = joined(&pieces_of(&engine, 700));
    near("subedge square", square.area(), 1.0, 1e-12);
    let b = square.bounds();
    assert!((b.max.x - 1.0).abs() < 1e-12 && (b.max.y - 1.0).abs() < 1e-12);
    // Half spaces bounded by a cylinder and by a sphere.
    let vol = |id| joined(&pieces_of(&engine, id)).volume();
    near("cube less cylinder", vol(800), 8.0 - pi / 2.0, 0.002);
    near("ball", vol(900), pi / 6.0, 0.01);
}

/// tests/data/coverage-2x3.ifc: the IFC2x3 crane rail profiles and a
/// Bézier curve of two pieces.
#[test]
fn crane_rails_and_bezier_curves() {
    let Some(mut lib) = library() else { return };
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/coverage-2x3.ifc");
    let model = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
    let engine = Engine::new(&model, Options::default());
    let mesh = |id| joined(&pieces_of(&engine, id));
    near("rail A", mesh(100).volume(), 0.0075, 1e-9);
    near("rail F", mesh(200).volume(), 0.0065, 1e-9);
    // The pieces meet at (3, 0, 0) and reach y = 0.75 between them.
    let bar = mesh(300);
    near(
        "Bezier bar",
        bar.volume(),
        std::f64::consts::PI * 0.01 * 6.886_761,
        0.01,
    );
    let b = bar.bounds();
    near("Bezier top", b.max.y, 0.85, 0.002);
}

/// tests/data/textures.ifc: every way a texture reaches a mesh, and the
/// images.
#[test]
fn textures_and_their_coordinates() {
    let Some(mut lib) = library() else { return };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let model = Model::open(dir.join("textures.ifc"), &mut lib, OpenOptions::default()).unwrap();
    let options = Options {
        texture_dir: Some(dir.clone()),
        ..Options::default()
    };
    let engine = Engine::new(&model, options);
    let one = |id| {
        let p = pieces_of(&engine, id);
        assert_eq!(p.len(), 1, "#{id}");
        let p = p.into_iter().next().unwrap();
        assert_eq!(p.mesh.uv.len(), p.mesh.positions.len(), "#{id}");
        p
    };
    let uv_at = |p: &ifcforge_geometry::Piece, x: f64, y: f64, z: f64| {
        let k = p
            .mesh
            .positions
            .iter()
            .position(|q| {
                (q.x - x).abs() < 1e-9 && (q.y - y).abs() < 1e-9 && (q.z - z).abs() < 1e-9
            })
            .unwrap_or_else(|| panic!("no corner at {x} {y} {z}"));
        let q = p.mesh.uv[k];
        (q.x, q.y)
    };
    // A triangle texture map with a PNG blob.
    let quad = one(100);
    assert_eq!(quad.texture, Some(20));
    assert_eq!(uv_at(&quad, 2.0, 1.0, 0.0), (1.0, 1.0));
    assert_eq!(uv_at(&quad, 2.0, 0.0, 0.0), (1.0, 0.0));
    // A styled pixel texture projected on a wall, through a door cut.
    let wall = one(200);
    assert_eq!(wall.texture, Some(21));
    near("textured wall", wall.mesh.volume(), 1.98, 1e-9);
    let mut front = 0;
    for t in &wall.mesh.triangles {
        let [a, b, c] = t.map(|i| wall.mesh.positions[i as usize]);
        let n = (b - a).cross(c - a);
        if n.y < 0.0 && n.x.abs() < 1e-12 && n.z.abs() < 1e-12 {
            // The front faces -y: s along x, t up.
            front += 1;
            for &i in t {
                let (p, q) = (wall.mesh.positions[i as usize], wall.mesh.uv[i as usize]);
                assert!(
                    (q.x - p.x).abs() < 1e-9 && (q.y - p.z).abs() < 1e-9,
                    "{p:?} {q:?}"
                );
            }
        }
    }
    assert!(front > 0);
    // A polygonal texture map with an image file.
    let square = one(300);
    assert_eq!(square.texture, Some(22));
    assert_eq!(uv_at(&square, 1.0, 1.0, 5.0), (2.0, 2.0));
    // A face with an IfcTextureMap.
    let face = one(400);
    assert_eq!(face.texture, Some(20));
    assert_eq!(uv_at(&face, 3.0, 3.0, 10.0), (1.0, 1.0));
    // A generator (s = x, t = y) and a transform halving them.
    let block = one(500);
    assert_eq!(block.texture, Some(94));
    for (p, q) in block.mesh.positions.iter().zip(&block.mesh.uv) {
        assert!((q.x - p.x / 2.0).abs() < 1e-12 && (q.y - p.y / 2.0).abs() < 1e-12);
    }
    // The images: a blob, pixels written as PNG, and the image file.
    for id in [20, 21, 22, 94] {
        let t = engine.texture(id).expect("an image");
        assert_eq!(t.mime, "image/png");
        assert!(t.data.starts_with(b"\x89PNG"));
    }
    assert!(!engine.texture(21).unwrap().repeat_t);
    assert_eq!(
        engine.texture(22).unwrap().data,
        std::fs::read(dir.join("texture.png")).unwrap()
    );
}

/// GLB and OBJ of every sample: well-formed, and every index in range.
#[test]
fn exports_are_well_formed() {
    let Some(mut lib) = library() else { return };
    for (name, path) in samples() {
        let model = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
        let engine = Engine::new(&model, Options::default());
        let mut glb = Vec::new();
        let s = engine
            .write_glb(&mut glb, std::io::Cursor::new(Vec::new()), None)
            .unwrap();
        assert_eq!(&glb[0..4], b"glTF", "{name}");
        let total = u32::from_le_bytes(glb[8..12].try_into().unwrap()) as usize;
        assert_eq!(total, glb.len(), "{name}");
        let jlen = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        assert_eq!(&glb[16..20], b"JSON");
        let json: serde_json::Value = serde_json::from_slice(&glb[20..20 + jlen]).unwrap();
        if s.triangles > 0 {
            let bin = &glb[20 + jlen + 8..];
            let views = json["bufferViews"].as_array().unwrap();
            for a in json["accessors"].as_array().unwrap() {
                let v = &views[a["bufferView"].as_u64().unwrap() as usize];
                let (off, len) = (
                    v["byteOffset"].as_u64().unwrap() as usize,
                    v["byteLength"].as_u64().unwrap() as usize,
                );
                assert!(off + len <= bin.len());
                if a["type"] == "SCALAR" {
                    let count = json["accessors"].as_array().unwrap().len();
                    assert!(count > 0);
                    let idx: Vec<u32> = bin[off..off + len]
                        .chunks(4)
                        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
                        .collect();
                    assert_eq!(idx.len(), a["count"].as_u64().unwrap() as usize);
                }
            }
            assert!(
                json["nodes"].as_array().unwrap().len() <= s.products + s.texts + s.lights + 1,
                "{name}"
            );
        }
        let mut obj = Vec::new();
        let o = engine.write_obj(&mut obj, Some("model.mtl"), None).unwrap();
        assert_eq!(o.triangles, s.triangles);
        let text = String::from_utf8(obj).unwrap();
        let v = text.lines().filter(|l| l.starts_with("v ")).count();
        for l in text.lines().filter(|l| l.starts_with("f ")) {
            assert!(
                l.split(' ')
                    .skip(1)
                    .all(|i| i.parse::<usize>().is_ok_and(|i| i >= 1 && i <= v))
            );
        }
        if print() {
            println!(
                "{name}: GLB {} bytes, OBJ {} bytes, {} triangles",
                glb.len(),
                text.len(),
                s.triangles
            );
        }
    }
}

/// tests/data/drawing.ifc (IFC4, millimetres) and drawing-2x3.ifc: lines,
/// fill areas with their hatching and tiles, texts, symbols, dimensions,
/// grids and light sources.
#[test]
fn drawings_of_both_schemas() {
    use ifcforge_geometry::{LightKind, Shape, TextPath};
    let Some(mut lib) = library() else { return };
    let close = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let length = |p: &[Vec3]| p.windows(2).map(|w| (w[1] - w[0]).length()).sum::<f64>();
    let rgb = |c: Option<ifcforge_geometry::Color>| c.map(|c| (c.r, c.g, c.b));
    for (file, two) in [("drawing.ifc", false), ("drawing-2x3.ifc", true)] {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(file);
        let model = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
        let engine = Engine::new(&model, Options::default());
        let shape = |id: u64| -> Shape { engine.product_shape(id).unwrap().unwrap() };
        let (annotation, grid, light) = if two {
            (201, 316, 422)
        } else {
            (106, 319, 422)
        };
        let a = shape(annotation);
        assert!(a.errors.is_empty(), "{file}: {:?}", a.errors);
        let lines_of = |item: u64| a.lines.iter().filter(move |l| l.item == item);
        // The red line.
        let red: Vec<_> = lines_of(22).collect();
        assert_eq!(red.len(), 1, "{file}");
        assert!(close(length(&red[0].points), 4.0) && rgb(red[0].color) == Some((1.0, 0.0, 0.0)));
        // The fill area: yellow, 2 x 2 less a 1 x 1 hole; blue hatch lines
        // every 0.25 m (cut by the hole), cyan ones every 0.5 m.
        let fill: Vec<_> = a.pieces.iter().filter(|p| p.item == 40).collect();
        assert_eq!(fill.len(), 1, "{file}");
        assert!(
            close(fill[0].mesh.area(), 3.0),
            "{file}: {}",
            fill[0].mesh.area()
        );
        assert_eq!(rgb(fill[0].color), Some((1.0, 1.0, 0.0)));
        let total = |c: (f32, f32, f32)| {
            let l: Vec<_> = lines_of(40).filter(|l| rgb(l.color) == Some(c)).collect();
            (l.len(), l.iter().map(|l| length(&l.points)).sum::<f64>())
        };
        let (n, len) = total((0.0, 0.0, 1.0));
        assert!(n == 12 && close(len, 12.0), "{file}: blue {n} {len}");
        let (n, len) = total((0.0, 1.0, 1.0));
        assert!(n == 6 && close(len, 6.0), "{file}: cyan {n} {len}");
        // The boundary, drawn with the curve style of the IFC4 fill area.
        let (n, len) = total((0.0, 0.0, 0.0));
        assert_eq!(
            (n, close(len, 12.0)),
            if two { (0, false) } else { (2, true) },
            "{file}"
        );
        // Tiles: crosses of 0.2 m every 0.5 m over (3, 1)-(5, 3), clipped:
        // 64 half-diagonals.
        let tiles: Vec<_> = lines_of(65).collect();
        let len: f64 = tiles.iter().map(|l| length(&l.points)).sum();
        assert!(close(len, 64.0 * 0.02f64.sqrt()), "{file}: tiles {len}");
        assert!(tiles.iter().all(|l| rgb(l.color) == Some((0.0, 1.0, 0.0))));
        assert!(
            tiles
                .iter()
                .flat_map(|l| &l.points)
                .all(|p| (3.0 - 1e-9..=5.0 + 1e-9).contains(&p.x)
                    && (1.0 - 1e-9..=3.0 + 1e-9).contains(&p.y))
        );
        // Texts.
        let text = |s: &str| {
            a.texts
                .iter()
                .find(|t| t.literal == s)
                .unwrap_or_else(|| panic!("{file}: {s}"))
        };
        let room = text("Room 1");
        assert!(close(room.size.unwrap(), 0.3) && room.font.as_deref() == Some("Arial"));
        assert_eq!(rgb(room.color), Some((0.0, 1.0, 0.0)));
        assert!(
            (room.placement.t
                - Vec3 {
                    x: 0.0,
                    y: 4.0,
                    z: 0.0
                })
            .length()
                < 1e-9
        );
        assert_eq!(room.extent.is_some(), two);
        let note = text("Note");
        assert_eq!(note.path, TextPath::Up);
        assert!(close(note.extent.unwrap()[0], 1.0) && close(note.extent.unwrap()[1], 0.2));
        assert_eq!(note.alignment.as_deref(), Some("center"));
        // The planar box, as a rectangle.
        let (bx, perimeter) = if two { (103, 2.4) } else { (102, 1.2) };
        let b: Vec<_> = lines_of(bx).collect();
        assert!(
            b.len() == 1 && close(length(&b[0].points), perimeter),
            "{file}: box"
        );
        if two {
            // The plus marker, the red annotation surface, the dimension
            // with its arrows and value, the diameter glyph, the slash.
            assert_eq!(lines_of(113).count(), 2);
            let surface: Vec<_> = a.pieces.iter().filter(|p| p.item == 128).collect();
            assert!(surface.len() == 1 && close(surface[0].mesh.area(), 1.0));
            assert_eq!(rgb(surface[0].color), Some((1.0, 0.0, 0.0)));
            for arrow in [146, 150] {
                assert!(a.pieces.iter().any(|p| p.item == arrow), "arrow {arrow}");
                assert_eq!(lines_of(arrow).count(), 1);
            }
            assert!(close(length(&lines_of(142).next().unwrap().points), 4.0));
            text("4.00");
            text("S");
            assert!(close(text("⌀").size.unwrap(), 0.2));
            assert_eq!(lines_of(193).count(), 1);
            assert_eq!(lines_of(189).count(), 1);
        }
        // The grid: its axes and their tags at their starts.
        let g = shape(grid);
        assert_eq!(g.lines.len(), 4, "{file}");
        let mut tags: Vec<_> = g.texts.iter().map(|t| t.literal.as_str()).collect();
        tags.sort_unstable();
        assert_eq!(tags, ["1", "2", "A", "B"]);
        let tag_a = g.texts.iter().find(|t| t.literal == "A").unwrap();
        assert!(
            (tag_a.placement.t
                - Vec3 {
                    x: 0.0,
                    y: 10.0,
                    z: 0.0
                })
            .length()
                < 1e-9
        );
        // The light fitting: its body and five sources, in metres.
        let l = shape(light);
        assert!(!l.pieces.is_empty());
        let kinds: Vec<_> = l.lights.iter().map(|x| x.kind).collect();
        assert_eq!(
            kinds,
            [
                LightKind::Ambient,
                LightKind::Directional,
                LightKind::Positional,
                LightKind::Spot,
                LightKind::Goniometric
            ]
        );
        let bulb = &l.lights[2];
        assert!(
            (bulb.position
                - Vec3 {
                    x: 1.0,
                    y: 1.0,
                    z: 2.5
                })
            .length()
                < 1e-9
        );
        assert!(close(bulb.radius.unwrap(), 5.0) && bulb.attenuation == [1.0, 0.0, 0.0]);
        let spot = &l.lights[3];
        assert!(
            close(spot.spread_angle.unwrap(), 0.5) && close(spot.beam_width_angle.unwrap(), 0.25)
        );
        assert!(
            (spot.direction
                - Vec3 {
                    x: 0.0,
                    y: 0.0,
                    z: -1.0
                })
            .length()
                < 1e-9
        );
        let led = &l.lights[4];
        assert!(
            close(led.luminous_flux.unwrap(), 1000.0)
                && close(led.colour_temperature.unwrap(), 3000.0)
        );
        assert!(
            (led.position
                - Vec3 {
                    x: 3.0,
                    y: 3.0,
                    z: 2.5
                })
            .length()
                < 1e-9
        );
        assert_eq!(rgb(Some(led.color)), Some((1.0, 0.9, 0.8)));
        if !two {
            // A plan symbol of a product with a body is not drawn; the axis
            // of a product without one is.
            assert!(shape(506).lines.is_empty());
            let axis = shape(602);
            assert!(axis.lines.len() == 1 && close(length(&axis.lines[0].points), 4.0));
        }
        // Exports: lines as line primitives, texts as nodes, lights.
        let mut glb = Vec::new();
        let s = engine
            .write_glb(&mut glb, std::io::Cursor::new(Vec::new()), None)
            .unwrap();
        let jlen = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let json: serde_json::Value = serde_json::from_slice(&glb[20..20 + jlen]).unwrap();
        let nodes = json["nodes"].as_array().unwrap();
        assert_eq!(
            nodes
                .iter()
                .filter(|n| n["extras"]["text"].is_string())
                .count(),
            s.texts
        );
        assert_eq!(
            nodes
                .iter()
                .filter(|n| n["extras"]["light"].is_string())
                .count(),
            5
        );
        assert_eq!(
            json["extensions"]["KHR_lights_punctual"]["lights"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        let used = json["extensionsUsed"].as_array().unwrap();
        assert!(
            used.iter().any(|u| u == "KHR_materials_unlit")
                && used.iter().any(|u| u == "KHR_lights_punctual")
        );
        let line_prims = json["meshes"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["primitives"].as_array().unwrap())
            .filter(|p| p["mode"] == 1)
            .count();
        assert!(line_prims > 0);
        for n in nodes {
            for c in n["children"].as_array().into_iter().flatten() {
                assert!((c.as_u64().unwrap() as usize) < nodes.len());
            }
        }
        let mut obj = Vec::new();
        let o = engine.write_obj(&mut obj, None, None).unwrap();
        let text = String::from_utf8(obj).unwrap();
        assert_eq!(
            text.lines().filter(|l| l.starts_with("l ")).count(),
            o.lines
        );
        let mut stream = Vec::new();
        let st = engine.write_stream(&mut stream, None).unwrap();
        assert!(
            st.lines == o.lines && st.texts == s.texts && st.lights == 5 && stream.len() % 4 == 0
        );
        // Without drawings: the annotation is not a shape, the fitting has
        // no lights.
        let plain = Engine::new(
            &model,
            Options {
                drawings: false,
                ..Options::default()
            },
        );
        assert!(plain.product_shape(annotation).unwrap().is_none());
        assert!(
            plain
                .product_shape(light)
                .unwrap()
                .unwrap()
                .lights
                .is_empty()
        );
    }
}

/// tests/data/entities.ifc and entities-2x3.ifc: one product for each
/// geometry entity the engine handles that no other test file holds. The
/// name of each product is the entity it shows; its description the
/// volume or area it must have (`volume=`, `area=`), the relative
/// tolerance (`tol=`), the lowest corner of its placed shape (`min=`),
/// and `open` for a surface.
#[test]
fn every_geometry_entity_meshes_to_its_size() {
    let Some(mut lib) = library() else { return };
    let mut failures = Vec::new();
    let mut checked = 0;
    for file in ["entities.ifc", "entities-2x3.ifc"] {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        let model = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
        let engine = Engine::new(&model, Options::default());
        for line in text.lines() {
            let Some((id, rest)) = line.split_once("=IFCBUILDINGELEMENTPROXY(") else {
                continue;
            };
            let id: u64 = id.trim_start_matches('#').parse().unwrap();
            let quoted: Vec<&str> = rest.split('\'').skip(1).step_by(2).collect();
            let (name, expect) = (quoted[1], quoted[2]);
            checked += 1;
            let shape = match engine.product_shape(id) {
                Ok(Some(s)) => s,
                other => {
                    failures.push(format!("{name}: no shape ({other:?})"));
                    continue;
                }
            };
            if !shape.errors.is_empty() {
                failures.push(format!("{name}: {:?}", shape.errors));
                continue;
            }
            let m = joined(&shape.pieces);
            let mut tol = 1e-9;
            let mut closed = true;
            for kv in expect.split(';') {
                match kv.split_once('=') {
                    Some(("tol", v)) => tol = v.parse().unwrap(),
                    None if kv == "open" => closed = false,
                    _ => {}
                }
            }
            for kv in expect.split(';') {
                let Some((k, v)) = kv.split_once('=') else {
                    continue;
                };
                let got = match k {
                    "volume" => m.volume(),
                    "area" => m.area(),
                    "min" => {
                        let want: Vec<f64> = v.split(',').map(|c| c.parse().unwrap()).collect();
                        let mut lo = [f64::INFINITY; 3];
                        for p in &m.positions {
                            let q = shape.placement.point(*p);
                            lo = [lo[0].min(q.x), lo[1].min(q.y), lo[2].min(q.z)];
                        }
                        if (0..3).any(|i| (lo[i] - want[i]).abs() > 1e-9) {
                            failures
                                .push(format!("{name}: lowest corner {lo:?}, expected {want:?}"));
                        }
                        continue;
                    }
                    _ => continue,
                };
                let want: f64 = v.parse().unwrap();
                if (got - want).abs() > tol * want.abs() {
                    failures.push(format!("{name}: {k} {got}, expected {want} within {tol}"));
                }
            }
            if closed && m.open_edge_count() > 0 {
                failures.push(format!("{name}: {} open edges", m.open_edge_count()));
            }
        }
    }
    assert!(checked > 60, "{checked} products");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The geometry section of the check report on `tests/data/quality.ifc`:
/// one product for each kind of finding.
#[test]
fn quality_lists_each_kind_of_finding() {
    let Some(mut lib) = library() else { return };
    let path = root().join("crates/ifcforge-geometry/tests/data/quality.ifc");
    let model = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
    let engine = Engine::new(&model, Options::default());
    let mut calls = 0;
    let g = engine.quality(100, &mut |_, _| calls += 1);
    assert!(calls > 0);
    assert_eq!(
        (g.products, g.with_body, g.converted, g.failed),
        (6, 6, 5, 1)
    );
    let found: Vec<(&str, &str, u64)> = g
        .issues
        .iter()
        .map(|i| (i.name.as_str(), i.kind.as_str(), i.count))
        .collect();
    assert_eq!(
        found,
        [
            ("Duplicated face", "duplicate-faces-dropped", 1),
            ("Missing face", "holes-filled", 1),
            ("Gap", "gaps-closed", 1),
            ("Open", "open-mesh", 6),
            ("Cut away", "cut-away", 1),
            ("Not converted", "not-converted", 1),
        ]
    );
    assert_eq!(g.findings, 6);
    assert_eq!(g.status, ifcforge_check::Status::Failed);
    let severity = |k: &str| {
        g.totals
            .iter()
            .find(|t| t.kind == k)
            .unwrap()
            .severity
            .clone()
    };
    assert_eq!(severity("not-converted"), "error");
    assert_eq!(severity("open-mesh"), "warning");
    assert_eq!(severity("cut-away"), "warning");
    assert_eq!(severity("gaps-closed"), "repair");
    // At most the items asked for are listed; all are counted.
    let g = engine.quality(2, &mut |_, _| {});
    assert_eq!((g.issues.len(), g.findings), (2, 6));
}
