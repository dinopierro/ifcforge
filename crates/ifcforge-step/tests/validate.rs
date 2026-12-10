// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Instances checked against a compiled schema.

use ifcforge_schema::compile_source;
use ifcforge_step::{ReadOptions, Severity, StepFile, validate};

const SCHEMA: &str = "SCHEMA s;
TYPE label = STRING(5); END_TYPE;
TYPE len = REAL; END_TYPE;
TYPE kind = ENUMERATION OF (a, b); END_TYPE;
TYPE val = SELECT (label, len, thing); END_TYPE;
TYPE code = BINARY(8) FIXED; END_TYPE;
ENTITY thing ABSTRACT SUPERTYPE OF (ONEOF(box, ball));
  name : OPTIONAL label;
  k : kind;
END_ENTITY;
ENTITY box SUBTYPE OF (thing);
  sides : LIST [2:3] OF len;
  v : val;
  flag : BOOLEAN;
  c : OPTIONAL code;
  n : INTEGER;
END_ENTITY;
ENTITY ball SUBTYPE OF (thing);
  r : len;
END_ENTITY;
ENTITY red_ball SUBTYPE OF (ball);
DERIVE
  SELF\\thing.name : label := 'red';
END_ENTITY;
ENTITY holder;
  item : thing;
END_ENTITY;
ENTITY tag; END_ENTITY;
ENTITY tagged SUBTYPE OF (tag); t : STRING; END_ENTITY;
END_SCHEMA;";

fn check(data: &str) -> Vec<(Severity, String)> {
    let ir = compile_source(SCHEMA).unwrap();
    let src = format!(
        "ISO-10303-21;HEADER;FILE_DESCRIPTION((''),'2;1');FILE_NAME('','',(''),(''),'','','');\
FILE_SCHEMA(('S'));ENDSEC;DATA;{data}ENDSEC;END-ISO-10303-21;"
    );
    let f = StepFile::open(src.into_bytes(), ReadOptions::default()).unwrap();
    assert!(f.diagnostics.list.is_empty(), "{:?}", f.diagnostics.list);
    let v = validate(&f, &ir).unwrap();
    let mut out: Vec<(Severity, String)> = v
        .diagnostics
        .list
        .into_iter()
        .map(|d| (d.severity, d.message))
        .collect();
    for (t, n) in v.unknown_types {
        out.push((Severity::Error, format!("unknown {t} x{n}")));
    }
    out
}

fn errors(data: &str) -> Vec<String> {
    check(data).into_iter().map(|(_, m)| m).collect()
}

#[test]
fn valid_instances() {
    let ok = "#1=BOX('ab',.A.,(1.,2.5),LABEL('x'),.T.,\"0FF\",3);
#2=BALL($,.B.,0.5);
#3=RED_BALL(*,.A.,1.);
#4=HOLDER(#3);
#5=BOX($,.B.,(1.,2.,3.),#2,.F.,$,-1);
#6=(TAG()TAGGED('x'));
#7=BOX($,.A.,(1.,2.),LEN(2.),.T.,$,0);";
    assert_eq!(check(ok), vec![]);
}

