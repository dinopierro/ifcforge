// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Prints the volume of every product of a file, with and without its
//! openings: `cargo run --example volumes -- <file.ifc> [schemas dir]`.

use ifcforge_geometry::{Engine, Options};
use ifcforge_model::{Model, OpenOptions, SchemaLibrary};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else {
        eprintln!("usage: volumes <file.ifc> [schemas dir]");
        std::process::exit(3);
    };
    let mut lib = SchemaLibrary::new(args.get(1).map_or("schemas", String::as_str));
    let model = Model::open(path, &mut lib, OpenOptions::default()).unwrap_or_else(|e| {
        eprintln!("{path}: {e}");
        std::process::exit(2);
    });
    let cut = Engine::new(&model, Options::default());
    let whole = Engine::new(
        &model,
        Options {
            openings: false,
            ..Options::default()
        },
    );
    for id in cut.products() {
        let (Ok(Some(a)), Ok(Some(b))) = (whole.product_shape(id), cut.product_shape(id)) else {
            continue;
        };
        let v =
            |s: &ifcforge_geometry::Shape| s.pieces.iter().map(|p| p.mesh.volume()).sum::<f64>();
        let t = |s: &ifcforge_geometry::Shape| {
            s.pieces
                .iter()
                .map(|p| p.mesh.triangles.len())
                .sum::<usize>()
        };
        let name = cut.reader().name_of(&cut.reader().inst(id).unwrap());
        println!(
            "#{id:<6} {name:<28} {:>10.4} m³ {:>10.4} m³ cut  {:>6} tris {}",
            v(&a),
            v(&b),
            t(&b),
            if b.errors.is_empty() {
                String::new()
            } else {
                format!("{:?}", b.errors)
            }
        );
    }
}
