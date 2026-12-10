// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Parses the official buildingSMART schemas (see scripts/fetch-schemas.sh).
//! Set IFCFORGE_REQUIRE_SCHEMAS=1 to fail instead of skipping when missing.

use ifcforge_express::ast::Declaration;
use std::path::PathBuf;

/// (file, schema name, entities, types, functions, rules)
const SCHEMAS: &[(&str, &str, usize, usize, usize, usize)] = &[
    ("IFC2X3_TC1.exp", "IFC2X3", 653, 327, 38, 2),
    ("IFC4_ADD2_TC1.exp", "IFC4", 776, 397, 47, 2),
    ("IFC4X3_ADD2.exp", "IFC4X3_ADD2", 876, 436, 48, 2),
];

fn load(file: &str) -> Option<String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas")
        .join(file);
    match std::fs::read_to_string(&path) {
        Ok(s) => Some(s),
        Err(_) if std::env::var_os("IFCFORGE_REQUIRE_SCHEMAS").is_none() => {
            eprintln!("skipping {file}: run scripts/fetch-schemas.sh");
            None
        }
        Err(e) => panic!("cannot read {}: {e}", path.display()),
    }
}

#[test]
fn parses_official_schemas() {
    for &(file, name, entities, types, functions, rules) in SCHEMAS {
        let Some(src) = load(file) else { continue };
        let syntax = ifcforge_express::parse(&src)
            .unwrap_or_else(|e| panic!("{file}: {}", e.display_with(&src)));
        assert_eq!(syntax.schemas.len(), 1);
        let schema = &syntax.schemas[0];
        assert_eq!(schema.name.name, name);
        let count =
            |f: fn(&Declaration) -> bool| schema.declarations.iter().filter(|d| f(d)).count();
        assert_eq!(
            count(|d| matches!(d, Declaration::Entity(_))),
            entities,
            "{file} entities"
        );
        assert_eq!(
            count(|d| matches!(d, Declaration::Type(_))),
            types,
            "{file} types"
        );
        assert_eq!(
            count(|d| matches!(d, Declaration::Function(_))),
            functions,
            "{file} functions"
        );
        assert_eq!(
            count(|d| matches!(d, Declaration::Rule(_))),
            rules,
            "{file} rules"
        );
    }
}

/// Robustness: truncated or corrupted input must produce an error, never a
/// panic or a stack overflow.
#[test]
fn never_panics_on_damaged_input() {
    let Some(src) = load("IFC4X3_ADD2.exp") else {
        return;
    };
    let bytes = src.as_bytes();
    // Deterministic pseudo-random generator (xorshift), no dependencies.
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..300 {
        let cut = (next() as usize) % bytes.len();
        if let Ok(prefix) = std::str::from_utf8(&bytes[..cut]) {
            let _ = ifcforge_express::parse(prefix);
        }
        let mut damaged = bytes.to_vec();
        for _ in 0..8 {
            let i = (next() as usize) % damaged.len();
            damaged[i] = b"();,.:=*'\"-[]{}\\ aZ09"[(next() as usize) % 21];
        }
        if let Ok(s) = std::str::from_utf8(&damaged) {
            let _ = ifcforge_express::parse(s);
        }
    }
}

#[test]
fn rejects_excessive_nesting() {
    let deep = format!(
        "SCHEMA s; CONSTANT c : INTEGER := {}1{}; END_CONSTANT; END_SCHEMA;",
        "(".repeat(100_000),
        ")".repeat(100_000)
    );
    let err = ifcforge_express::parse(&deep).unwrap_err();
    assert_eq!(err.kind, ifcforge_express::ErrorKind::TooDeep);
}
