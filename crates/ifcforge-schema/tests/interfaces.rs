// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! USE FROM / REFERENCE FROM (ISO 10303-11, clause 11): long-form
//! compilation of schemas that interface other schemas.

use ifcforge_schema::{
    CompileError, ParseOptions, SchemaIr, compile_source, compile_source_schema,
};

const GEOMETRY: &str = "
SCHEMA geometry;
  TYPE len_t = REAL; END_TYPE;
  TYPE unused_type = INTEGER; END_TYPE;
  ENTITY point SUPERTYPE OF (ONEOF(point2, point3));
    x : len_t;
  WHERE positive : x >= 0;
  END_ENTITY;
  ENTITY point2 SUBTYPE OF (point); y : len_t; END_ENTITY;
  ENTITY point3 SUBTYPE OF (point); y, z : len_t; END_ENTITY;
  ENTITY unused; a : INTEGER; END_ENTITY;
  FUNCTION is_origin (p : point) : BOOLEAN; RETURN (p.x = 0); END_FUNCTION;
  RULE single_point FOR (point); WHERE one : SIZEOF(point) <= 100; END_RULE;
  RULE about_unused FOR (unused); WHERE none : SIZEOF(unused) = 0; END_RULE;
END_SCHEMA;
";

fn names<T>(items: &[T], name: impl Fn(&T) -> &str) -> Vec<String> {
    items.iter().map(|i| name(i).to_owned()).collect()
}

fn entities(ir: &SchemaIr) -> Vec<String> {
    names(&ir.entities, |e| &e.name)
}

#[test]
fn use_with_rename_builds_the_long_form() {
    let src = format!(
        "{GEOMETRY}
        SCHEMA building;
          USE FROM geometry (point2 AS pt);
          ENTITY wall; start, finish : pt; END_ENTITY;
        END_SCHEMA;"
    );
    let ir = compile_source(&src).unwrap();
    assert_eq!(ir.name, "building");
    // point2 brings its supertype and the type of its attributes;
    // point3 and the unused declarations are left out.
    assert_eq!(entities(&ir), ["point", "point2", "wall"]);
    assert_eq!(names(&ir.types, |t| &t.name), ["len_t"]);
    // The rename is an alias of the original name.
    assert_eq!(ir.entity_by_name("pt").unwrap().name, "point2");
    let wall = ir.entity_by_name("wall").unwrap();
    assert_eq!(wall.layout.len(), 2);
    // SUPERTYPE OF (ONEOF(point2, point3)) is pruned to the included subtype.
    let point = ir.entity_by_name("point").unwrap();
    assert_eq!(
        serde_json::to_string(&point.supertype_constraint).unwrap(),
        r#"{"op":"one_of","operands":[{"op":"entity","operands":{"id":1,"name":"point2"}}]}"#
    );
    // A rule of another schema comes along when all its entities do.
    assert_eq!(names(&ir.rules, |r| &r.name.name), ["single_point"]);
    assert!(!point.referenced_only);
}

#[test]
fn reference_imports_functions_and_marks_entities() {
    let src = format!(
        "{GEOMETRY}
        SCHEMA drawing;
          REFERENCE FROM geometry (point3, is_origin);
          ENTITY label; at : point3; WHERE away : NOT is_origin(at); END_ENTITY;
        END_SCHEMA;"
    );
    let ir = compile_source(&src).unwrap();
    assert_eq!(entities(&ir), ["label", "point", "point3"]);
    assert_eq!(names(&ir.functions, |f| &f.name.name), ["is_origin"]);
    // REFERENCEd entities are not independently instantiable.
    assert!(ir.entity_by_name("point3").unwrap().referenced_only);
    assert!(!ir.entity_by_name("label").unwrap().referenced_only);
}

#[test]
fn whole_schema_use_and_chains() {
    let src = format!(
        "{GEOMETRY}
        SCHEMA middle; USE FROM geometry; END_SCHEMA;
        SCHEMA top; USE FROM middle (unused); END_SCHEMA;"
    );
    // USE FROM without a list takes every entity and type, not functions.
    let (mid, _) = compile_source_schema(&src, Some("middle"), ParseOptions::default()).unwrap();
    assert_eq!(entities(&mid), ["point", "point2", "point3", "unused"]);
    assert!(mid.functions.is_empty());
    // Items interfaced into a schema can be interfaced again from it.
    let top = compile_source(&src).unwrap();
    assert_eq!(top.name, "top");
    assert_eq!(entities(&top), ["unused"]);
    assert_eq!(names(&top.rules, |r| &r.name.name), ["about_unused"]);
}

#[test]
fn mutual_interfaces_terminate() {
    let src = "
      SCHEMA a; USE FROM b (eb); ENTITY ea; x : eb; END_ENTITY; END_SCHEMA;
      SCHEMA b; REFERENCE FROM a (ea); ENTITY eb; y : OPTIONAL ea; END_ENTITY; END_SCHEMA;";
    assert!(matches!(
        compile_source(src),
        Err(CompileError::AmbiguousSchema(_))
    ));
    let (ir, _) = compile_source_schema(src, Some("a"), ParseOptions::default()).unwrap();
    assert_eq!(entities(&ir), ["ea", "eb"]);
}

#[test]
fn reports_interface_errors() {
    let errors = |tail: &str| -> Vec<String> {
        let src = format!("{GEOMETRY}{tail}");
        match compile_source_schema(&src, Some("s"), ParseOptions::default()) {
            Err(CompileError::Semantic(d)) => d.into_iter().map(|d| d.message).collect(),
            other => panic!("unexpected {other:?}"),
        }
    };
    assert_eq!(
        errors("SCHEMA s; USE FROM nowhere; END_SCHEMA;"),
        ["unknown schema 'nowhere'"]
    );
    assert_eq!(
        errors("SCHEMA s; USE FROM geometry (missing); END_SCHEMA;"),
        ["'missing' is not declared in or interfaced into schema 'geometry'"]
    );
    assert_eq!(
        errors("SCHEMA s; USE FROM geometry (is_origin); END_SCHEMA;"),
        ["USE FROM can only interface entities and types; 'is_origin' is neither"]
    );
    assert_eq!(
        errors("SCHEMA s; USE FROM geometry (point AS wall); ENTITY wall; END_ENTITY; END_SCHEMA;"),
        ["alias 'WALL' of 'point' clashes with another name"]
    );
}
