// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Runs the buildingSMART rules on a file and prints, for each rule, its
//! outcome and time, slowest first.
//!
//! `cargo run --release -p ifcforge-rules --example rules -- FILE [SCHEMAS]`

use std::time::Instant;

use ifcforge_model::{Model, OpenOptions, SchemaLibrary};
use ifcforge_rules::Rules;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(file) = args.get(1) else {
        eprintln!("usage: rules FILE [SCHEMAS]");
        std::process::exit(2);
    };
    let mut lib = SchemaLibrary::new(args.get(2).map_or("schemas", String::as_str));
    let only = std::env::var("IFCFORGE_RULE").ok();
    let t0 = Instant::now();
    let options = OpenOptions {
        memory_budget: std::env::var("IFCFORGE_MEMORY")
            .ok()
            .and_then(|m| m.parse::<usize>().ok())
            .map(|m| m << 20),
        ..OpenOptions::default()
    };
    let model = match Model::open(file, &mut lib, options) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{file}: {e}");
            std::process::exit(1);
        }
    };
    println!("opened in {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
    let rules = Rules::builtin();
    let mut rows = Vec::new();
    for f in rules
        .features()
        .iter()
        .filter(|f| !f.has_tag("disabled"))
        .filter(|f| {
            only.as_deref()
                .is_none_or(|o| f.code().eq_ignore_ascii_case(o))
        })
    {
        let t = Instant::now();
        let r = rules.run_one(&model, f);
        rows.push((t.elapsed().as_secs_f64() * 1000.0, r));
    }
    let total: f64 = rows.iter().map(|r| r.0).sum();
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (ms, r) in &rows {
        println!(
            "{ms:9.1} ms  {:<7} {} errors{}{}",
            r.code,
            r.errors().count(),
            if r.activated() { ", activated" } else { "" },
            if r.problems.is_empty() {
                String::new()
            } else {
                format!("; {}", r.problems.join("; "))
            }
        );
    }
    println!("rules one by one in {total:.0} ms");
    if only.is_some() {
        return;
    }
    let t = Instant::now();
    let all = rules.run(&model);
    println!(
        "{} rules together in {:.0} ms",
        all.len(),
        t.elapsed().as_secs_f64() * 1000.0
    );
}
