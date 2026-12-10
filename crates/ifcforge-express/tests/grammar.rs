// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Grammar constructs of ISO 10303-11 that the IFC schemas do not use.

use ifcforge_express::ast::*;
use ifcforge_express::parse;

const FULL: &str = r#"
SCHEMA geometry '{ iso standard 10303 part(42) version(1) }';
USE FROM support_schema (label, length_measure AS len);
REFERENCE FROM other_schema;
CONSTANT
  origin : point := point(0.0, 0.0);
  max_n : INTEGER := 2 ** 8;
END_CONSTANT;

TYPE colour = EXTENSIBLE ENUMERATION OF (red, green);
END_TYPE;
TYPE more_colour = ENUMERATION BASED_ON colour WITH (blue);
END_TYPE;
TYPE anything = EXTENSIBLE GENERIC_ENTITY SELECT;
END_TYPE;
TYPE some = SELECT BASED_ON anything WITH (point);
END_TYPE;
TYPE code = STRING(8) FIXED;
WHERE
  wr1 : SELF LIKE 'AA###';
END_TYPE;
TYPE matrix = ARRAY [1:3] OF OPTIONAL UNIQUE LIST [0:?] OF UNIQUE REAL(6);
END_TYPE;

ENTITY point
  ABSTRACT SUPERTYPE OF (ONEOF(cartesian, polar) ANDOR tagged);
  x, y : REAL;
DERIVE
  r : REAL := SQRT(x ** 2 + y ** 2);
UNIQUE
  ur1 : x, y;
WHERE
  wr1 : {-1.0E3 <= x < 1.0E3};
END_ENTITY;

ENTITY tagged SUBTYPE OF (point);
  SELF\point.x RENAMED px : INTEGER;
  tag : OPTIONAL BINARY(16);
INVERSE
  owners : SET [0:?] OF owner FOR items;
END_ENTITY;

SUBTYPE_CONSTRAINT sc1 FOR point;
  ABSTRACT SUPERTYPE;
  TOTAL_OVER (cartesian, polar);
  ONEOF(cartesian, polar);
END_SUBTYPE_CONSTRAINT;

