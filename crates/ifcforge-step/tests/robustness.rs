// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Reading and validating must never panic, whatever the bytes: damaged
//! files yield diagnostics (tolerant mode) or one error (strict mode).

use ifcforge_schema::compile_source;
use ifcforge_step::{ReadOptions, StepFile, decode_instance, validate};

const SCHEMA: &str = "SCHEMA s;
TYPE label = STRING(8); END_TYPE;
TYPE kind = ENUMERATION OF (a, b); END_TYPE;
TYPE val = SELECT (label, node); END_TYPE;
ENTITY node SUPERTYPE OF (ONEOF(leaf, branch)); name : OPTIONAL label; k : kind; END_ENTITY;
ENTITY leaf SUBTYPE OF (node); v : val; c : BINARY; END_ENTITY;
ENTITY branch SUBTYPE OF (node); kids : LIST [1:?] OF node; w : ARRAY [1:2] OF REAL; END_ENTITY;
END_SCHEMA;";

const SAMPLE: &str = "ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('a\\X2\\00E9\\X0\\'),'3;1');
FILE_NAME('n','t',('a'),('o'),'p','s','');
FILE_SCHEMA(('S'));
ENDSEC;
ANCHOR;
<a>=#1;
ENDSEC;
REFERENCE;
#99=<x.stp>;
ENDSEC;
DATA;
#1=LEAF('x''y',.A.,LABEL('l'),\"2F0\");
/* comment ; ' */
#2=BRANCH($,.B.,(#1,#3),(1.5,-2.E3));
#3=LEAF($,.A.,#99,\"0\");
#4=(BRANCH((#1),(1.,2.))NODE($,.A.));
ENDSEC;
SIGNATURE;
xyz;
ENDSEC;
END-ISO-10303-21;
";

fn exercise(bytes: &[u8], chunk: usize, strict: bool, ir: &ifcforge_schema::SchemaIr) {
    let options = ReadOptions {
        strict,
        chunk_size: chunk,
        max_diagnostics: 20,
        ..ReadOptions::default()
    };
    if let Ok(f) = StepFile::open(bytes.to_vec(), options) {
        let _ = validate(&f, ir);
        for p in 0..f.len() {
            let _ = f.decode_at(p);
        }
        let _ = f.get(1);
    }
}

#[test]
fn sample_is_valid() {
    let ir = compile_source(SCHEMA).unwrap();
    let f = StepFile::open(SAMPLE.as_bytes().to_vec(), ReadOptions::default()).unwrap();
    assert!(f.diagnostics.list.is_empty(), "{:?}", f.diagnostics.list);
    let v = validate(&f, &ir).unwrap();
    assert!(v.diagnostics.list.is_empty(), "{:?}", v.diagnostics.list);
    assert_eq!(v.checked, 4);
}

#[test]
fn every_truncation() {
    let ir = compile_source(SCHEMA).unwrap();
    let bytes = SAMPLE.as_bytes();
    for n in 0..bytes.len() {
        exercise(&bytes[..n], 7, false, &ir);
        exercise(&bytes[..n], 64, true, &ir);
    }
}

#[test]
fn random_damage() {
    let ir = compile_source(SCHEMA).unwrap();
    let bytes = SAMPLE.as_bytes();
    let mut seed: u64 = 0x5EED;
    let mut next = move || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize
    };
    const ALPHABET: &[u8] = b"#=();,'$*.\"\\/@<>-+0123456789EXTSPAB \n\x00\xff\xc3";
    for _ in 0..4000 {
        let mut b = bytes.to_vec();
        for _ in 0..1 + next() % 4 {
            let at = next() % b.len();
            match next() % 3 {
                0 => b[at] = ALPHABET[next() % ALPHABET.len()],
                1 => {
                    b.remove(at);
                }
                _ => b.insert(at, ALPHABET[next() % ALPHABET.len()]),
            }
        }
        exercise(&b, 1 + next() % 50, next() % 2 == 0, &ir);
    }
}

#[test]
fn hostile_instances() {
    let long = format!("#1=X('{}');", "a".repeat(100_000));
    let deep = format!("#1=X({}1{});", "(".repeat(100_000), ")".repeat(100_000));
    let typed = format!("#1=X({}1{});", "A(".repeat(10_000), ")".repeat(10_000));
    for src in [
        long.as_str(),
        deep.as_str(),
        typed.as_str(),
        "#18446744073709551615=X();",
    ] {
        let _ = decode_instance(src.as_bytes(), false);
    }
    assert!(decode_instance(deep.as_bytes(), false).is_err());
    assert!(decode_instance(typed.as_bytes(), false).is_err());
    assert_eq!(
        decode_instance(b"#18446744073709551615=X();", true)
            .unwrap()
            .id,
        u64::MAX
    );
}
