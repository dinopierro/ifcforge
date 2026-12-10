// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Migration between schema versions, on the buildingSMART samples
//! (scripts/fetch-samples.sh) and the published schemas
//! (scripts/fetch-schemas.sh): the built-in tables name entities and
//! attributes that exist, and every sample migrates to every other IFC
//! generation into a model that is valid in the target schema.

use std::path::PathBuf;
use std::rc::Rc;

use ifcforge_model::migrate::{self, Generation, MigrateOptions, Verdict};
use ifcforge_model::{Model, ModelError, OpenOptions, SchemaIr, SchemaLibrary};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn required(var: &str) -> bool {
    std::env::var(var).is_ok_and(|v| v == "1")
}

fn library() -> Option<SchemaLibrary> {
    let dir = root().join("schemas");
    let all = ["IFC2X3_TC1", "IFC4_ADD2_TC1", "IFC4X3_ADD2"];
    if all.iter().all(|id| dir.join(format!("{id}.exp")).exists()) {
        Some(SchemaLibrary::new(dir))
    } else {
        assert!(!required("IFCFORGE_REQUIRE_SCHEMAS"), "schemas are missing");
        None
    }
}

fn has_attribute(ir: &SchemaIr, entity: &str, attribute: &str) -> bool {
    ir.entity_by_name(entity).is_some_and(|e| {
        e.layout
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(attribute))
    })
}

#[test]
fn built_in_tables_name_what_exists() {
    let Some(mut lib) = library() else { return };
    let pairs = [
        (Generation::Ifc2x3, Generation::Ifc4),
        (Generation::Ifc4, Generation::Ifc2x3),
        (Generation::Ifc4, Generation::Ifc4x3),
        (Generation::Ifc4x3, Generation::Ifc4),
    ];
    for t in migrate::table::builtin_tables() {
        t.expect("a built-in table that parses");
    }
    for (from, to) in pairs {
        let t = migrate::table::builtin(from, to).expect("a built-in table");
        let s = lib.by_id(from.canonical()).unwrap();
        let d = lib.by_id(to.canonical()).unwrap();
        let mut bad = Vec::new();
        let src = |n: &str| s.entity_by_name(n).is_some();
        let dst = |n: &str| d.entity_by_name(n).is_some();
        for (a, b) in &t.entities {
            if !src(a) || !dst(b) {
                bad.push(format!("entity {a} {b}"));
            }
        }
        for (e, old, new) in &t.attributes {
            // The new name is that of the target entity the source one
            // becomes (renamed or not).
            let target = t.entities.get(e).cloned().unwrap_or_else(|| e.clone());
            let new_ok = has_attribute(&d, &target, new)
                || d.entities.iter().any(|x| {
                    d.entity_by_name(&target)
                        .is_some_and(|te| d.is_subtype_of(x.id, te.id))
                        && has_attribute(&d, &x.name, new)
                });
            let old_ok = has_attribute(&s, e, old)
                || s.entities.iter().any(|x| {
                    s.entity_by_name(e)
                        .is_some_and(|se| s.is_subtype_of(x.id, se.id))
                        && has_attribute(&s, &x.name, old)
                });
            if !old_ok || !new_ok {
                bad.push(format!("attribute {e}.{old} {new}"));
            }
        }
        for (e, a, _) in &t.defaults {
            if !has_attribute(&d, e, a) {
                bad.push(format!("default {e}.{a}"));
            }
        }
        for (e, a, _, _) in &t.strings {
            if !has_attribute(&d, e, a) {
                bad.push(format!("string {e}.{a}"));
            }
        }
        for (a, b) in &t.fallbacks {
            if !src(a) || !dst(b) {
                bad.push(format!("fallback {a} {b}"));
            }
        }
        for (e, a) in &t.name_into {
            if !has_attribute(&d, e, a) {
                bad.push(format!("name-into {e} {a}"));
            }
        }
        for e in t
            .transforms
            .keys()
            .chain(t.inline.keys())
            .chain(&t.absorbed)
        {
            if !src(e) {
                bad.push(format!("source entity {e}"));
            }
        }
        for (e, a, w, inner) in &t.wraps {
            if !has_attribute(&d, e, a) || !has_attribute(&d, w, inner) {
                bad.push(format!("wrap {e}.{a} {w} {inner}"));
            }
        }
        assert!(bad.is_empty(), "{}: {bad:?}", t.name);
    }
}

/// Rules of a newer schema that some valid samples of an older one cannot
/// follow (the information is not in the source).
fn known_gap(sample: &str, target: &str) -> bool {
    // IFC4.3 requires a surface feature to adhere to an element and not to
    // be contained in the spatial structure; the IFC4 sample contains its
    // line markings in the road.
    sample.contains("4.0.2.1__Simple-Scene__Infra-Road") && target == "IFC4X3_ADD2"
}

#[test]
fn every_sample_migrates_to_every_generation() {
    let Some(lib) = library() else { return };
    let lib = std::cell::RefCell::new(lib);
    let list = std::fs::read_to_string(root().join("crates/ifcforge-step/samples.tsv")).unwrap();
    let mut done = 0;
    for name in list
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split('\t').next())
    {
        let path = root().join("samples").join(name);
        if !path.exists() {
            assert!(!required("IFCFORGE_REQUIRE_SAMPLES"), "{name} is missing");
            continue;
        }
        let mut resolve = |declared: Option<&str>| {
            lib.borrow_mut()
                .for_file_schema(declared.unwrap_or(""))
                .map_err(|e| e.to_string())
        };
        let model = Model::open_with(
            Box::new(ifcforge_step::FileSource::open(&path).unwrap()),
            OpenOptions {
                read_only: true,
                ..OpenOptions::default()
            },
            &mut resolve,
        )
        .unwrap();
        for target in ["IFC2X3_TC1", "IFC4_ADD2_TC1", "IFC4X3_ADD2"] {
            let mut provide =
                |id: &str| -> Result<Rc<SchemaIr>, ModelError> { lib.borrow_mut().by_id(id) };
            let mut options = MigrateOptions::new();
            // A small budget: the steps spill to temporary files.
            options.open.memory_budget = Some(1 << 20);
            let (out, mut report) =
                migrate::migrate(&model, target, &mut provide, &options).unwrap();
            assert_eq!(
                Generation::of(&out.schema().name),
                Generation::of(target),
                "{name}"
            );
            let v = out.validate(true).unwrap();
            report.set_validation(&v, 20);
            if !known_gap(name, target) {
                assert!(
                    v.is_valid(),
                    "{name} -> {target}: {:?}",
                    report.validation.as_ref().map(|r| &r.problems)
                );
            }
            // Same generation: nothing changes.
            let same = Generation::of(&model.schema().name) == Generation::of(target);
            if same {
                assert_eq!(report.verdict, Verdict::Unchanged, "{name} -> {target}");
                assert_eq!(out.len(), model.len());
            }
            // The report is consistent and serializes.
            let last = report.steps.last().unwrap();
            assert_eq!(
                last.instances_written as usize,
                out.len(),
                "{name} -> {target}"
            );
            assert!(report.to_json().starts_with('{'));
            assert!(report.to_html().contains("<html"));
            done += 1;
        }
    }
    eprintln!("{done} migrations");
}
