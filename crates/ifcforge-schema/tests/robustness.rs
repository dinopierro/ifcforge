// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The whole pipeline (parse, long form, compile, name checks) must never
//! panic, whatever the input: damaged schemas yield diagnostics.

use ifcforge_schema::{ParseOptions, compile_source_with};
use std::path::PathBuf;

const SAMPLE: &str = "
SCHEMA geometry;
  TYPE len_t = REAL; WHERE SELF >= 0; END_TYPE;
  TYPE kind = ENUMERATION OF (a, b); END_TYPE;
  TYPE either = SELECT (point, len_t); END_TYPE;
  ENTITY point SUPERTYPE OF (ONEOF(p2, p3)); x : len_t; k : kind;
  DERIVE d : REAL := dist(SELF, SELF);
  INVERSE users : SET [0:?] OF user FOR at;
  UNIQUE u1 : x;
  WHERE w1 : (k = kind.a) OR EXISTS(SELF\\point.x);
  END_ENTITY;
  ENTITY p2 SUBTYPE OF (point); SELF\\point.x : len_t; END_ENTITY;
  ENTITY p3 SUBTYPE OF (point); z : LIST [1:3] OF either; END_ENTITY;
  ENTITY user; at : point; END_ENTITY;
  FUNCTION dist (p, q : point) : REAL;
    LOCAL r : REAL := 0; END_LOCAL;
    REPEAT i := 1 TO 3; r := r + i; END_REPEAT;
    RETURN (SIZEOF(QUERY(t <* [p, q] | t.x > 0)) + r);
  END_FUNCTION;
  RULE r1 FOR (point); WHERE one : SIZEOF(point) >= 0; END_RULE;
END_SCHEMA;
SCHEMA top;
  USE FROM geometry (p3 AS cube);
  REFERENCE FROM geometry (dist);
  ENTITY box; corner : cube; WHERE w : dist(corner, corner) >= 0; END_ENTITY;
END_SCHEMA;
";

fn damage(src: &str, iterations: u32, mut seed: u64) {
    let bytes = src.as_bytes();
    for _ in 0..iterations {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let mut v = bytes.to_vec();
        for k in 0..1 + (seed % 3) as usize {
            if v.is_empty() {
                break;
            }
            let pos = ((seed >> (k * 8)) % v.len() as u64) as usize;
            match (seed >> 40) % 3 {
                0 => v[pos] = b";(),:=\\.'x0 "[(seed >> 20) as usize % 12],
                1 => {
                    v.remove(pos);
                }
                _ => v.truncate(pos),
            }
        }
        let text = String::from_utf8_lossy(&v);
        for lenient in [false, true] {
            let _ = compile_source_with(&text, ParseOptions { lenient });
        }
    }
}

#[test]
fn never_panics_on_damaged_sample() {
    // The intact sample is valid and exercises every compiler pass.
    let (ir, warnings) = compile_source_with(SAMPLE, ParseOptions::default())
        .unwrap_or_else(|e| panic!("{}", e.display_with(SAMPLE)));
    assert_eq!(ir.name, "top");
    assert!(warnings.is_empty());
    damage(SAMPLE, 3000, 0x9e37_79b9_7f4a_7c15);
}

#[test]
fn never_panics_on_damaged_official_schema() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas/IFC4X3_ADD2.exp");
    let Ok(src) = std::fs::read_to_string(path) else {
        return;
    };
    damage(&src, 40, 0x2545_f491_4f6c_dd1d);
}
