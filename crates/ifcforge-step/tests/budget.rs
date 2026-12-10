// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The instance index within a memory budget: spilled to a temporary file,
//! it answers exactly as in memory.

use ifcforge_step::{ReadOptions, StepFile};

#[test]
fn spilled_index_answers_like_the_resident_one() {
    // Ids out of order (so the order by id is kept too), with gaps.
    let n: u64 = 300_000;
    let mut data = String::new();
    for k in 0..n {
        let id = (k * 7919) % n * 3 + 1;
        data.push_str(&format!("#{id}=IFCCARTESIANPOINT(({k}.,0.));\n"));
    }
    let src = format!(
        "ISO-10303-21;HEADER;FILE_DESCRIPTION((''),'2;1');FILE_NAME('','',(''),(''),'','','');FILE_SCHEMA(('IFC4'));ENDSEC;DATA;\n{data}ENDSEC;END-ISO-10303-21;\n"
    )
    .into_bytes();
    let resident = StepFile::open(src.as_slice(), ReadOptions::default()).unwrap();
    let options = ReadOptions {
        memory_budget: Some(0),
        ..ReadOptions::default()
    };
    let spilled = StepFile::open(src.as_slice(), options).unwrap();
    assert_eq!(resident.spilled_bytes(), 0);
    assert!(spilled.spilled_bytes() > 0);
    assert!(spilled.index_bytes() < resident.index_bytes() / 2);
    assert_eq!(resident.len(), spilled.len());
    for p in (0..resident.len()).step_by(13) {
        assert_eq!(resident.id(p), spilled.id(p));
        assert_eq!(resident.span(p), spilled.span(p));
        assert_eq!(resident.type_index(p), spilled.type_index(p));
    }
    for id in (0..n * 3 + 3).step_by(5) {
        assert_eq!(resident.position(id), spilled.position(id), "#{id}");
    }
    let mut count = 0;
    spilled
        .for_each(|_, inst| {
            assert!(inst.is_ok());
            count += 1;
            true
        })
        .unwrap();
    assert_eq!(count, n);
    assert!(!spilled.spill_failed());
}
