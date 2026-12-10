// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

use ifcforge_schema::{CompileError, Underlying, compile_source};

fn errors(src: &str) -> Vec<String> {
    match compile_source(src) {
        Err(CompileError::Semantic(d)) => d.into_iter().map(|d| d.message).collect(),
        Err(e) => panic!("unexpected error: {e:?}"),
        Ok(_) => Vec::new(),
    }
}

fn names(ir: &ifcforge_schema::SchemaIr, entity: &str) -> Vec<String> {
    ir.entity_by_name(entity)
        .unwrap()
        .layout
        .iter()
        .map(|s| {
            if s.derived {
                format!("*{}", s.name)
            } else {
                s.name.clone()
            }
        })
        .collect()
}

#[test]
fn diamond_inheritance_keeps_one_copy() {
    let ir = compile_source(
        "SCHEMA s;
         ENTITY a; x : INTEGER; END_ENTITY;
         ENTITY b SUBTYPE OF (a); y : INTEGER; END_ENTITY;
         ENTITY c SUBTYPE OF (a); z : INTEGER; END_ENTITY;
         ENTITY d SUBTYPE OF (b, c); w : INTEGER; END_ENTITY;
         END_SCHEMA;",
    )
    .unwrap();
    assert_eq!(names(&ir, "d"), ["x", "y", "z", "w"]);
}

#[test]
fn redeclaration_rename_and_derive() {
    let ir = compile_source(
        "SCHEMA s;
         ENTITY a; x : NUMBER; y : OPTIONAL REAL; END_ENTITY;
         ENTITY b SUBTYPE OF (a);
           SELF\\a.x RENAMED count : INTEGER;
         DERIVE
           SELF\\a.y : REAL := 1.0;
         END_ENTITY;
         ENTITY c SUBTYPE OF (b); END_ENTITY;
         END_SCHEMA;",
    )
    .unwrap();
    assert_eq!(names(&ir, "b"), ["count", "*y"]);
    assert_eq!(
        names(&ir, "c"),
        ["count", "*y"],
        "redeclarations are inherited"
    );
    let b = ir.entity_by_name("b").unwrap();
    assert_eq!(b.explicit[0].redeclares.as_ref().unwrap().attribute, "x");
    assert_eq!(b.layout[0].ty, ifcforge_schema::TypeRef::Integer);
}

#[test]
fn enumeration_extension_and_alias_chain() {
    let ir = compile_source(
        "SCHEMA s;
         TYPE base = EXTENSIBLE ENUMERATION OF (a, b); END_TYPE;
         TYPE ext = ENUMERATION BASED_ON base WITH (c); END_TYPE;
         TYPE l1 = l2; END_TYPE;
         TYPE l2 = REAL; END_TYPE;
         END_SCHEMA;",
    )
    .unwrap();
    let Underlying::Enumeration { all_items, .. } = &ir.type_by_name("ext").unwrap().underlying
    else {
        panic!()
    };
    assert_eq!(all_items, &["a", "b", "c"]);
    let Underlying::Alias { ultimate, .. } = &ir.type_by_name("l1").unwrap().underlying else {
        panic!()
    };
    assert_eq!(
        ultimate,
        &ifcforge_schema::TypeRef::Real { precision: None }
    );
}

#[test]
fn bounds_use_constants() {
    let ir = compile_source(
        "SCHEMA s;
         CONSTANT n : INTEGER := 3; END_CONSTANT;
         TYPE v = LIST [1:n * 2] OF REAL; END_TYPE;
         END_SCHEMA;",
    )
    .unwrap();
    let Underlying::Alias {
        ty: ifcforge_schema::TypeRef::Aggregation(a),
        ..
    } = &ir.type_by_name("v").unwrap().underlying
    else {
        panic!()
    };
    assert_eq!(
        (a.lower.clone(), a.upper.clone()),
        (
            ifcforge_schema::Bound::Fixed(1),
            ifcforge_schema::Bound::Fixed(6)
        )
    );
}

#[test]
fn reports_semantic_errors() {
    let errs = errors(
        "SCHEMA s;
         TYPE t = missing; END_TYPE;
         ENTITY a SUBTYPE OF (b); x : INTEGER; END_ENTITY;
         ENTITY b SUBTYPE OF (a); END_ENTITY;
         ENTITY c; x : t; x2 : INTEGER;
         INVERSE inv : SET OF a FOR nope;
         UNIQUE u : zz;
         END_ENTITY;
         ENTITY d SUBTYPE OF (c); SELF\\a.x : REAL; x2 : REAL; END_ENTITY;
         ENTITY dup; END_ENTITY;
         ENTITY DUP; END_ENTITY;
         END_SCHEMA;",
    );
    let expect = [
        "unknown type 'missing'",
        "inherits from itself",
        "has no explicit attribute 'nope'",
        "unknown attribute 'zz'",
        "'a' is not a supertype",
        "already inherited",
        "declared more than once",
    ];
    for e in expect {
        assert!(
            errs.iter().any(|m| m.contains(e)),
            "missing error {e:?} in {errs:#?}"
        );
    }
}

