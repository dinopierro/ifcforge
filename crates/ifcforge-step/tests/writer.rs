// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Writing Part 21 files: whatever is read and written back reads the
//! same, on hand-written files covering every edition and on the
//! buildingSMART certification datasets (scripts/fetch-samples.sh).

use std::path::PathBuf;

use ifcforge_step::{ByteSource, FileSource, ReadOptions, StepFile, StepWriter};

/// Writes `f` back: header, every DATA section, anchors and references.
fn write<S: ByteSource>(f: &StepFile<S>) -> Vec<u8> {
    let mut w = StepWriter::new(Vec::new());
    w.header(&f.header).unwrap();
    let sections = if f.sections.is_empty() {
        vec![ifcforge_step::DataSection {
            name: None,
            schemas: vec![],
            first: 0,
            count: f.len(),
        }]
    } else {
        f.sections.clone()
    };
    for s in &sections {
        w.begin_data(s.name.as_deref(), &s.schemas).unwrap();
        for pos in s.first..s.first + s.count {
            let inst = f.decode_at(pos).unwrap();
            w.instance(inst.id, &inst.body).unwrap();
        }
        w.end_data().unwrap();
    }
    w.anchors(&f.anchors).unwrap();
    w.references(&f.references).unwrap();
    w.finish().unwrap()
}

fn open(bytes: Vec<u8>) -> StepFile<Vec<u8>> {
    let options = ReadOptions {
        strict: true,
        ..ReadOptions::default()
    };
    StepFile::open(bytes, options).unwrap()
}

/// Same header, sections, edition 3 data and instances.
fn assert_same<A: ByteSource, B: ByteSource>(a: &StepFile<A>, b: &StepFile<B>, what: &str) {
    assert!(
        b.diagnostics.list.is_empty(),
        "{what}: {:?}",
        b.diagnostics.list
    );
    assert_eq!(a.header, b.header, "{what}");
    assert_eq!(a.sections, b.sections, "{what}");
    assert_eq!(a.anchors, b.anchors, "{what}");
    assert_eq!(a.references, b.references, "{what}");
    assert_eq!(a.len(), b.len(), "{what}");
    for pos in 0..a.len() {
        let (x, y) = (a.decode_at(pos).unwrap(), b.decode_at(pos).unwrap());
        assert_eq!((x.id, &x.body), (y.id, &y.body), "{what}: position {pos}");
    }
}

#[test]
fn every_edition_reads_back_the_same() {
    let files = [
        "ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('ViewDefinition [CoordinationView]'),'2;1');
FILE_NAME('wall.ifc','2026-12-10T10:00:00',('A. Author'),('Org'),'pre 1.0','sys','');
FILE_SCHEMA(('IFC4'));
ENDSEC;
DATA;
#3=IFCCARTESIANPOINT((0.,0.,1.5E-9));
#1=IFCPERSON($,'Doe','J\\X\\F6rg',$,$,$,$,$);
#2=IFCLABELS(('\\X2\\00E8\\X0\\',''''),*,.T.,.UNSET.,\"3A\",IFCLABEL('x'));
#20=(IFCA()IFCB(#3));
ENDSEC;
END-ISO-10303-21;
",
        "ISO-10303-21;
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
@7=<values.stp#pi>;
ENDSEC;
DATA('one',('A'));
#1=P(#9,@7,#K,@K);
ENDSEC;
DATA('two',('B'));
#2=Q();
ENDSEC;
END-ISO-10303-21;
",
    ];
    for (i, src) in files.iter().enumerate() {
        let a = open(src.as_bytes().to_vec());
        assert!(a.diagnostics.list.is_empty(), "{:?}", a.diagnostics.list);
        let written = write(&a);
        let b = open(written.clone());
        assert_same(&a, &b, &format!("file {i}"));
        // Writing again gives the same bytes.
        assert_eq!(write(&b), written);
    }
}

#[test]
fn certification_datasets_read_back_the_same() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let list = std::fs::read_to_string(root.join("crates/ifcforge-step/samples.tsv")).unwrap();
    let required = std::env::var_os("IFCFORGE_REQUIRE_SAMPLES").is_some();
    let mut checked = 0;
    for name in list
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split('\t').next())
    {
        let path = root.join("samples").join(name);
        let Ok(source) = FileSource::open(&path) else {
            assert!(!required, "{} is missing", path.display());
            continue;
        };
        let options = ReadOptions {
            strict: true,
            ..ReadOptions::default()
        };
        let a = StepFile::open(source, options).unwrap();
        let written = write(&a);
        let b = open(written.clone());
        assert_same(&a, &b, name);
        assert_eq!(write(&b), written, "{name}");
        checked += 1;
    }
    eprintln!("{checked} files written and read back");
}
