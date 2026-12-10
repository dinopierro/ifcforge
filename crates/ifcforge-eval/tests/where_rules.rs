// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! WHERE rules evaluated on small populations of a test schema that
//! exercises the language: functions and statements, built-ins, derived
//! and inverse attributes, type rules, complex instances, and the limits
//! that stop runaway evaluations.

use ifcforge_eval::{Outcome, RuleOptions, check_rules};
use ifcforge_schema::compile_source;
use ifcforge_step::{ReadOptions, StepFile};

const SCHEMA: &str = "SCHEMA s;
CONSTANT
  limit : INTEGER := 3;
  names : SET OF STRING := ['a', 'b'];
END_CONSTANT;
TYPE positive = REAL;
WHERE
  pos : SELF > 0.0;
END_TYPE;
TYPE small = positive;
WHERE
  max10 : SELF < 10.0;
END_TYPE;
TYPE code = STRING;
WHERE
  form : SELF LIKE '^@##';
END_TYPE;
TYPE colour = ENUMERATION OF (red, green, blue, userdefined); END_TYPE;
TYPE shade = ENUMERATION BASED_ON colour WITH (dark); END_TYPE;
TYPE measure = SELECT (positive, code); END_TYPE;

ENTITY thing ABSTRACT SUPERTYPE OF (ONEOF(box, ball));
  name : OPTIONAL STRING;
  c : OPTIONAL colour;
INVERSE
  held_by : SET [0:?] OF holder FOR item;
WHERE
  userdefined_needs_name : NOT EXISTS(c) OR (c <> colour.userdefined) OR EXISTS(name);
  held_once : SIZEOF(held_by) <= 1;
END_ENTITY;

ENTITY box SUBTYPE OF (thing);
  sides : LIST [1:?] OF small;
  m : OPTIONAL measure;
DERIVE
  n : INTEGER := SIZEOF(sides);
  total : REAL := sum(sides);
WHERE
  few : n <= limit;
  sum_ok : total < 20.0;
  first_is_largest : sides[1] >= max_of(sides);
  typed : NOT EXISTS(m) OR ('S.POSITIVE' IN TYPEOF(m)) OR ('S.CODE' IN TYPEOF(m));
END_ENTITY;

ENTITY ball SUBTYPE OF (thing);
  r : positive;
DERIVE
  d : REAL := 2.0 * r;
WHERE
  named_like : NOT EXISTS(SELF\\thing.name) OR (SELF\\thing.name LIKE 'ball*');
  classify_ok : classify(r) <> 'huge';
END_ENTITY;

ENTITY red_ball SUBTYPE OF (ball);
DERIVE
  SELF\\thing.c : colour := colour.red;
WHERE
  is_red : SELF\\thing.c = red;
END_ENTITY;

ENTITY holder;
  item : thing;
  others : OPTIONAL LIST [1:?] OF thing;
WHERE
  not_self : NOT (item IN NVL(others, []));
  used : SIZEOF(USEDIN(item, 'S.HOLDER.ITEM')) >= 1;
  one_ball : SIZEOF(QUERY(o <* NVL(others, []) | 'S.BALL' IN TYPEOF(o))) <= 1;
END_ENTITY;

ENTITY counter;
  n : INTEGER;
WHERE
  fact : factorial(n) < 1000;
  loop_ok : spin(n);
  case_ok : pick(n) <> 'none';
  agg_ops : agg_check(n);
  strings : string_check(n);
END_ENTITY;

ENTITY painted;
  s : shade;
WHERE
  not_dark : s <> dark;
  order : (s < blue) OR (s >= blue);
END_ENTITY;

ENTITY tagged_item;
  code : STRING;
  part : OPTIONAL STRING;
UNIQUE
  ur1 : code, part;
END_ENTITY;

ENTITY special_tagged SUBTYPE OF (tagged_item); END_ENTITY;

ENTITY node;
  children : SET [0:?] OF node;
  path : OPTIONAL LIST [0:?] OF UNIQUE INTEGER;
INVERSE
  parent : SET [0:1] OF node FOR children;
END_ENTITY;

ENTITY owned;
INVERSE
  owner : owner_of FOR target;
END_ENTITY;

ENTITY owner_of;
  target : owned;
END_ENTITY;

RULE single_owned FOR (owned);
LOCAL
  n : INTEGER := 0;
END_LOCAL;
REPEAT i := 1 TO SIZEOF(owned);
  n := n + 1;
END_REPEAT;
WHERE
  one : n <= 1;
END_RULE;

ENTITY sized;
  n : INTEGER;
  values : LIST [1:n] OF INTEGER;
DERIVE
  arr : ARRAY [0:n - 1] OF INTEGER := list_to_array(values, 0, n - 1);
  dim : small := n;
