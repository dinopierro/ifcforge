// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Writes the Part 21 equivalent of an ifcXML document to stdout.
//!
//! `cargo run --release -p ifcforge-check --example transcode -- <schema.exp> <file.ifcxml>`

use std::io::Write;

use ifcforge_check::{CheckOptions, compile_schema, ifcxml};
use ifcforge_step::{ByteSource, FileSource};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [exp, file] = args.as_slice() else {
        eprintln!("usage: transcode <schema.exp> <file.ifcxml>");
        std::process::exit(2);
    };
    let text = std::fs::read_to_string(exp).expect("schema");
    let (ir, _) = compile_schema(&text, true).expect("compile");
    let src = FileSource::open(file).expect("open");
    let t = match ifcxml::transcode(&src, &ir, &CheckOptions::default(), None) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    for d in &t.diagnostics.list {
        eprintln!(
            "{:?} line {:?}: {}",
            d.severity,
            t.line_of(d.offset),
            d.message
        );
    }
    let (out, _) = t.into_parts();
    let mut buf = vec![0u8; out.len() as usize];
    out.read_exact_at(0, &mut buf).expect("read");
    std::io::stdout().write_all(&buf).expect("write");
}
