// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Prints one tab-separated line per product with a body, in project
//! coordinates, for comparing with other geometry engines:
//! `cargo run --release --example shapes -- <file.ifc> [schemas dir]`.
//!
//! Columns: instance, GlobalId, entity, volume (m³), area (m²), lowest x,
//! y, z, highest x, y, z (m), triangles, errors, first error, open edges
//! (edges not shared by two triangles in opposite directions: where the
//! volume means nothing).

use ifcforge_geometry::{Coordinates, Engine, Options, Vec3};
use ifcforge_model::{Model, OpenOptions, SchemaLibrary, Value};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else {
        eprintln!("usage: shapes <file.ifc> [schemas dir]");
        std::process::exit(3);
    };
    let mut lib = SchemaLibrary::new(args.get(1).map_or("schemas", String::as_str));
    let model = Model::open(path, &mut lib, OpenOptions::default()).unwrap_or_else(|e| {
        eprintln!("{path}: {e}");
        std::process::exit(2);
    });
    let engine = Engine::new(
        &model,
        Options {
            coordinates: Coordinates::Project,
            ..Options::default()
        },
    );
    let r = engine.reader();
    for id in engine.products() {
        let p = match r.inst(id) {
            Ok(p) => p,
            Err(_) => continue,
        };
        let gid = match r.attr(&p, "GlobalId") {
            Value::String(s) => s.as_str(),
            _ => "",
        };
        let entity = r.name_of(&p);
        let shape = match engine.product_shape(id) {
            Ok(Some(s)) => s,
            Ok(None) => continue,
            Err(e) => {
                println!(
                    "{id}\t{gid}\t{entity}\t\t\t\t\t\t\t\t\t0\t1\t{}",
                    clean(&e.message)
                );
                continue;
            }
        };
        let (mut v, mut a, mut t) = (0.0, 0.0, 0);
        let mut lo = v3(f64::INFINITY, f64::INFINITY, f64::INFINITY);
        let mut hi = v3(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        let meshes: Vec<_> = shape
            .pieces
            .iter()
            .map(|piece| {
                let mut m = piece.mesh.clone();
                m.transform(&shape.placement);
                m
            })
            .collect();
        for m in &meshes {
            a += m.area();
            t += m.triangles.len();
            for tri in &m.triangles {
                for &i in tri {
                    let q = m.positions[i as usize];
                    lo = v3(lo.x.min(q.x), lo.y.min(q.y), lo.z.min(q.z));
                    hi = v3(hi.x.max(q.x), hi.y.max(q.y), hi.z.max(q.z));
                }
            }
        }
        // Signed volume about the centre of the bounds, as the reference
        // script does, so that open meshes compare too.
        let c = (lo + hi) * 0.5;
        for m in &meshes {
            for tri in &m.triangles {
                let [p, q, w] = tri.map(|i| m.positions[i as usize] - c);
                v += p.dot(q.cross(w)) / 6.0;
            }
        }
        let mut open = 0usize;
        for m in &meshes {
            let key = |i: u32| {
                let q = m.positions[i as usize];
                [q.x, q.y, q.z].map(|x| (x * 1e6).round() as i64)
            };
            let mut edges: std::collections::HashMap<_, i64> = std::collections::HashMap::new();
            for tri in &m.triangles {
                for k in 0..3 {
                    let (a, b) = (key(tri[k]), key(tri[(k + 1) % 3]));
                    if a == b {
                        continue;
                    }
                    let (e, s) = if a < b { ((a, b), 1) } else { ((b, a), -1) };
                    *edges.entry(e).or_default() += s;
                }
            }
            open += edges.values().filter(|n| **n != 0).count();
        }
        let first = shape
            .errors
            .first()
            .map_or(String::new(), |e| clean(&e.message));
        println!(
            "{id}\t{gid}\t{entity}\t{v:.6}\t{a:.6}\t{:.4}\t{:.4}\t{:.4}\t{:.4}\t{:.4}\t{:.4}\t{t}\t{}\t{first}\t{open}",
            lo.x,
            lo.y,
            lo.z,
            hi.x,
            hi.y,
            hi.z,
            shape.errors.len()
        );
    }
}

fn clean(s: &str) -> String {
    s.replace(['\t', '\n'], " ")
}

fn v3(x: f64, y: f64, z: f64) -> Vec3 {
    Vec3 { x, y, z }
}