WHERE
  first : arr[0] = values[1];
  last : arr[n - 1] = values[n];
  filled : NOT EXISTS(fill(n)[1]) AND (fill(n)[2] = n) AND (LOINDEX(arr) = 0);
END_ENTITY;

ENTITY pair;
  a : INTEGER;
  b : INTEGER;
DERIVE
  both : ARRAY [1:2] OF INTEGER := list_to_array([a, b, a], 1, 3);
END_ENTITY;

ENTITY broken;
  x : REAL;
DERIVE
  bad : positive := 1.0 / (x - x);
END_ENTITY;

FUNCTION list_to_array (lis : LIST [0:?] OF GENERIC : t; low, u : INTEGER) : ARRAY OF GENERIC : t;
LOCAL
  n : INTEGER;
  res : ARRAY [low:u] OF GENERIC : t;
END_LOCAL;
n := SIZEOF(lis);
IF (n <> (u - low + 1)) THEN
  RETURN (?);
ELSE
  res := [lis[1] : n];
  REPEAT i := 2 TO n;
    res[low + i - 1] := lis[i];
  END_REPEAT;
  RETURN (res);
END_IF;
END_FUNCTION;

FUNCTION fill (n : INTEGER) : ARRAY OF INTEGER;
LOCAL
  a : ARRAY [1:3] OF INTEGER;
END_LOCAL;
a[2] := n;
RETURN (a);
END_FUNCTION;

ENTITY cyc;
  x : INTEGER;
DERIVE
  a : INTEGER := b + 1;
  b : INTEGER := a + 1;
WHERE
  loops : a > 0;
END_ENTITY;

FUNCTION sum (l : LIST OF REAL) : REAL;
LOCAL
  t : REAL := 0.0;
END_LOCAL;
REPEAT i := 1 TO SIZEOF(l);
  t := t + l[i];
END_REPEAT;
RETURN (t);
END_FUNCTION;

FUNCTION max_of (l : LIST OF REAL) : REAL;
LOCAL
  m : REAL := l[1];
END_LOCAL;
REPEAT i := LOINDEX(l) TO HIINDEX(l);
  IF l[i] > m THEN m := l[i]; END_IF;
END_REPEAT;
RETURN (m);
END_FUNCTION;

FUNCTION classify (x : REAL) : STRING;
IF x > 100.0 THEN RETURN ('huge');
ELSE
  IF x > 10.0 THEN RETURN ('big'); END_IF;
END_IF;
RETURN ('normal');
END_FUNCTION;

FUNCTION factorial (n : INTEGER) : INTEGER;
IF n <= 1 THEN RETURN (1); END_IF;
RETURN (n * factorial(n - 1));
END_FUNCTION;

FUNCTION spin (n : INTEGER) : LOGICAL;
LOCAL
  k : INTEGER := 0;
END_LOCAL;
IF n = -1 THEN
  REPEAT WHILE TRUE;
    k := k + 1;
  END_REPEAT;
END_IF;
REPEAT UNTIL k >= 5;
  k := k + 1;
  IF k = 2 THEN SKIP; END_IF;
END_REPEAT;
RETURN (k = 5);
END_FUNCTION;

FUNCTION pick (n : INTEGER) : STRING;
CASE n OF
  1, 2 : RETURN ('small');
  3 : RETURN ('three');
  OTHERWISE : RETURN ('other');
END_CASE;
END_FUNCTION;

FUNCTION agg_check (n : INTEGER) : LOGICAL;
LOCAL
  s : SET OF INTEGER := [1, 2, 2, 3];
  b : BAG OF INTEGER := [1, 2, 2, 3];
  l : LIST OF INTEGER := [];
END_LOCAL;
l := l + 5;
l := 4 + l;
INSERT (l, 7, 0);
REMOVE (l, 3);
RETURN ((SIZEOF(s) = 3) AND (SIZEOF(b) = 4) AND (l[1] = 7) AND (l[2] = 4)
  AND (SIZEOF(l) = 2) AND (SIZEOF(s * [2, 3, 9]) = 2) AND (SIZEOF(s - 1) = 2)
  AND ([1, 2] <= s) AND (s >= [3]) AND (n IN [0, 1, 2, 3, 4, 5, 6, 7, 8, 9])
  AND (SIZEOF(names) = 2) AND VALUE_UNIQUE([1, 2, 3]) AND NOT VALUE_UNIQUE([1, 1])
  AND NOT EXISTS(HIBOUND(s)) AND (ABS(-3) = 3) AND (10 DIV 3 = 3) AND (10 MOD 3 = 1)
  AND (2 ** 10 = 1024) AND (SQRT(16.0) = 4.0) AND {1 <= n <= 9});