#[test]
fn inverse_must_point_back() {
    let errs = errors(
        "SCHEMA s;
         ENTITY a; INVERSE r : SET OF b FOR target; END_ENTITY;
         ENTITY b; target : c; END_ENTITY;
         ENTITY c; END_ENTITY;
         END_SCHEMA;",
    );
    assert!(
        errs.iter().any(|m| m.contains("cannot refer to 'a'")),
        "{errs:?}"
    );
}

#[test]
fn redeclarations_must_specialize() {
    let src = "SCHEMA s;
      TYPE len = REAL; END_TYPE;
      TYPE poslen = len; END_TYPE;
      TYPE e = ENUMERATION OF (a, b); END_TYPE;
      TYPE sel = SELECT (p, len); END_TYPE;
      ENTITY p; END_ENTITY;
      ENTITY q SUBTYPE OF (p); END_ENTITY;
      ENTITY base;
        n : NUMBER; r : REAL; l : LOGICAL; o : OPTIONAL p;
        m : p; v : len; s : sel; t : sel;
        agg : LIST [1:?] OF p; bg : BAG [0:5] OF p; x : INTEGER;
      END_ENTITY;
      ENTITY good SUBTYPE OF (base);
        SELF\\base.n : INTEGER; SELF\\base.r : INTEGER; SELF\\base.l : BOOLEAN;
        SELF\\base.o : q; SELF\\base.m : q; SELF\\base.v : poslen;
        SELF\\base.s : q; SELF\\base.t : len;
        SELF\\base.agg : LIST [2:3] OF UNIQUE q; SELF\\base.bg : SET [1:5] OF q;
      DERIVE
        SELF\\base.x : INTEGER := 1;
      END_ENTITY;
      ENTITY bad SUBTYPE OF (base);
        SELF\\base.n : STRING; SELF\\base.l : OPTIONAL BOOLEAN;
        SELF\\base.m : base; SELF\\base.v : REAL; SELF\\base.s : e;
        SELF\\base.agg : SET [1:?] OF p; SELF\\base.bg : BAG [0:9] OF p;
      DERIVE
        SELF\\base.r : NUMBER := 1;
      END_ENTITY;
      END_SCHEMA;";
    let errs = errors(src);
    let expected = [
        "redeclared type of 'n' (STRING) is not a specialization of the inherited type (NUMBER)",
        "'l' is mandatory in the supertype and cannot be redeclared OPTIONAL",
        "redeclared type of 'm' (base) is not a specialization of the inherited type (p)",
        "redeclared type of 'v' (REAL) is not a specialization of the inherited type (len)",
        "redeclared type of 's' (e) is not a specialization of the inherited type (sel)",
        "redeclared type of 'agg' (SET OF P) is not a specialization of the inherited type (LIST OF P)",
        "redeclared type of 'bg' (BAG OF P) is not a specialization of the inherited type (BAG OF P)",
        "redeclared type of 'r' (NUMBER) is not a specialization of the inherited type (REAL)",
    ];
    assert_eq!(errs, expected);
}

#[test]
fn inverse_redeclarations_must_narrow() {
    let src = "SCHEMA s;
      ENTITY r; target : a; END_ENTITY;
      ENTITY r2 SUBTYPE OF (r); END_ENTITY;
      ENTITY a; INVERSE refs : SET [0:?] OF r FOR target; END_ENTITY;
      ENTITY ok SUBTYPE OF (a); INVERSE SELF\\a.refs : SET [1:1] OF r2 FOR target; END_ENTITY;
      ENTITY ko SUBTYPE OF (a); INVERSE SELF\\a.refs : BAG [0:?] OF r FOR target; END_ENTITY;
      END_SCHEMA;";
    assert_eq!(
        errors(src),
        ["redeclared inverse 'refs' does not narrow the inherited one"]
    );
}

