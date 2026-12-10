// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Real files: every rule (WHERE, UNIQUE, inverse cardinalities, unique
//! aggregate elements, global rules) holds on the buildingSMART
//! certification datasets (IFC2x3 TC1, IFC4 ADD2 TC1, IFC4.3 ADD2), and
//! every one can be evaluated, with the indexes in memory or spilled to
//! disk. Download them with scripts/fetch-samples.sh (the
//! schemas with fetch-schemas.sh).

use std::collections::HashMap;
use std::path::PathBuf;

use ifcforge_eval::{RuleKind, RuleOptions, check_rules};
use ifcforge_schema::{SchemaIr, compile_source_with, registry};
use ifcforge_step::{FileSource, ReadOptions, StepFile};

#[test]
fn certification_datasets_satisfy_their_rules() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let list = std::fs::read_to_string(root.join("crates/ifcforge-step/samples.tsv")).unwrap();
    let names: Vec<&str> = list
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split('\t').next())
        .collect();
    let required = std::env::var_os("IFCFORGE_REQUIRE_SAMPLES").is_some();
    let mut schemas: HashMap<&str, SchemaIr> = HashMap::new();
    let mut checked = 0;
    let mut evaluations = 0;
    for name in names {
        let path = root.join("samples").join(name);
        let Ok(source) = FileSource::open(&path) else {
            assert!(!required, "{} is missing", path.display());
            continue;
        };
        let f = StepFile::open(source, ReadOptions::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let (entry, _) = registry::resolve_file_schema(f.header.schemas()[0]).unwrap();
        if !schemas.contains_key(entry.id) {
            let Ok(text) = std::fs::read_to_string(root.join("schemas").join(entry.file_name()))
            else {
                assert!(!required, "schema {} is missing", entry.id);
                continue;
            };
            let (ir, _) = compile_source_with(&text, entry.parse_options()).unwrap();
            schemas.insert(entry.id, ir);
        }
        let r = check_rules(&f, &schemas[entry.id], &RuleOptions::default()).unwrap();
        assert_eq!(r.instances as usize, f.len(), "{name}");
        assert!(r.is_ok(), "{name}: {:?}", r.failures);
        evaluations += r.evaluations;
        checked += 1;
        // With every index spilled to disk, the same results.
        let source = FileSource::open(&path).unwrap();
        let options = ReadOptions {
            memory_budget: Some(0),
            ..ReadOptions::default()
        };
        let spilled = StepFile::open(source, options).unwrap();
        let options = RuleOptions {
            memory_budget: Some(0),
            ..RuleOptions::default()
        };
        let s = check_rules(&spilled, &schemas[entry.id], &options).unwrap();
        // With no memory at all, only global rules (whose extents are
        // aggregates in memory) are not evaluated, and say so.
        let global = RuleKind::Global.index();
        let skipped: u64 = s
            .not_evaluated
            .iter()
            .map(|(name, _)| {
                schemas[entry.id]
                    .rules
                    .iter()
                    .find(|g| &g.name.name == name)
                    .map_or(0, |g| g.where_rules.len() as u64)
            })
            .sum();
        assert_eq!(s.by_kind[global] + skipped, r.by_kind[global], "{name}");
        let unknown_global = r.unknown - s.unknown;
        assert_eq!(
            (
                s.instances,
                s.evaluations + skipped,
                s.unknown + unknown_global,
                s.failures.len()
            ),
            (r.instances, r.evaluations, r.unknown, r.failures.len()),
            "{name}: spilled indexes"
        );
    }
    if required {
        assert_eq!(checked, 35);
        assert!(evaluations > 300_000, "{evaluations}");
    }
}
