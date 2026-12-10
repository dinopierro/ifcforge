// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Real files: the buildingSMART certification datasets (IFC2x3 TC1, IFC4
//! ADD2 TC1, IFC4.3 ADD2) must read and validate without any diagnostic,
//! in strict mode, against the schema their FILE_SCHEMA names. Download
//! them with scripts/fetch-samples.sh (the schemas with fetch-schemas.sh).

use std::collections::HashMap;
use std::path::PathBuf;

use ifcforge_schema::{SchemaIr, compile_source_with, registry};
use ifcforge_step::{FileSource, ReadOptions, StepFile, validate};

#[test]
fn certification_datasets_are_valid() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let list = std::fs::read_to_string(root.join("crates/ifcforge-step/samples.tsv")).unwrap();
    let names: Vec<&str> = list
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split('\t').next())
        .collect();
    assert!(!names.is_empty());
    let required = std::env::var_os("IFCFORGE_REQUIRE_SAMPLES").is_some();
    let mut schemas: HashMap<&str, SchemaIr> = HashMap::new();
    let mut checked = 0;
    for name in names {
        let path = root.join("samples").join(name);
        let Ok(source) = FileSource::open(&path) else {
            assert!(!required, "{} is missing", path.display());
            continue;
        };
        let options = ReadOptions {
            strict: true,
            ..ReadOptions::default()
        };
        let f = StepFile::open(source, options).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(
            f.diagnostics.list.is_empty(),
            "{name}: {:?}",
            f.diagnostics.list
        );
        let declared = f.header.schemas();
        let (entry, _) = registry::resolve_file_schema(declared[0]).unwrap();
        if !schemas.contains_key(entry.id) {
            let Ok(text) = std::fs::read_to_string(root.join("schemas").join(entry.file_name()))
            else {
                assert!(!required, "schema {} is missing", entry.id);
                continue;
            };
            let (ir, _) = compile_source_with(&text, entry.parse_options()).unwrap();
            schemas.insert(entry.id, ir);
        }
        let v = validate(&f, &schemas[entry.id]).unwrap();
        assert_eq!(v.checked as usize, f.len());
        assert!(v.unknown_types.is_empty(), "{name}: {:?}", v.unknown_types);
        assert!(
            v.diagnostics.list.is_empty(),
            "{name}: {:?}",
            v.diagnostics.list
        );
        checked += 1;
    }
    if required {
        assert_eq!(checked, 35);
    }
}