#[test]
fn names_in_expressions_are_resolved() {
    let src = "SCHEMA s;
      CONSTANT k : INTEGER := 3; END_CONSTANT;
      TYPE color = ENUMERATION OF (red, green); END_TYPE;
      TYPE pos = INTEGER; WHERE ok : SELF > 0; bad : SELF > nope; END_TYPE;
      ENTITY pt; x : REAL; c : color; END_ENTITY;
      ENTITY pt3 SUBTYPE OF (pt); z : REAL; END_ENTITY;
      ENTITY line; a : pt; b : pt;
      DERIVE len : REAL := dist(a, b);
      WHERE
        w1 : (c1 = color.red) AND (k > 0) AND EXISTS(a.x) AND EXISTS(a.z);
        w2 : a.y > 0;
        w3 : c1 = color.blue;
        w4 : SIZEOF(QUERY(p <* [a, b] | p.x > 0)) = 2;
        w5 : SELF\\pt.x > 0;
        w6 : dist(a) > 0;
        w7 : missing(a) > 0;
        w8 : SIZEOF(a, b) = 0;
      END_ENTITY;
      FUNCTION dist (p, q : pt) : REAL;
        LOCAL d : REAL := 0; END_LOCAL;
        REPEAT i := 1 TO k;
          d := d + i;
        END_REPEAT;
        ALIAS v FOR p; d := d + v.x + v.w; END_ALIAS;
        INSERT(d, 1);
        RETURN (d + r);
      END_FUNCTION;
      RULE r1 FOR (pt);
      WHERE single : SIZEOF(QUERY(e <* pt | e.x > 0)) = 1;
      END_RULE;
      END_SCHEMA;";
    let errs = errors(src);
    let expected = [
        "unknown name 'nope'",
        "unknown name 'c1'",
        "'pt' has no attribute 'y'",
        "unknown name 'c1'",
        "'blue' is not an item of 'color'",
        "'pt' is not a supertype of 'line'",
        "'dist' takes 2 arguments, 1 given",
        "unknown function 'missing'",
        "'SIZEOF' takes 1 argument, 2 given",
        "'pt' has no attribute 'w'",
        "'INSERT' takes 3 arguments, 2 given",
        "unknown name 'r'",
    ];
    assert_eq!(errs, expected);
}

#[test]
fn subtype_constraints_are_validated() {
    let ok = "SCHEMA s;
      ENTITY person; END_ENTITY;
      ENTITY male SUBTYPE OF (person); END_ENTITY;
      ENTITY female SUBTYPE OF (person); END_ENTITY;
      ENTITY employee SUBTYPE OF (person); END_ENTITY;
      SUBTYPE_CONSTRAINT sex FOR person;
        ABSTRACT SUPERTYPE;
        TOTAL_OVER (male, female);
        ONEOF (male, female) ANDOR employee;
      END_SUBTYPE_CONSTRAINT;
      END_SCHEMA;";
    let ir = compile_source(ok).unwrap();
    assert!(ir.entity_by_name("person").unwrap().is_abstract);
    let sc = &ir.subtype_constraints[0];
    assert_eq!(sc.total_over.len(), 2);
    assert!(sc.expr.is_some());

    let bad = "SCHEMA s;
      ENTITY person; END_ENTITY;
      ENTITY male SUBTYPE OF (person); END_ENTITY;
      ENTITY robot; END_ENTITY;
      SUBTYPE_CONSTRAINT c1 FOR person;
        TOTAL_OVER (male, male, robot, person);
        ONEOF (male, robot);
      END_SUBTYPE_CONSTRAINT;
      SUBTYPE_CONSTRAINT c2 FOR nobody; END_SUBTYPE_CONSTRAINT;
      END_SCHEMA;";
    assert_eq!(
        errors(bad),
        [
            "'male' is listed twice in TOTAL_OVER",
            "'robot' is not a subtype of 'person'",
            "'person' is not a subtype of 'person'",
            "'robot' is not a subtype of 'person'",
            "unknown entity 'nobody'",
        ]
    );
}

