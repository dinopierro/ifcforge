// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Assignment semantics in functions: entity instances are shared by
//! reference, aggregates are copied; remembered function results are not
//! shared between calls; an instance of the file changed in a function is a
//! local copy (the population never changes).

use ifcforge_eval::{RuleOptions, check_rules};
use ifcforge_schema::compile_source;
use ifcforge_step::{ReadOptions, StepFile};

const SCHEMA: &str = "SCHEMA s;
ENTITY point; x : INTEGER; y : INTEGER; END_ENTITY;
ENTITY probe;
  p : point;
WHERE
  shared : instances_are_shared();
  copied : aggregates_are_copied();
  remembered : results_are_not_shared();
  in_list : changes_are_seen_in_aggregates();
  file : file_instances_are_copied(p) AND (p.x = 1);
END_ENTITY;

FUNCTION instances_are_shared : BOOLEAN;
LOCAL a, b : point; END_LOCAL;
a := point(1, 2);
b := a;
b.x := 5;
RETURN ((a.x = 5) AND (a :=: b));
END_FUNCTION;

FUNCTION aggregates_are_copied : BOOLEAN;
LOCAL l, m : LIST [0:?] OF INTEGER; END_LOCAL;
l := [1, 2];
m := l;
m[1] := 9;
RETURN ((l[1] = 1) AND (m[1] = 9));
END_FUNCTION;

FUNCTION make : point;
RETURN (point(1, 1));
END_FUNCTION;

FUNCTION results_are_not_shared : BOOLEAN;
LOCAL p, q : point; END_LOCAL;
p := make();
p.x := 7;
q := make();
RETURN ((q.x = 1) AND NOT (p :=: q));
END_FUNCTION;

FUNCTION changes_are_seen_in_aggregates : BOOLEAN;
LOCAL a : point; l : LIST [0:?] OF point; END_LOCAL;
a := point(1, 2);
l := [a];
a.y := 8;
RETURN (l[1].y = 8);
END_FUNCTION;

FUNCTION file_instances_are_copied (a : point) : BOOLEAN;
LOCAL b : point; END_LOCAL;
b := a;
b.x := 9;
RETURN ((b.x = 9) AND (b.y = a.y));
END_FUNCTION;
END_SCHEMA;";

#[test]
fn assignment_semantics() {
    let ir = compile_source(SCHEMA).unwrap();
    let src = "ISO-10303-21;HEADER;FILE_DESCRIPTION((''),'2;1');FILE_NAME('','',(''),(''),'','','');FILE_SCHEMA(('S'));ENDSEC;DATA;#1=POINT(1,4);#2=PROBE(#1);#3=PROBE(#1);ENDSEC;END-ISO-10303-21;";
    let f = StepFile::open(src.as_bytes(), ReadOptions::default()).unwrap();
    let r = check_rules(&f, &ir, &RuleOptions::default()).unwrap();
    let failures: Vec<String> = r.failures.iter().map(|x| x.to_string()).collect();
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(r.evaluations, 10);
    assert_eq!(r.unknown, 0);
}