#[test]
fn invalid_instances() {
    let cases = [
        (
            "#1=THING($,.A.);",
            "THING cannot be instantiated: 'thing' is abstract: it needs one of its subtypes",
        ),
        ("#1=BALL($,.A.);", "BALL has 3 attributes, 2 given"),
        (
            "#1=BALL($,$,1.);",
            "BALL.k: '$' for an attribute that is not OPTIONAL",
        ),
        (
            "#1=BALL('toolong',.A.,1.);",
            "BALL.name: string of 7 characters, width 5",
        ),
        ("#1=BALL($,.C.,1.);", "BALL.k: '.C.' is not an item of kind"),
        (
            "#1=BALL($,.A.,'x');",
            "BALL.r: expected a REAL, found a string",
        ),
        (
            "#1=RED_BALL('x',.A.,1.);",
            "RED_BALL.name: must be '*': the attribute is derived",
        ),
        (
            "#1=BALL(*,.A.,1.);",
            "BALL.name: '*' is only allowed for attributes redeclared as derived",
        ),
        ("#1=HOLDER(#9);", "HOLDER.item: #9 does not exist"),
        (
            "#1=HOLDER(#2);#2=HOLDER(#1);",
            "HOLDER.item: #2 is holder, not thing",
        ),
        (
            "#1=BOX($,.A.,(1.),#1,.T.,$,1);",
            "BOX.sides: 1 elements, expected [2:3]",
        ),
        (
            "#1=BOX($,.A.,(1.,$),#1,.T.,$,1);",
            "BOX.sides: element 2: '$' in an aggregate that is not OPTIONAL",
        ),
        (
            "#1=BOX($,.A.,(1.,2.),'x',.T.,$,1);",
            "BOX.v: a value of val must be a reference or TYPE(value), found a string",
        ),
        (
            "#1=BOX($,.A.,(1.,2.),KIND(.A.),.T.,$,1);",
            "BOX.v: KIND is not a type of val",
        ),
        (
            "#1=BOX($,.A.,(1.,2.),#2,.T.,$,1);#2=HOLDER(#1);",
            "BOX.v: #2 is not an entity of val",
        ),
        (
            "#1=BOX($,.A.,(1.,2.),#1,.U.,$,1);",
            "BOX.flag: expected a BOOLEAN (.T. or .F.), found an enumeration",
        ),
        (
            "#1=BOX($,.A.,(1.,2.),#1,.T.,\"1F\",1);",
            "BOX.c: binary of 3 bits, width 8",
        ),
        (
            "#1=BOX($,.A.,(1.,2.),#1,.T.,$,1.5);",
            "BOX.n: expected an INTEGER, found a real",
        ),
        (
            "#1=(TAGGED('x')TAG());",
            "partial entities must be in alphabetical order, without repetition ('TAG' after 'TAGGED')",
        ),
        (
            "#1=(BALL($)BOX((1.,2.),#1,.T.,$,1)THING($,.A.));",
            "invalid complex instance: 'box' and 'ball' cannot be combined (ONEOF)",
        ),
        (
            "#1=(TAGGED('x'));",
            "invalid complex instance: 'tagged' requires its supertype 'tag'",
        ),
        (
            "#1=(TAG()TAGGED());",
            "partial entity TAGGED has 1 attributes, 0 given",
        ),
        ("#1=WALL();", "unknown WALL x1"),
    ];
    for (data, want) in cases {
        let got = errors(data);
        assert!(got.iter().any(|m| m == want), "{data}: {got:?}");
    }
    // A REAL written as an integer is kept, with a warning.
    assert_eq!(
        check("#1=BALL($,.A.,1);"),
        vec![(
            Severity::Warning,
            "a REAL written as an integer (it needs a decimal point)".to_owned()
        )]
    );
}

/// A small IFC4 file checked against the official schema, when downloaded.
#[test]
fn ifc4_file() {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/IFC4_ADD2_TC1.exp");
    let Ok(text) = std::fs::read_to_string(&path) else {
        assert!(
            std::env::var_os("IFCFORGE_REQUIRE_SCHEMAS").is_none(),
            "{} is missing",
            path.display()
        );
        return;
    };
    let ir = compile_source(&text).unwrap();
    let file = |data: &str| {
        format!(
            "ISO-10303-21;HEADER;FILE_DESCRIPTION((''),'2;1');FILE_NAME('','',(''),(''),'','','');\
FILE_SCHEMA(('IFC4'));ENDSEC;DATA;
#1=IFCCARTESIANPOINT((0.,0.,0.));
#2=IFCDIRECTION((0.,0.,1.));
#3=IFCAXIS2PLACEMENT3D(#1,#2,$);
#4=IFCLOCALPLACEMENT($,#3);
#5=IFCPROPERTYSINGLEVALUE('Load',$,IFCFORCEMEASURE(12.5),$);
#6=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);
{data}
ENDSEC;END-ISO-10303-21;"
        )
    };
    let run = |data: &str| -> Vec<String> {
        let f = StepFile::open(file(data).into_bytes(), ReadOptions::default()).unwrap();
        let v = validate(&f, &ir).unwrap();
        v.diagnostics.list.into_iter().map(|d| d.message).collect()
    };
    assert_eq!(
        run("#7=IFCWALL('2O2Fr$t4X7Zf8NOew3FLOH',$,'W',$,$,#4,$,$,.STANDARD.);"),
        Vec::<String>::new()
    );
    assert_eq!(
        run("#7=IFCWALL('2O2Fr$t4X7Zf8NOew3FLOH',$,'W',$,$,#1,$,$,.STANDARD.);"),
        ["IFCWALL.ObjectPlacement: #1 is IfcCartesianPoint, not IfcObjectPlacement"]
    );
    assert_eq!(
        run("#7=IFCWALL('short',$,'W',$,$,#4,$,$,.STANDARD.);"),
        ["IFCWALL.GlobalId: string of 5 characters, width 22"]
    );
    assert_eq!(
        run("#7=IFCPROPERTYSINGLEVALUE('x',$,IFCWALL(1.),$);"),
        ["IFCPROPERTYSINGLEVALUE.NominalValue: IFCWALL is not a type of IfcValue"]
    );
}
