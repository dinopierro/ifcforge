// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Opening Part 21 files: header, sections, index and lazy decoding.

use ifcforge_step::{InstanceBody, ReadError, ReadOptions, Severity, StepFile, Value};

const SAMPLE: &str = "ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('ViewDefinition [CoordinationView]'),'2;1');
FILE_NAME('wall.ifc','2026-12-10T10:00:00',('A. Author'),('Org'),'pre 1.0','sys','');
FILE_SCHEMA(('IFC4'));
ENDSEC;
DATA;
#3=IFCCARTESIANPOINT((0.,0.,0.));
/* a comment; with a semicolon */
#1=IFCPERSON($,'Doe','J\\X\\F6rg',$,$,$,$,$);
#20=(IFCA()IFCB(#3));
ENDSEC;
END-ISO-10303-21;
trailing text is ignored
";

fn open(src: &str, chunk: usize) -> StepFile<Vec<u8>> {
    StepFile::open(
        src.as_bytes().to_vec(),
        ReadOptions {
            chunk_size: chunk,
            ..ReadOptions::default()
        },
    )
    .unwrap()
}

#[test]
fn reads_header_index_and_instances() {
    for chunk in [1, 2, 7, 64, 1 << 20] {
        let f = open(SAMPLE, chunk);
        assert!(f.diagnostics.list.is_empty(), "{:?}", f.diagnostics.list);
        assert_eq!(f.header.schemas(), ["IFC4"]);
        assert_eq!(f.header.edition(), Some(2));
        assert_eq!(f.header.name(), Some("wall.ifc"));
        assert_eq!(f.header.author(), ["A. Author"]);
        assert_eq!(f.len(), 3);
        assert_eq!(f.sections.len(), 1);
        assert_eq!(f.sections[0].count, 3);
        assert_eq!(f.type_names(), ["IFCCARTESIANPOINT", "IFCPERSON"]);
        assert_eq!(f.counts(), [1, 1, 1]);
        // Not sorted by id in the file: lookups still work.
        let p = f.get(1).unwrap().unwrap();
        let InstanceBody::Simple(r) = &p.body else {
            panic!()
        };
        assert_eq!(r.params[2], Value::String("Jörg".into()));
        assert!(f.get(2).is_none());
        assert_eq!(f.get(20).unwrap().unwrap().body.records().len(), 2);
        let mut seen = Vec::new();
        f.for_each(|pos, i| {
            seen.push((pos, i.unwrap().id));
            true
        })
        .unwrap();
        assert_eq!(seen, [(0, 3), (1, 1), (2, 20)]);
    }
}

#[test]
fn edition_3_sections() {
    let src = "ISO-10303-21;
HEADER;
FILE_DESCRIPTION((''),'3;1');
FILE_NAME('','',(''),(''),'','','');
FILE_SCHEMA(('A','B'));
FILE_POPULATION('A','X',$);
ENDSEC;
ANCHOR;
<origin>=#1;
<pi>=3.14;
ENDSEC;
REFERENCE;
#9=<other.stp#5>;
ENDSEC;
DATA('one',('A'));
#1=P(#9);
ENDSEC;
DATA('two',('B'));
#2=Q();
ENDSEC;
SIGNATURE;
MIIB...; not ' parsed
ENDSEC;
END-ISO-10303-21;";
    let f = open(src, 5);
    assert!(f.diagnostics.list.is_empty(), "{:?}", f.diagnostics.list);
    assert_eq!(f.header.edition(), Some(3));
    assert!(f.header.entity("FILE_POPULATION").is_some());
    assert_eq!(f.anchors.len(), 2);
    assert_eq!(f.anchors[0].value, Value::Ref(1));
    assert_eq!(f.references[0].uri, "other.stp#5");
    assert_eq!(f.sections.len(), 2);
    assert_eq!(f.sections[1].name.as_deref(), Some("two"));
    assert_eq!(f.sections[1].schemas, ["B"]);
    assert_eq!((f.sections[1].first, f.sections[1].count), (1, 1));
    assert_eq!(f.signatures.len(), 1);
}

#[test]
fn problems_are_reported() {
    let src = "ISO-10303-21;
HEADER;
FILE_DESCRIPTION((''),'2;1');
FILE_SCHEMA(('IFC4'));
ENDSEC;
DATA;
#1=ifcwall((1);
#1=X();
#2=X('caf\u{e9}');
garbage;
#3=Y('unterminated";
    let f = open(src, 3);
    let messages: Vec<String> = f
        .diagnostics
        .list
        .iter()
        .map(|d| d.message.clone())
        .collect();
    for want in [
        "the header has no FILE_NAME",
        "type name 'ifcwall' is not in upper case",
        "expected an entity instance or ENDSEC;",
        "the file ends inside a unterminated string",
        "#1 is defined more than once",
    ] {
        assert!(
            messages.iter().any(|m| m == want),
            "missing '{want}' in {messages:?}"
        );
    }
    // The string problem appears only when the instance is decoded.
    let w = f.get(2).unwrap().unwrap().warnings;
    assert_eq!(w.len(), 1);
    // So do unbalanced parentheses.
    let e = f.get(1).unwrap().unwrap_err();
    assert!(e.message.contains("expected"), "{e:?}");

    let strict = StepFile::open(
        src.as_bytes().to_vec(),
        ReadOptions {
            strict: true,
            ..ReadOptions::default()
        },
    );
    match strict {
        Err(ReadError::Invalid(d)) => assert_eq!(d.severity, Severity::Error),
        other => panic!("{other:?}"),
    }
}

#[test]
fn other_formats_are_recognized() {
    for (src, want) in [
        (&b"PK\x03\x04rest"[..], "ifcZIP"),
        (b"<?xml version='1.0'?>", "ifcXML"),
        (b"  {\"header\":{}}", "JSON"),
        (b"", "empty"),
        (b"HEADER;", "does not start with ISO-10303-21"),
    ] {
        match StepFile::open(src.to_vec(), ReadOptions::default()) {
            Err(ReadError::NotPart21(m)) => assert!(m.contains(want), "{m}"),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn ids_beyond_32_bits() {
    let src = "ISO-10303-21;HEADER;FILE_DESCRIPTION((''),'2;1');FILE_NAME('','',(''),(''),'','','');\
FILE_SCHEMA(('S'));ENDSEC;DATA;#18446744073709551615=A();#4294967295=B();#4294967296=C();#7=D();\
ENDSEC;END-ISO-10303-21;";
    let f = open(src, 9);
    assert!(f.diagnostics.list.is_empty(), "{:?}", f.diagnostics.list);
    for (id, name) in [
        (u64::MAX, "A"),
        (4294967295, "B"),
        (4294967296, "C"),
        (7, "D"),
    ] {
        let p = f.position(id).unwrap();
        assert_eq!(f.id(p), id);
        assert_eq!(f.type_name(p), Some(name));
    }
    assert!(f.position(8).is_none());
}