END_FUNCTION;

FUNCTION string_check (n : INTEGER) : LOGICAL;
LOCAL
  s : STRING := 'hello';
  bb : BINARY := %1010;
END_LOCAL;
RETURN ((s[1] = 'h') AND (s[2:3] = 'el') AND (LENGTH(s + ' world') = 11)
  AND (VALUE('42') = 42) AND (FORMAT(n, '2I') = ' 5') AND ('abc' < 'abd')
  AND (BLENGTH(%1010) = 4) AND (bb[2] = %0) AND ODD(n) AND NOT ODD(n + 1)
  AND (TYPEOF(n) = ['INTEGER']) AND EXISTS(s) AND NOT EXISTS(?) AND (NVL(?, 3) = 3)
  AND (UNKNOWN OR TRUE) AND NOT (UNKNOWN AND FALSE) AND (s LIKE 'h?l*'));
END_FUNCTION;
END_SCHEMA;";

fn run(data: &str, options: &RuleOptions) -> Vec<(u64, String, bool)> {
    let ir = compile_source(SCHEMA).unwrap();
    let src = format!(
        "ISO-10303-21;HEADER;FILE_DESCRIPTION((''),'2;1');FILE_NAME('','',(''),(''),'','','');\
FILE_SCHEMA(('S'));ENDSEC;DATA;{data}ENDSEC;END-ISO-10303-21;"
    );
    let f = StepFile::open(src.into_bytes(), ReadOptions::default()).unwrap();
    assert!(f.diagnostics.list.is_empty(), "{:?}", f.diagnostics.list);
    let v = ifcforge_step::validate(&f, &ir).unwrap();
    assert!(v.diagnostics.list.is_empty(), "{:?}", v.diagnostics.list);
    let r = check_rules(&f, &ir, options).unwrap();
    let mut out: Vec<(u64, String, bool)> = r
        .failures
        .iter()
        .map(|x| {
            (
                x.id.unwrap_or(0),
                format!("{}.{}", x.declared_in, x.rule),
                matches!(x.outcome, Outcome::Violated),
            )
        })
        .collect();
    out.sort();
    out
}

fn failures(data: &str) -> Vec<(u64, String, bool)> {
    run(data, &RuleOptions::default())
}

fn v(id: u64, rule: &str) -> (u64, String, bool) {
    (id, rule.to_string(), true)
}

fn e(id: u64, rule: &str) -> (u64, String, bool) {
    (id, rule.to_string(), false)
}

#[test]
fn valid_population() {
    let data = "#1=BOX('b',.GREEN.,(5.,2.,1.),POSITIVE(3.));\
#2=BALL('ball one',$,4.);\
#3=RED_BALL('ball red',*,2.);\
#4=HOLDER(#1,(#2));\
#5=HOLDER(#2,$);\
#6=COUNTER(5);\
#7=PAINTED(.GREEN.);\
#8=BOX($,.USERDEFINED.,(1.),CODE('AB12'));";
    let f = failures(data);
    assert!(f.contains(&v(8, "thing.userdefined_needs_name")), "{f:?}");
    assert_eq!(f.len(), 1, "{f:?}");
}

#[test]
fn algorithms_evaluate_to_true() {
    // Every rule of COUNTER holds with TRUE, not UNKNOWN: the functions
    // exercise statements, aggregates, strings and built-ins.
    let ir = compile_source(SCHEMA).unwrap();
    let src = "ISO-10303-21;HEADER;FILE_DESCRIPTION((''),'2;1');FILE_NAME('','',(''),(''),'','','');\
FILE_SCHEMA(('S'));ENDSEC;DATA;#1=COUNTER(5);ENDSEC;END-ISO-10303-21;";
    let f = StepFile::open(src.as_bytes().to_vec(), ReadOptions::default()).unwrap();
    let r = check_rules(&f, &ir, &RuleOptions::default()).unwrap();
    // The five rules of COUNTER and the global rule.
    assert_eq!(r.evaluations, 6);
    assert_eq!(
        (r.unknown, r.violations, r.errors),
        (0, 0, 0),
        "{:?}",
        r.failures
    );
}

#[test]
fn entity_rules_are_violated() {
    let data = "#1=BOX($,$,(1.,2.,3.,4.),$);\
#2=BOX($,$,(9.,9.,9.),$);\
#3=BALL('other',$,200.);\
#4=HOLDER(#3,(#3));\
#5=HOLDER(#3,(#3,#6,#7));\
#6=BALL($,$,1.);\
#7=BALL($,$,1.);\
#8=PAINTED(.DARK.);";
    let f = failures(data);
    let expected = vec![
        v(1, "box.few"),
        v(1, "box.first_is_largest"),
        v(2, "box.sum_ok"),
        v(3, "ball.classify_ok"),
        v(3, "ball.named_like"),
        v(3, "thing.held_once"),
        v(4, "holder.not_self"),
        v(5, "holder.not_self"),
        v(5, "holder.one_ball"),
        v(8, "painted.not_dark"),
    ];
    assert_eq!(f, expected);
}

