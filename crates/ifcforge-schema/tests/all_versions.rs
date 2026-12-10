// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Compiles every schema of the registry that has been downloaded with
//! scripts/fetch-schemas.sh. With IFCFORGE_REQUIRE_SCHEMAS=1 every schema
//! must be present.

use ifcforge_schema::registry::registry;
use ifcforge_schema::{ParseOptions, SchemaIr, compile_source_with};
use std::path::PathBuf;

/// Fingerprints of the Part 21 layouts (attribute order, names, optional and
/// derived flags of every entity). They were checked against an independent
/// implementation that computes layouts directly from the EXPRESS text: any
/// change here alters how IFC files are read and must be justified.
const LAYOUT_FINGERPRINTS: &[(&str, u64)] = &[
    ("IFC151", 0xd81582d57800f69b),
    ("IFC20", 0x7dd52605fac41e0a),
    ("IFC2X", 0xe0a569a7e5ecd29c),
    ("IFC2X_ADD1", 0x43870825acea4707),
    ("IFC2X2", 0x8e1090ee9ea588aa),
    ("IFC2X2_ADD1", 0x2b231ff042e55501),
    ("IFC2X2_PLATFORM", 0x381627ba11086d27),
    ("IFC2X3_FINAL", 0xa052e17ea655bdd3),
    ("IFC2X3_TC1", 0xa052e17ea655bdd3),
    ("IFC2X3G_ALPHA", 0x65db5d52a30322b2),
    ("IFC2X3GE_ALPHA", 0xc8a72ee59c085484),
    ("IFC2X4_ALPHA", 0x4646624f9c0ad7f7),
    ("IFC2X4_BETA1", 0xd0183deff66dac40),
    ("IFC2X4_BETA2", 0x7630c003ae51ea7b),
    ("IFC2X4_BETA3", 0x0671ed625142a1ec),
    ("IFC2X4_RC1", 0x966cfa282f647264),
    ("IFC2X4_RC2", 0xd5dc37203a02c064),
    ("IFC2X4_RC3", 0xc0e8bf3f3ccdabe6),
    ("IFC4RC4", 0x74150898cc56f806),
    ("IFC4", 0x38cfb26c42bc7de3),
    ("IFC4_ADD1", 0x1ca4ac9f6766f017),
    ("IFC4_ADD2", 0x7330e03415b2095b),
    ("IFC4_ADD2_TC1", 0x7330e03415b2095b),
    ("IFC4X1", 0x274606acb6ef983f),
    ("IFC_ALIGNMENTEXTENSION", 0xd86456f16f7d4d59),
    ("IFC4X2", 0xcb07ef016ee21f7f),
    ("IFC4X3_RC1", 0x5f7c605448f9860a),
    ("IFC4X3_RC2", 0xf69aef267ed99278),
    ("IFC4X3_RC3", 0xc5e44670ef4c94ce),
    ("IFC4X3_RC4", 0x32c7110993f959e1),
    ("IFC4X3_ADD2", 0xf5098b835c87ebc9),
    ("IFC4X3_ADD2_DEV", 0xf5098b835c87ebc9),
    ("IFC4X4_PREVIEW", 0xb47131ddf89cbb8b),
    ("IFC4X4_TUNNEL", 0x34850e52c211b5da),
];

/// FNV-1a over the layouts, in entity order.
fn layout_fingerprint(ir: &SchemaIr) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for e in &ir.entities {
        feed(e.name.to_ascii_uppercase().as_bytes());
        feed(b"(");
        for s in &e.layout {
            feed(if s.derived { b"*" } else { b"" });
            feed(s.name.to_ascii_uppercase().as_bytes());
            feed(if s.optional { b"?," } else { b"," });
        }
        feed(b")");
    }
    h
}

#[test]
fn every_registered_schema_compiles() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let require = std::env::var_os("IFCFORGE_REQUIRE_SCHEMAS").is_some();
    let mut compiled = 0;
    for entry in registry() {
        let path = dir.join(entry.file_name());
        let Ok(src) = std::fs::read_to_string(&path) else {
            assert!(
                !require,
                "{} missing: run scripts/fetch-schemas.sh",
                entry.id
            );
            continue;
        };
        let (ir, warnings) = compile_source_with(&src, entry.parse_options())
            .unwrap_or_else(|e| panic!("{}:\n{}", entry.id, e.display_with(&src)));
        assert!(
            ir.name.eq_ignore_ascii_case(entry.express),
            "{}: schema is {}, registry says {}",
            entry.id,
            ir.name,
            entry.express
        );
        assert!(!ir.entities.is_empty(), "{}", entry.id);
        // Lenient parsing is needed exactly for the schemas flagged in the
        // registry: strict parsing must fail on them and succeed elsewhere.
        let strict = compile_source_with(&src, ParseOptions::default());
        assert_eq!(
            strict.is_err(),
            entry.lenient,
            "{}: lenient flag is wrong",
            entry.id
        );
        assert_eq!(!warnings.is_empty(), entry.lenient, "{}", entry.id);
        // Annex B: every concrete entity can be instantiated on its own.
        for e in &ir.entities {
            assert_eq!(
                ir.is_instantiable(e.id),
                !e.is_abstract,
                "{}: {}",
                entry.id,
                e.name
            );
        }
        let fingerprint = layout_fingerprint(&ir);
        if std::env::var_os("IFCFORGE_PRINT_FINGERPRINTS").is_some() {
            println!("    (\"{}\", 0x{fingerprint:016x}),", entry.id);
        } else {
            let expected = LAYOUT_FINGERPRINTS.iter().find(|(id, _)| *id == entry.id);
            assert_eq!(
                expected.map(|e| e.1),
                Some(fingerprint),
                "{}: Part 21 layouts changed",
                entry.id
            );
        }
        compiled += 1;
    }
    eprintln!(
        "compiled {compiled} of {} registered schemas",
        registry().len()
    );
}
