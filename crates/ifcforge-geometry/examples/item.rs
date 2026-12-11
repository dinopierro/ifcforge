// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Prints the volume, area, bounds and triangles of representation items,
//! for debugging: `cargo run --example item -- <file.ifc> <schemas> <id>...`.

use ifcforge_geometry::{Engine, Options};
use ifcforge_model::{Model, OpenOptions, SchemaLibrary};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        eprintln!("usage: item <file.ifc> <schemas dir> <id>...");
        std::process::exit(3);
    }
    let mut lib = SchemaLibrary::new(&args[1]);
    let model = Model::open(&args[0], &mut lib, OpenOptions::default()).unwrap_or_else(|e| {
        eprintln!("{}: {e}", args[0]);
        std::process::exit(2);
    });
    let engine = Engine::new(
        &model,
        Options {
            coordinates: ifcforge_geometry::Coordinates::Project,
            ..Options::default()
        },
    );
    for id in &args[2..] {
        let Ok(id) = id.trim_start_matches('#').parse::<u64>() else {
            continue;
        };
        let inst = match engine.reader().inst(id) {
            Ok(i) => i,
            Err(e) => {
                println!("#{id}: {}", e.message);
                continue;
            }
        };
        if std::env::var_os("PLACEMENT").is_some()
            && let Ok(t) = engine.product_placement(id)
        {
            println!(
                "#{id} placement x {:?} y {:?} z {:?} t {:?}",
                t.x, t.y, t.z, t.t
            );
            continue;
        }
        let solid = if std::env::var_os("PRODUCT").is_some() {
            match engine.product_shape(id) {
                Ok(Some(s)) => {
                    let mut m = ifcforge_geometry::mesh::Mesh::default();
                    for p in &s.pieces {
                        m.append(&p.mesh);
                    }
                    Ok(m)
                }
                Ok(None) => continue,
                Err(e) => Err(e),
            }
        } else {
            engine.solid(&inst)
        };
        match solid {
            Ok(m) => {
                // OBJ=<dir>: the mesh as <dir>/<id>.obj, positions exact.
                if let Some(dir) = std::env::var_os("OBJ") {
                    let mut t = String::new();
                    for p in &m.positions {
                        t += &format!("v {:?} {:?} {:?}\n", p.x, p.y, p.z);
                    }
                    for f in &m.triangles {
                        t += &format!("f {} {} {}\n", f[0] + 1, f[1] + 1, f[2] + 1);
                    }
                    let path = std::path::Path::new(&dir).join(format!("{id}.obj"));
                    if let Err(e) = std::fs::write(&path, t) {
                        eprintln!("{}: {e}", path.display());
                    }
                }
                let b = m.bounds();
                // Edges used once, or twice the same way, after welding.
                let key = |i: u32| {
                    let p = m.positions[i as usize];
                    (
                        (p.x * 1e6).round() as i64,
                        (p.y * 1e6).round() as i64,
                        (p.z * 1e6).round() as i64,
                    )
                };
                let mut edges = std::collections::HashMap::new();
                for t in &m.triangles {
                    for k in 0..3 {
                        let (a, c) = (key(t[k]), key(t[(k + 1) % 3]));
                        *edges.entry((a, c)).or_insert(0i32) += 1;
                    }
                }
                let open = edges
                    .iter()
                    .filter(|((a, c), n)| edges.get(&(*c, *a)).copied().unwrap_or(0) != **n)
                    .count();
                println!("#{id}: {open} unmatched directed edges");
                for ((a, c), n) in &edges {
                    if edges.get(&(*c, *a)).copied().unwrap_or(0) != *n {
                        println!("   {a:?} -> {c:?} x{n}");
                    }
                }
                println!(
                    "#{id} {}: volume {:.6} area {:.6} triangles {} bounds {:?} .. {:?}",
                    engine.reader().name_of(&inst),
                    m.volume(),
                    m.area(),
                    m.triangles.len(),
                    b.min,
                    b.max
                );
            }
            Err(e) => println!("#{id}: {}", e.message),
        }
    }
}