/// One case per static rule of ISO 10303-11: each source must fail with
/// exactly the given messages.
#[test]
fn static_rules_of_iso_10303_11() {
    let cases: &[(&str, &[&str])] = &[
        // 9.2.1: attribute names are unique within an entity and its supertypes.
        (
            "ENTITY a; x : INTEGER; DERIVE x : INTEGER := 1; END_ENTITY;",
            &["attribute 'x' is declared more than once"],
        ),
        (
            "ENTITY a; x : INTEGER; x : REAL; END_ENTITY;",
            &["attribute 'x' is declared more than once"],
        ),
        (
            "ENTITY b; r : a; END_ENTITY;
             ENTITY a; INVERSE i : SET OF b FOR r; i : SET OF b FOR r; END_ENTITY;",
            &["attribute 'i' is declared more than once"],
        ),
        (
            "ENTITY a; x : INTEGER; END_ENTITY;
             ENTITY b SUBTYPE OF (a); DERIVE x : INTEGER := 1; END_ENTITY;",
            &["attribute 'x' is already inherited; use SELF\\ to redeclare it"],
        ),
        (
            "ENTITY a; DERIVE x : INTEGER := 1; END_ENTITY;
             ENTITY b SUBTYPE OF (a); x : INTEGER; END_ENTITY;",
            &["attribute 'x' is already inherited; use SELF\\ to redeclare it"],
        ),
        // 8.4: items of enumerations and selects are distinct.
        (
            "TYPE e = ENUMERATION OF (x, y, X); END_TYPE;",
            &["'X' is listed twice in the enumeration"],
        ),
        (
            "ENTITY a; END_ENTITY; TYPE s2 = SELECT (a, a); END_TYPE;",
            &["'a' is listed twice in the select"],
        ),
        // 9.2.5: supertype expressions list each subtype once.
        (
            "ENTITY a SUPERTYPE OF (ONEOF(b, b)); END_ENTITY; ENTITY b SUBTYPE OF (a); END_ENTITY;",
            &["'b' is listed twice in the supertype expression"],
        ),
        // 10: a name is declared once per scope.
        (
            "FUNCTION f (x : INTEGER) : INTEGER; LOCAL x : REAL; END_LOCAL; RETURN (1); END_FUNCTION;",
            &["'x' is declared more than once in this scope"],
        ),
        // 13.6, 13.11: ESCAPE and SKIP only inside REPEAT.
        (
            "FUNCTION f : INTEGER; ESCAPE; SKIP; RETURN (1); END_FUNCTION;",
            &[
                "ESCAPE is only allowed inside REPEAT",
                "SKIP is only allowed inside REPEAT",
            ],
        ),
        // 13.10: RETURN gives a value exactly in functions.
        (
            "PROCEDURE p; RETURN (1); END_PROCEDURE;",
            &["RETURN in a procedure cannot give a value"],
        ),
        (
            "FUNCTION f : INTEGER; RETURN; END_FUNCTION;",
            &["RETURN in a function must give a value"],
        ),
        // 13.3: only variables can be assigned.
        (
            "CONSTANT k : INTEGER := 1; END_CONSTANT;
             ENTITY e; END_ENTITY;
             FUNCTION f : INTEGER; k := 2; e := 3; RETURN (k); END_FUNCTION;",
            &[
                "cannot assign to constant 'k'",
                "cannot assign to 'e': not a variable",
            ],
        ),
        // 8.2: aggregate bounds.
        (
            "ENTITY a; v : ARRAY [5:1] OF INTEGER; END_ENTITY;",
            &["upper bound 1 is less than lower bound 5"],
        ),
        (
            "ENTITY a; v : ARRAY [1:?] OF INTEGER; END_ENTITY;",
            &["ARRAY bounds must be finite"],
        ),
        (
            "ENTITY a; v : LIST [-1:3] OF INTEGER; END_ENTITY;",
            &["lower bound -1 is negative"],
        ),
        // 9.4: constants are not circular; constant arithmetic succeeds.
        (
            "CONSTANT a : INTEGER := b; b : INTEGER := a; END_CONSTANT;",
            &[
                "constant 'a' is defined in terms of itself",
                "constant 'b' is defined in terms of itself",
            ],
        ),
        (
            "CONSTANT a : INTEGER := 1 DIV 0; END_CONSTANT;
             ENTITY e; v : LIST [1:a] OF INTEGER; END_ENTITY;",
            &["constant 'a': division by zero"],
        ),
        // 8.5: generalized types only for algorithm parameters.
        (
            "ENTITY a; x : GENERIC; END_ENTITY;",
            &["GENERIC is only allowed for parameters of functions and procedures"],
        ),
    ];
    for (body, expected) in cases {
        let src = format!("SCHEMA s;\n{body}\nEND_SCHEMA;");
        assert_eq!(&errors(&src), expected, "for: {body}");
    }

    // Valid counterparts are accepted.
    let ok = "SCHEMA s;
      FUNCTION f (p : INTEGER) : INTEGER;
        LOCAL v : LIST [0:?] OF INTEGER; END_LOCAL;
        REPEAT i := 1 TO 2; IF i = 1 THEN SKIP; END_IF; ESCAPE; END_REPEAT;
        v[1] := p; p := 2;
        RETURN (p);
      END_FUNCTION;
      PROCEDURE q (VAR r : INTEGER); r := 1; RETURN; END_PROCEDURE;
      ENTITY a; v : ARRAY [-2:2] OF INTEGER; END_ENTITY;
      END_SCHEMA;";
    assert_eq!(errors(ok), Vec::<String>::new());
}

