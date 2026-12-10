// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Allowed combinations of entity types in one instance (ISO 10303-11,
//! 9.2.5 and Annex B).

use ifcforge_schema::{ParseOptions, SchemaIr, compile_source, compile_source_with, registry};
use std::path::PathBuf;

fn ids(ir: &SchemaIr, names: &[&str]) -> Vec<u32> {
    names
        .iter()
        .map(|n| ir.entity_by_name(n).unwrap().id)
        .collect()
}

fn check(ir: &SchemaIr, names: &[&str]) -> Result<(), String> {
    ir.check_combination(&ids(ir, names))
}

#[test]
fn supertype_expressions() {
    let ir = compile_source(
        "SCHEMA s;
         ENTITY pet ABSTRACT SUPERTYPE OF (ONEOF(cat, dog) ANDOR (trained AND insured)); END_ENTITY;
         ENTITY cat SUBTYPE OF (pet); END_ENTITY;
         ENTITY dog SUBTYPE OF (pet); END_ENTITY;
         ENTITY trained SUBTYPE OF (pet); END_ENTITY;
         ENTITY insured SUBTYPE OF (pet); END_ENTITY;
         ENTITY other; END_ENTITY;
         ENTITY person; END_ENTITY;
         ENTITY male SUBTYPE OF (person); END_ENTITY;
         ENTITY female SUBTYPE OF (person); END_ENTITY;
         SUBTYPE_CONSTRAINT sex FOR person; TOTAL_OVER (male, female); ONEOF (male, female);
         END_SUBTYPE_CONSTRAINT;
         END_SCHEMA;",
    )
    .unwrap();
    assert_eq!(check(&ir, &["pet", "cat"]), Ok(()));
    assert_eq!(check(&ir, &["cat", "pet", "trained", "insured"]), Ok(()));
    assert_eq!(
        check(&ir, &["pet"]),
        Err("'pet' is abstract: it needs one of its subtypes".into())
    );
    assert_eq!(
        check(&ir, &["pet", "cat", "dog"]),
        Err("'cat' and 'dog' cannot be combined (ONEOF)".into())
    );
    assert_eq!(
        check(&ir, &["pet", "trained"]),
        Err("'insured' is required too (AND)".into())
    );
    assert_eq!(
        check(&ir, &["cat"]),
        Err("'cat' requires its supertype 'pet'".into())
    );
    assert_eq!(
        check(&ir, &["other", "person"]),
        Err("'other' and 'person' are not related and cannot form one instance".into())
    );
    assert_eq!(
        check(&ir, &["person"]),
        Err("'person' must be one of male, female (TOTAL_OVER of 'sex')".into())
    );
    assert_eq!(
        check(&ir, &["person", "male", "female"]),
        Err("'male' and 'female' cannot be combined (ONEOF)".into())
    );
    let female = ir.entity_by_name("female").unwrap().id;
    assert!(ir.is_instantiable(female));
    assert!(!ir.is_instantiable(ir.entity_by_name("pet").unwrap().id));
    assert!(ir.check_combination(&[]).is_err());
    assert!(ir.check_combination(&[9999]).is_err());
}

#[test]
fn ifc4x3_instances() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas/IFC4X3_ADD2.exp");
    let Ok(src) = std::fs::read_to_string(path) else {
        return;
    };
    let options =
        registry::by_id("IFC4X3_ADD2").map_or(ParseOptions::default(), |e| e.parse_options());
    let (ir, _) = compile_source_with(&src, options).unwrap();
    let wall = ir.entity_by_name("IfcWall").unwrap().id;
    assert!(ir.is_instantiable(wall));
    assert!(!ir.is_instantiable(ir.entity_by_name("IfcRoot").unwrap().id));
    let mut both = ir.supertype_closure(wall);
    both.extend(ir.supertype_closure(ir.entity_by_name("IfcSlab").unwrap().id));
    let err = ir.check_combination(&both).unwrap_err();
    assert!(err.contains("ONEOF"), "{err}");
    // Every entity is either instantiable alone or abstract.
    for e in &ir.entities {
        assert_eq!(ir.is_instantiable(e.id), !e.is_abstract, "{}", e.name);
    }
}
