// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! A Schema IR loaded from JSON is untrusted input: it must be rejected,
//! never cause a panic, when its references are broken.

use ifcforge_schema::{SchemaIr, compile_source};

fn sample() -> String {
    compile_source(
        "SCHEMA s;
         TYPE len = REAL; END_TYPE;
         ENTITY a; x : len; END_ENTITY;
         ENTITY b SUBTYPE OF (a); y : a; END_ENTITY;
         END_SCHEMA;",
    )
    .unwrap()
    .to_json()
}

#[test]
fn loads_valid_ir() {
    let json = sample();
    let ir = SchemaIr::from_json(&json).unwrap();
    assert!(ir.is_subtype_of(1, 0));
}

#[test]
fn rejects_broken_references() {
    let json = sample();
    let cases = [
        // entity id out of range
        json.replacen("\"id\":0,\"name\":\"a\"}", "\"id\":9,\"name\":\"a\"}", 1),
        // type reference with the wrong name
        json.replacen("\"name\":\"len\"}", "\"name\":\"other\"}", 1),
        // inheritance cycle: a becomes a subtype of b
        json.replacen(
            "\"name\":\"a\",",
            "\"name\":\"a\",\"supertypes\":[{\"id\":1,\"name\":\"b\"}],",
            1,
        ),
        // wrong format
        json.replacen("ifcforge-schema-ir", "something-else", 1),
        json.replacen("\"format_version\":1", "\"format_version\":999", 1),
    ];
    for (i, bad) in cases.iter().enumerate() {
        assert_ne!(bad, &json, "case {i} did not alter the IR");
        assert!(SchemaIr::from_json(bad).is_err(), "case {i} was accepted");
    }
}

#[test]
fn never_panics_on_damaged_ir() {
    let json = sample();
    let bytes = json.as_bytes();
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    for _ in 0..2000 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let mut v = bytes.to_vec();
        let pos = (seed % v.len() as u64) as usize;
        v[pos] = b"0123456789{}[],:\"x"[(seed >> 32) as usize % 18];
        if let Ok(s) = String::from_utf8(v) {
            if let Ok(ir) = SchemaIr::from_json(&s) {
                // Accessors must work on any IR that loads.
                for e in &ir.entities {
                    for s in &e.supertypes {
                        ir.is_subtype_of(e.id, s.id);
                    }
                }
            }
        }
    }
}