FUNCTION f(a, b : INTEGER; s : AGGREGATE:t OF GENERIC:t) : LOGICAL;
  LOCAL
    i : INTEGER := 0;
    res : LIST OF GENERIC:t := [];
  END_LOCAL;
  REPEAT i := 1 TO SIZEOF(s) BY 2 WHILE i < 10 UNTIL FALSE;
    IF s[i] :=: ? THEN SKIP; ELSE ESCAPE; END_IF;
  END_REPEAT;
  CASE a OF
    1, 2 : RETURN (TRUE);
    3 : BEGIN res := res + s[1:2]; END;
    OTHERWISE : ;
  END_CASE;
  ALIAS q FOR s[1].x;
    q := q * PI / CONST_E;
  END_ALIAS;
  RETURN (SIZEOF(QUERY(e <* s | e.x <> 0 AND NOT (e IN res))) = 0
    XOR (a DIV b MOD 2 = 1) OR ("0000263A" = '''') AND (%0101 :<>: %1));
END_FUNCTION;

PROCEDURE p(VAR l : LIST OF INTEGER; v : INTEGER);
  INSERT(l, v, 0);
  f(1, 2, l);
END_PROCEDURE;

RULE r1 FOR (point, tagged);
  LOCAL n : INTEGER; END_LOCAL;
  n := SIZEOF(point);
WHERE
  wr1 : n >= 0;
END_RULE;
END_SCHEMA;
"#;

#[test]
fn parses_full_grammar_sample() {
    let syntax = parse(FULL).unwrap_or_else(|e| panic!("{}", e.display_with(FULL)));
    let s = &syntax.schemas[0];
    assert_eq!(
        s.version.as_deref(),
        Some("{ iso standard 10303 part(42) version(1) }")
    );
    assert_eq!(s.interfaces.len(), 2);
    assert_eq!(
        s.interfaces[0].items.as_ref().unwrap()[1]
            .rename
            .as_ref()
            .unwrap()
            .name,
        "len"
    );
    assert!(s.interfaces[1].items.is_none());
    assert_eq!(s.constants.len(), 2);

    let find = |name: &str| {
        s.declarations
            .iter()
            .find(|d| d.name().eq_ignore_case(name))
            .unwrap()
    };

    let Declaration::Type(t) = find("more_colour") else {
        panic!()
    };
    let TypeSpec::Enumeration(e) = &t.underlying else {
        panic!()
    };
    assert_eq!(e.based_on.as_ref().unwrap().name, "colour");
    assert_eq!(e.items[0].name, "blue");

    let Declaration::Type(t) = find("anything") else {
        panic!()
    };
    let TypeSpec::Select(sel) = &t.underlying else {
        panic!()
    };
    assert!(sel.extensible && sel.generic_entity && sel.items.is_empty());

    let Declaration::Type(t) = find("matrix") else {
        panic!()
    };
    let TypeSpec::Aggregation(a) = &t.underlying else {
        panic!()
    };
    assert!(a.optional && a.unique && a.kind == AggregationKind::Array);

    let Declaration::Entity(p) = find("point") else {
        panic!()
    };
    assert!(matches!(
        &p.supertype,
        Some(SupertypeConstraint::AbstractSupertype(Some(SupertypeExpr::AndOr(v)))) if v.len() == 2
    ));
    assert_eq!(p.explicit.len(), 2);
    assert_eq!(p.unique[0].label.as_ref().unwrap().name, "ur1");

    let Declaration::Entity(t) = find("tagged") else {
        panic!()
    };
    assert!(matches!(
        &t.explicit[0].name,
        AttributeName::Redeclared { renamed: Some(r), .. } if r.name == "px"
    ));
    assert!(t.explicit[1].optional);

    let Declaration::SubtypeConstraint(c) = find("sc1") else {
        panic!()
    };
    assert!(c.abstract_supertype && c.total_over.len() == 2 && c.expr.is_some());

    let Declaration::Function(f) = find("f") else {
        panic!()
    };
    assert_eq!(f.params.len(), 2);
    assert_eq!(f.head.locals.len(), 2);
    assert_eq!(f.body.len(), 4);

    let Declaration::Procedure(p) = find("p") else {
        panic!()
    };
    assert!(p.params[0].var && !p.params[1].var);
    assert!(
        matches!(&p.body[0], Stmt::Call { procedure, args } if procedure.name == "INSERT" && args.len() == 3)
    );

    let Declaration::Rule(r) = find("r1") else {
        panic!()
    };
    assert_eq!(r.entities.len(), 2);
    assert_eq!(r.where_rules.len(), 1);
}

#[test]
fn operator_precedence() {
    let src = "SCHEMA s; CONSTANT c : LOGICAL := 1 + 2 * 3 ** 2 = 19 ; END_CONSTANT; END_SCHEMA;";
    let syntax = parse(src).unwrap();
    let ExprKind::Binary {
        op: BinaryOp::Eq,
        lhs,
        ..
    } = &syntax.schemas[0].constants[0].value.kind
    else {
        panic!("relational operator must bind loosest")
    };
    let ExprKind::Binary {
        op: BinaryOp::Add,
        rhs,
        ..
    } = &lhs.kind
    else {
        panic!()
    };
    let ExprKind::Binary {
        op: BinaryOp::Mul,
        rhs,
        ..
    } = &rhs.kind
    else {
        panic!()
    };
    assert!(matches!(
        &rhs.kind,
        ExprKind::Binary {
            op: BinaryOp::Pow,
            ..
        }
    ));
}

#[test]
fn reports_position_of_errors() {
    let src = "SCHEMA s;\nENTITY e;\n  a : ;\nEND_ENTITY;\nEND_SCHEMA;";
    let err = parse(src).unwrap_err();
    assert_eq!(err.display_with(src), "3:7: expected type, found ';'");
}

#[test]
fn array_bounds_are_mandatory_in_declarations() {
    assert!(parse("SCHEMA s; TYPE t = ARRAY OF REAL; END_TYPE; END_SCHEMA;").is_err());
}

#[test]
fn ast_round_trips_through_json() {
    let syntax = parse(FULL).unwrap();
    let json = serde_json_roundtrip(&syntax);
    assert_eq!(json, serde_json_roundtrip(&json));
}

fn serde_json_roundtrip(s: &Syntax) -> Syntax {
    // serde_json is a dev-dependency only for this test.
    let text = serde_json::to_string(s).unwrap();
    serde_json::from_str(&text).unwrap()
}

#[test]
fn lenient_mode_accepts_known_deviations() {
    use ifcforge_express::{ParseOptions, parse_with};
    let src = "SCHEMA s;
      TYPE e = ENUMERATION OF (a, b,
        ,c); END_TYPE;
      ENTITY clothoid; PI : REAL; END_ENTITY;
      ENTITY p; INVERSE r : SET [:?] OF q FOR x; END_ENTITY;
      ENTITY q; x : p; END_ENTITY;
      END_SCHEMA;";
    assert!(parse(src).is_err(), "strict mode must reject deviations");
    let parsed = parse_with(src, ParseOptions { lenient: true }).unwrap();
    let msgs: Vec<_> = parsed.warnings.iter().map(|w| w.message.as_str()).collect();
    assert_eq!(
        msgs,
        [
            "empty item in list",
            "reserved word 'PI' used as an identifier",
            "missing lower bound, assuming 0"
        ]
    );
    let s = &parsed.syntax.schemas[0];
    let Declaration::Type(t) = &s.declarations[0] else {
        panic!()
    };
    let TypeSpec::Enumeration(e) = &t.underlying else {
        panic!()
    };
    assert_eq!(e.items.len(), 3);
}

#[test]
fn lenient_mode_accepts_where_clause_without_keyword() {
    use ifcforge_express::{ParseOptions, parse_with};
    let src = "SCHEMA s;
      ENTITY a; x : INTEGER;
        WR1 : x > 0;
      END_ENTITY;
      END_SCHEMA;";
    assert!(parse(src).is_err());
    let parsed = parse_with(src, ParseOptions { lenient: true }).unwrap();
    assert_eq!(
        parsed.warnings[0].message,
        "domain rules without WHERE keyword"
    );
    let Declaration::Entity(e) = &parsed.syntax.schemas[0].declarations[0] else {
        panic!()
    };
    assert_eq!(e.explicit.len(), 1);
    assert_eq!(e.where_rules.len(), 1);
}
