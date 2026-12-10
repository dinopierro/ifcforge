// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Extracts every entry of a ZIP archive to standard output (a check of
//! the ZIP reader): `cargo run --release --example unzip -- file.zip`.

use std::io::Write;

use ifcforge_step::FileSource;
use ifcforge_step::zip::{entries, extract};

fn main() {
    let path = std::env::args().nth(1).expect("usage: unzip <file.zip>");
    let src = FileSource::open(&path).expect("open");
    let t = std::time::Instant::now();
    let mut out = std::io::stdout().lock();
    let mut total = 0u64;
    for e in entries(&src).expect("directory") {
        if e.is_dir() {
            continue;
        }
        extract(
            &src,
            &e,
            |b| {
                total += b.len() as u64;
                out.write_all(b).map_err(|e| e.to_string())
            },
            |_| {},
        )
        .expect("extract");
    }
    eprintln!(
        "{total} bytes in {:.0} ms",
        t.elapsed().as_secs_f64() * 1000.0
    );
}
