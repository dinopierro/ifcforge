// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Embeds the rules (`gherkin/rules/**/*.feature`) and the tables they read
//! (`gherkin/resources/**/*.csv`) into the library, so that it needs no
//! files at run time (WebAssembly included).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn walk(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, ext, out);
        } else if p.extension().is_some_and(|x| x == ext) {
            out.push(p);
        }
    }
}

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("gherkin");
    let mut code = String::new();
    for (name, dir, ext) in [
        ("FEATURES", "rules", "feature"),
        ("RESOURCES", "resources", "csv"),
    ] {
        let base = root.join(dir);
        let mut files = Vec::new();
        walk(&base, ext, &mut files);
        files.sort();
        writeln!(code, "pub(crate) static {name}: &[(&str, &str)] = &[").unwrap();
        for f in &files {
            let rel = f
                .strip_prefix(&base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            writeln!(
                code,
                "    ({rel:?}, include_str!({:?})),",
                f.to_string_lossy()
            )
            .unwrap();
        }
        writeln!(code, "];").unwrap();
    }
    println!("cargo:rerun-if-changed=gherkin/rules");
    println!("cargo:rerun-if-changed=gherkin/resources");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("embedded.rs");
    std::fs::write(out, code).unwrap();
}