#[test]
fn type_rules_are_checked_through_alias_chains_and_selects() {
    let data = "#1=BOX($,$,(12.,-1.),$);\
#2=BOX($,$,(1.),POSITIVE(-2.));\
#3=BOX($,$,(1.),CODE('a1'));\
#4=BALL($,$,0.);";
    let f = failures(data);
    let expected = vec![
        v(1, "positive.pos"),
        v(1, "small.max10"),
        v(2, "positive.pos"),
        v(3, "code.form"),
        v(4, "positive.pos"),
    ];
    assert_eq!(f, expected);
}

#[test]
fn derived_redeclaration_and_unknown() {
    // A red ball written with `*`: the derived value is used.
    let f = failures("#1=RED_BALL($,*,1.);");
    assert!(f.is_empty(), "{f:?}");
    // UNKNOWN satisfies a rule: OPTIONAL measure absent.
    let f = failures("#1=BOX($,$,(1.),$);");
    assert!(f.is_empty(), "{f:?}");
}

#[test]
fn runaway_evaluations_end_with_errors() {
    let data = "#1=COUNTER(-1);#2=COUNTER(500);#3=CYC(1);";
    let options = RuleOptions {
        fuel: 100_000,
        ..RuleOptions::default()
    };
    let f = run(data, &options);
    assert!(f.contains(&e(1, "counter.loop_ok")), "{f:?}");
    assert!(f.contains(&e(2, "counter.fact")), "{f:?}");
    assert!(f.contains(&e(3, "cyc.loops")), "{f:?}");
}

#[test]
fn deep_recursion_does_not_overflow_the_stack() {
    // Run on a small stack, as test threads and wasm have.
    let h = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(|| run("#1=COUNTER(100000);#2=CYC(1);", &RuleOptions::default()))
        .unwrap();
    let f = h.join().unwrap();
    assert!(f.contains(&e(1, "counter.fact")), "{f:?}");
    assert!(f.contains(&e(2, "cyc.loops")), "{f:?}");
}

#[test]
fn unique_rules_span_subtypes_and_skip_indeterminate_values() {
    let data = "#1=TAGGED_ITEM('a','x');\
#2=TAGGED_ITEM('a','y');\
#3=SPECIAL_TAGGED('a','x');\
#4=TAGGED_ITEM('a',$);\
#5=TAGGED_ITEM('a',$);\
#6=TAGGED_ITEM('b','x');";
    assert_eq!(failures(data), vec![v(3, "tagged_item.ur1")]);
}

#[test]
fn unique_rules_on_many_instances() {
    // Enough instances for hash collisions to be irrelevant, one duplicate.
    let mut data = String::new();
    for i in 1..=3000 {
        data.push_str(&format!("#{i}=TAGGED_ITEM('c{}',$);", i % 2999));
    }
    data.push_str("#5000=TAGGED_ITEM('x','1');#5001=TAGGED_ITEM('x','1');");
    let f = failures(&data);
    assert_eq!(f, vec![v(5001, "tagged_item.ur1")]);
}

#[test]
fn inverse_cardinalities_and_unique_elements() {
    let data = "#1=NODE((#2,#3),$);\
#2=NODE((),(1,2,1));\
#3=NODE((),$);\
#4=NODE((#3),$);\
#5=NODE((#2,#2),$);\
#6=OWNED();\
#7=OWNED();\
#8=OWNER_OF(#7);";
    let f = failures(data);
    let expected = vec![
        (0, "single_owned.one".to_string(), true),
        v(2, "node.parent"),
        v(2, "node.path"),
        v(3, "node.parent"),
        v(5, "node.children"),
        v(6, "owned.owner"),
    ];
    assert_eq!(f, expected);
}

#[test]
fn derived_values_and_bounds_depending_on_values() {
    let data = "#1=SIZED(3,(10,20,30));\
#2=SIZED(12,(1,2,3,4,5,6,7,8,9,10,11,12));\
#3=SIZED(2,(1,2,3));\
#4=PAIR(1,2);\
#5=BROKEN(1.);";
    let f = failures(data);
    let expected = vec![
        v(2, "small.max10"),
        v(3, "sized.values"),
        v(4, "pair.both"),
        e(5, "broken.bad"),
    ];
    assert_eq!(f, expected);
}
