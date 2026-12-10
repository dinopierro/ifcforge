// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Edition 3 references in rules: instances of other files (REFERENCE
//! section) and external values are indeterminate; `#NAME` and `@NAME` are
//! the constants of the schema.

use ifcforge_eval::{RuleOptions, check_rules};
use ifcforge_schema::compile_source;
use ifcforge_step::{ReadOptions, StepFile};

const SCHEMA: &str = "SCHEMA s;
CONSTANT
  origin : point := point(0, 0);
  limit : INTEGER := 10;
END_CONSTANT;
ENTITY point; x : INTEGER; y : INTEGER; WHERE small : x < limit; END_ENTITY;
ENTITY segment;
  a : point;
  b : point;
  n : INTEGER;
WHERE
  distinct : NOT (a :=: b);
  from_origin : a.x >= 0;
  bounded : n <= limit;
  typed : 'S.POINT' IN TYPEOF(b);
END_ENTITY;
END_SCHEMA;";

fn run(data: &str, references: &str) -> (Vec<String>, Vec<String>) {
    let ir = compile_source(SCHEMA).unwrap();
    let src = format!(
        "ISO-10303-21;HEADER;FILE_DESCRIPTION((''),'3;1');FILE_NAME('','',(''),(''),'','','');FILE_SCHEMA(('S'));ENDSEC;{references}DATA;{data}ENDSEC;END-ISO-10303-21;"
    );
    let f = StepFile::open(src.into_bytes(), ReadOptions::default()).unwrap();
    let v = ifcforge_step::validate(&f, &ir).unwrap();
    let diags = v
        .diagnostics
        .list
        .iter()
        .map(|d| d.message.clone())
        .collect();
    let r = check_rules(&f, &ir, &RuleOptions::default()).unwrap();
    let mut out: Vec<String> = r.failures.iter().map(|x| x.to_string()).collect();
    out.sort();
    (diags, out)
}

#[test]
fn external_instances_and_values_are_indeterminate() {
    let (diags, failures) = run(
        "#1=POINT(1,2);#2=SEGMENT(#1,#9,@3);#3=SEGMENT(#9,#9,@3);",
        "REFERENCE;#9=<other.ifc#point>;@3=<values.ifc#n>;ENDSEC;",
    );
    assert!(diags.is_empty(), "{diags:?}");
    // #9 is unknown here: `a :=: b`, `a.x` and TYPEOF are UNKNOWN.
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn constants_of_the_schema() {
    let (diags, failures) = run(
        "#1=POINT(11,0);#2=SEGMENT(#ORIGIN,#1,@LIMIT);#3=SEGMENT(#ORIGIN,#ORIGIN,12);",
        "",
    );
    assert!(diags.is_empty(), "{diags:?}");
    assert_eq!(
        failures,
        vec![
            "#1: point.small is violated",
            "#3: segment.bounded is violated",
            "#3: segment.distinct is violated",
        ]
    );
}

#[test]
fn undeclared_references_are_reported() {
    let (diags, _) = run("#1=POINT(1,2);#2=SEGMENT(#1,#UNKNOWN,@4);", "");
    assert_eq!(diags.len(), 2, "{diags:?}");
}
