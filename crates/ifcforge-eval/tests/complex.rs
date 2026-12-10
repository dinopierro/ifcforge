// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Rules on complex instances (several partial entities): WHERE rules of
//! each partial entity, derived attributes, TYPEOF and inverse attributes.

use ifcforge_eval::{RuleOptions, check_rules};
use ifcforge_schema::compile_source;
use ifcforge_step::{ReadOptions, StepFile};

const SCHEMA: &str = "SCHEMA s;
ENTITY base SUPERTYPE OF (left ANDOR right); n : INTEGER; WHERE pos : n > 0; END_ENTITY;
ENTITY left SUBTYPE OF (base); a : INTEGER; DERIVE twice : INTEGER := 2 * a; WHERE small : twice < 10; END_ENTITY;
ENTITY right SUBTYPE OF (base); b : OPTIONAL base; WHERE uses_left : NOT EXISTS(b) OR ('S.LEFT' IN TYPEOF(b)); END_ENTITY;
ENTITY holder; items : SET [1:?] OF base; END_ENTITY;
ENTITY tagged SUBTYPE OF (base); INVERSE in_holder : SET [1:1] OF holder FOR items; END_ENTITY;
END_SCHEMA;";

fn run(data: &str) -> Vec<String> {
    let ir = compile_source(SCHEMA).unwrap();
    let src = format!(
        "ISO-10303-21;HEADER;FILE_DESCRIPTION((''),'2;1');FILE_NAME('','',(''),(''),'','','');FILE_SCHEMA(('S'));ENDSEC;DATA;{data}ENDSEC;END-ISO-10303-21;"
    );
    let f = StepFile::open(src.into_bytes(), ReadOptions::default()).unwrap();
    let v = ifcforge_step::validate(&f, &ir).unwrap();
    assert!(v.diagnostics.list.is_empty(), "{:?}", v.diagnostics.list);
    let r = check_rules(&f, &ir, &RuleOptions::default()).unwrap();
    let mut out: Vec<String> = r.failures.iter().map(|x| x.to_string()).collect();
    out.sort();
    out
}

#[test]
fn rules_of_complex_instances() {
    let f = run(
        "#1=(BASE(1)LEFT(2)RIGHT(#1));#2=(BASE(-1)LEFT(7)RIGHT(#3));#3=RIGHT(5,$);#4=TAGGED(3);#5=TAGGED(4);#6=HOLDER((#5,#1));",
    );
    assert_eq!(
        f,
        vec![
            "#2: base.pos is violated",
            "#2: left.small is violated",
            "#2: right.uses_left is violated",
            "#4: tagged.in_holder (INVERSE) is violated: referenced by 0 instances of holder.items, expected [1:1]",
        ]
    );
}