/// ISO 10303-11, clause 12: operands, conditions, assignments and results.
#[test]
fn expressions_are_type_checked() {
    let cases: &[(&str, &[&str])] = &[
        (
            "ENTITY a; x : REAL; WHERE w : x + 'm' > 0; END_ENTITY;",
            &["'+' cannot be applied to REAL and STRING"],
        ),
        (
            "ENTITY a; x : OPTIONAL REAL; WHERE w : NOT EXISTS(x) AND x <> 0.0; END_ENTITY;",
            // `AND` binds tighter than `<>`.
            &[
                "'<>' cannot be applied to LOGICAL and REAL",
                "'AND' cannot be applied to LOGICAL and REAL",
            ],
        ),
        (
            "ENTITY a; x : INTEGER; WHERE w : x; END_ENTITY;",
            &["a condition must be LOGICAL, found INTEGER"],
        ),
        (
            "ENTITY a; x : STRING; WHERE w : x IN 'abc'; END_ENTITY;",
            &["'IN' needs an aggregate, found STRING"],
        ),
        (
            "ENTITY a; x : INTEGER; WHERE w : x LIKE 'a#'; END_ENTITY;",
            &["'LIKE' cannot be applied to INTEGER and STRING"],
        ),
        (
            "ENTITY a; x : BOOLEAN; WHERE w : -x > 0; END_ENTITY;",
            &["unary '-' needs a number, found LOGICAL"],
        ),
        (
            "ENTITY a; x : STRING; WHERE w : NOT x; END_ENTITY;",
            &["'NOT' needs a LOGICAL, found STRING"],
        ),
        (
            "ENTITY a; x : STRING; WHERE w : x MOD 2 = 0; END_ENTITY;",
            &["'MOD' needs a number, found STRING"],
        ),
        (
            "ENTITY a; x : INTEGER; DERIVE d : STRING := x * 2; END_ENTITY;",
            &["INTEGER cannot be used as derived attribute of type STRING"],
        ),
        (
            "FUNCTION f (r : REAL) : INTEGER; LOCAL i : INTEGER := r; END_LOCAL; i := r / 2; RETURN ('x'); END_FUNCTION;",
            &[
                "REAL cannot be used as variable of type INTEGER",
                "REAL cannot be used as variable of type INTEGER",
                "STRING cannot be used as function result of type INTEGER",
            ],
        ),
        (
            "FUNCTION f (s : SET OF INTEGER) : BOOLEAN; IF SIZEOF(s) THEN RETURN (TRUE); END_IF; RETURN (FALSE); END_FUNCTION;",
            &["a condition must be LOGICAL, found INTEGER"],
        ),
    ];
    for (body, expected) in cases {
        let src = format!("SCHEMA s;\n{body}\nEND_SCHEMA;");
        assert_eq!(&errors(&src), expected, "for: {body}");
    }

    // Valid expressions, including those resolved only at run time.
    let ok = "SCHEMA s;
      TYPE len = REAL; END_TYPE;
      TYPE val = SELECT (len, lbl); END_TYPE;
      TYPE lbl = STRING; END_TYPE;
      TYPE dir = ENUMERATION OF (up, down); END_TYPE;
      ENTITY a;
        x : len; n : INTEGER; s : SET [0:?] OF a; v : val; d : dir; t : STRING;
      DERIVE
        r : REAL := x * n + 1;
        m : INTEGER := n DIV 2 + SIZEOF(s);
        c : STRING := t + 'x' + t[1:2];
      WHERE
        w1 : (x > 0) AND (n <> 1) OR NOT EXISTS(v);
        w2 : s <= s + [SELF] - s * s;
        w3 : (d = dir.up) XOR ('S.A' IN TYPEOF(SELF)) AND (t LIKE 'a*');
        w4 : {0 < x <= 10.0} AND (v = v) AND (SELF :=: SELF);
        w5 : SIZEOF(QUERY(e <* s | e.n > 0)) >= 0;
        w6 : ABS(-x) ** 2 / 3 >= 0;
      END_ENTITY;
      FUNCTION f (g : GENERIC; r : REAL) : NUMBER;
        LOCAL i : INTEGER := 1; e : REAL := i; END_LOCAL;
        REPEAT k := 1 TO 3 WHILE g <> ?; e := e + k * r; END_REPEAT;
        RETURN (i + e);
      END_FUNCTION;
      END_SCHEMA;";
    assert_eq!(errors(ok), Vec::<String>::new());
}
