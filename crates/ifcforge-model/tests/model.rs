// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The model runtime on the buildingSMART certification datasets
//! (scripts/fetch-samples.sh) and the published schemas
//! (scripts/fetch-schemas.sh): reading, writing in every format and
//! reading back the same population, editing, derived and inverse
//! attributes, new models, and a small memory budget.

use std::collections::HashMap;
use std::path::PathBuf;

use ifcforge_model::xml::{XmlEncoding, write_ifcxml_with};
use ifcforge_model::zipped::{Inner, write_ifczip};
use ifcforge_model::{AttributeKind, Model, ModelError, OpenOptions, SchemaLibrary, Value};
use ifcforge_step::{InstanceBody, Population};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn required(var: &str) -> bool {
    std::env::var(var).is_ok_and(|v| v == "1")
}

/// The sample files present (all of them when required).
fn samples() -> Vec<(String, PathBuf)> {
    let root = root();
    let list = std::fs::read_to_string(root.join("crates/ifcforge-step/samples.tsv")).unwrap();
    let mut out = Vec::new();
    for name in list
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split('\t').next())
    {
        let path = root.join("samples").join(name);
        if path.exists() {
            out.push((name.to_string(), path));
        } else {
            assert!(
                !required("IFCFORGE_REQUIRE_SAMPLES"),
                "{} is missing",
                path.display()
            );
        }
    }
    out
}

fn library() -> Option<SchemaLibrary> {
    let dir = root().join("schemas");
    if dir.join("IFC4_ADD2_TC1.exp").exists() {
        Some(SchemaLibrary::new(dir))
    } else {
        assert!(!required("IFCFORGE_REQUIRE_SCHEMAS"), "schemas are missing");
        None
    }
}

fn reopen(bytes: Vec<u8>, lib: &mut SchemaLibrary) -> Model {
    let options = OpenOptions {
        strict: true,
        ..OpenOptions::default()
    };
    Model::open_source(Box::new(bytes), lib, options).unwrap()
}

/// A value with references renumbered and numbers compared as reals.
fn canonical(v: &Value, map: &HashMap<u64, u64>) -> Value {
    match v {
        Value::Ref(id) => Value::Ref(*map.get(id).unwrap_or(&0)),
        Value::Integer(i) => Value::Real(*i as f64),
        Value::List(items) => Value::List(items.iter().map(|x| canonical(x, map)).collect()),
        Value::Typed(n, inner) => {
            Value::Typed(n.to_ascii_uppercase(), Box::new(canonical(inner, map)))
        }
        Value::Enumeration(e) => Value::Enumeration(e.to_ascii_uppercase()),
        other => other.clone(),
    }
}

fn body_of(m: &Model, pos: usize, map: &HashMap<u64, u64>) -> (String, Vec<Value>) {
    let inst = m.decode_at(pos).unwrap();
    let InstanceBody::Simple(r) = inst.body else {
        panic!("complex instance");
    };
    (
        r.name.to_ascii_uppercase(),
        r.params.iter().map(|x| canonical(x, map)).collect(),
    )
}

/// The same instances, `b` numbering them `map[id]`.
fn assert_same_population(a: &Model, b: &Model, map: &HashMap<u64, u64>, what: &str) {
    assert_eq!(a.len(), b.len(), "{what}: instances");
    let ident: HashMap<u64, u64> = HashMap::new();
    for pos in 0..Population::len(a) {
        let id = a.id(pos);
        let other = map.get(&id).copied().unwrap_or(id);
        let pb = b
            .position(other)
            .unwrap_or_else(|| panic!("{what}: #{id} missing"));
        let x = body_of(a, pos, map);
        let y = body_of(b, pb, &ident);
        let x = (
            x.0,
            x.1.iter().map(|v| canonical(v, &ident)).collect::<Vec<_>>(),
        );
        assert_eq!(x, y, "{what}: #{id} (#{other})");
    }
}

#[test]
fn every_format_reads_back_the_same() {
    let Some(mut lib) = library() else { return };
    let mut checked = 0;
    let mut sizes = (0usize, 0usize);
    for (name, path) in samples() {
        let a = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
        let errors = a.validate(false).unwrap().instances.diagnostics.errors;
        // Part 21.
        let step = a.write_step(Vec::new()).unwrap();
        let b = reopen(step.clone(), &mut lib);
        let same: HashMap<u64, u64> = a.ids().map(|i| (i, i)).collect();
        assert_same_population(&a, &b, &same, &format!("{name} (STEP)"));
        assert_eq!(
            b.write_step(Vec::new()).unwrap(),
            step,
            "{name}: STEP is stable"
        );
        // ifcXML: instances are numbered in document order.
        let renumber: HashMap<u64, u64> = a.ids().zip(1..).collect();
        for encoding in [XmlEncoding::Ifc4, XmlEncoding::Ifc2x3] {
            let xml = write_ifcxml_with(&a, Vec::new(), encoding).unwrap();
            let c = reopen(xml, &mut lib);
            let (_, transcoding) = c.reading_diagnostics();
            let t = transcoding.unwrap();
            assert_eq!(t.errors, 0, "{name} ({encoding:?}): {:?}", t.list);
            assert_same_population(&a, &c, &renumber, &format!("{name} ({encoding:?})"));
            assert_eq!(
                c.validate(false).unwrap().instances.diagnostics.errors,
                errors,
                "{name} ({encoding:?}): validation"
            );
        }
        // ifcZIP of both.
        let zip = write_ifczip(&a, Vec::new(), "model.ifc", Inner::Step).unwrap();
        assert!(zip.len() < step.len(), "{name}: ifcZIP compresses");
        sizes.0 += step.len();
        sizes.1 += zip.len();
        let d = reopen(zip, &mut lib);
        assert!(d.format().starts_with("ifcZIP"), "{}", d.format());
        assert_same_population(&a, &d, &same, &format!("{name} (ifcZIP)"));
        let zip = write_ifczip(&a, Vec::new(), "model.ifcXML", Inner::Xml).unwrap();
        let e = reopen(zip, &mut lib);
        assert_same_population(&a, &e, &renumber, &format!("{name} (ifcZIP of ifcXML)"));
        checked += 1;
    }
    eprintln!("{checked} files written as STEP, ifcXML (2 encodings), ifcZIP and read back");
    eprintln!("ifcZIP: {} bytes of STEP in {} bytes", sizes.0, sizes.1);
    if checked > 0 {
        assert!(sizes.1 * 4 < sizes.0, "ifcZIP compresses");
    }
}

fn ifc4_sample() -> Option<(SchemaLibrary, PathBuf)> {
    let lib = library()?;
    let (_, path) = samples().into_iter().find(|(n, _)| {
        n.contains("4.0.2.1__ISO_Spec_-_ReferenceView_V1.2__wall-with-opening-and-window")
    })?;
    Some((lib, path))
}

#[test]
fn navigating_and_editing() {
    let Some((mut lib, path)) = ifc4_sample() else {
        return;
    };
    let mut m = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
    let before = m.len();
    let walls = m.instances_of("IfcWall", true).unwrap();
    assert!(!walls.is_empty());
    let products = m.instances_of("IfcProduct", true).unwrap();
    assert!(products.len() > walls.len());
    assert!(
        m.instances_of("IfcProduct", false).unwrap().is_empty(),
        "IfcProduct is abstract"
    );
    let wall = walls[0];
    assert!(m.is_kind_of(wall, "IfcRoot").unwrap());
    assert!(!m.is_kind_of(wall, "IfcSlab").unwrap());
    assert!(m.entity_name(wall).unwrap().starts_with("IfcWall"));

    // Description of the attributes.
    let attrs = m.attributes("IfcWall").unwrap();
    let gid = attrs.iter().find(|a| a.name == "GlobalId").unwrap();
    assert_eq!(gid.kind, AttributeKind::Explicit(0));
    assert_eq!(gid.entity, "IfcRoot");
    assert!(
        attrs
            .iter()
            .any(|a| a.name == "ContainedInStructure" && a.kind == AttributeKind::Inverse)
    );

    // Get and set, checked against the schema.
    let name = Value::String("Renamed wall é".into());
    m.set(wall, "Name", name.clone()).unwrap();
    assert_eq!(m.get(wall, "Name").unwrap(), name);
    assert_eq!(m.get(wall, "IfcRoot.Name").unwrap(), name);
    let e = m.set(wall, "Name", Value::Integer(3)).unwrap_err();
    assert!(matches!(e, ModelError::Value(_)), "{e}");
    let owner = m.get(wall, "OwnerHistory").unwrap();
    let e = m.set(wall, "ObjectPlacement", owner.clone()).unwrap_err();
    assert!(matches!(e, ModelError::Value(_)), "{e}");
    assert!(m.set(wall, "NoSuchAttribute", Value::Null).is_err());
    m.unset(wall, "Description").unwrap();
    assert_eq!(m.get(wall, "Description").unwrap(), Value::Null);

    // Derived and inverse attributes, USEDIN.
    let point = m
        .create(
            "IfcCartesianPoint",
            &[(
                "Coordinates",
                Value::List(vec![Value::Real(1.0), Value::Real(2.0), Value::Real(3.0)]),
            )],
        )
        .unwrap();
    assert_eq!(m.get(point, "Dim").unwrap(), Value::Integer(3));
    let contained = m.get(wall, "ContainedInStructure").unwrap();
    let Value::List(rels) = &contained else {
        panic!("{contained:?}")
    };
    assert_eq!(rels.len(), 1);
    let users = m.query().used_in(wall, "").unwrap();
    assert!(!users.is_empty());
    let Value::Ref(rel) = rels[0] else { panic!() };
    assert!(users.contains(&rel));
    assert_eq!(
        m.query()
            .used_in(wall, "IfcRelContainedInSpatialStructure.RelatedElements")
            .unwrap(),
        vec![rel]
    );

    // Creating: abstract entities and wrong values are refused.
    assert!(m.create("IfcRoot", &[]).is_err());
    assert!(
        m.create(
            "IfcCartesianPoint",
            &[("Coordinates", Value::String("x".into()))]
        )
        .is_err()
    );
    assert_eq!(m.len(), before + 1);

    // Deleting removes the references (ObjectPlacement is OPTIONAL: no
    // error appears).
    let clean = m.validate(false).unwrap().instances.diagnostics.errors;
    let Value::Ref(placement) = m.get(wall, "ObjectPlacement").unwrap() else {
        panic!()
    };
    m.delete(placement).unwrap();
    assert!(!m.contains(placement));
    assert!(m.get(placement, "PlacementRelTo").is_err());
    assert_eq!(m.get(wall, "ObjectPlacement").unwrap(), Value::Null);
    assert_eq!(
        m.validate(false).unwrap().instances.diagnostics.errors,
        clean
    );
    assert_eq!(m.len(), before);

    // Written and read back with every change.
    let b = reopen(m.write_step(Vec::new()).unwrap(), &mut lib);
    assert_eq!(b.len(), m.len());
    assert_eq!(b.get(wall, "Name").unwrap(), name);
    assert_eq!(b.get(wall, "Description").unwrap(), Value::Null);
    assert!(!b.contains(placement));
    assert_eq!(b.get(point, "Dim").unwrap(), Value::Integer(3));
    assert_eq!(b.entity_name(point).unwrap(), "IfcCartesianPoint");
}

#[test]
fn rules_run_on_the_edited_model() {
    let Some((mut lib, path)) = ifc4_sample() else {
        return;
    };
    let mut m = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
    let report = m.validate(true).unwrap();
    let rules = report.rules.unwrap();
    let violations = rules.violations;
    // A 2D point in a 3D placement breaks a WHERE rule.
    let placements = m.instances_of("IfcAxis2Placement3D", false).unwrap();
    let Value::Ref(location) = m.get(placements[0], "Location").unwrap() else {
        panic!()
    };
    m.set(
        location,
        "Coordinates",
        Value::List(vec![Value::Real(0.0), Value::Real(0.0)]),
    )
    .unwrap();
    let after = m.validate(true).unwrap();
    assert!(after.rules.as_ref().unwrap().violations > violations);
    assert!(!after.is_valid());
}

#[test]
fn new_model_from_nothing() {
    let Some(mut lib) = library() else { return };
    let ir = lib.by_id("IFC4X3_ADD2").unwrap();
    let mut m = Model::new(ir);
    assert!(m.is_empty());
    let origin = m
        .create(
            "IfcCartesianPoint",
            &[("Coordinates", Value::List(vec![Value::Real(0.0); 3]))],
        )
        .unwrap();
    let placement = m
        .create("IfcAxis2Placement3D", &[("Location", Value::Ref(origin))])
        .unwrap();
    let context = m
        .create(
            "IfcGeometricRepresentationContext",
            &[
                ("ContextType", Value::String("Model".into())),
                ("CoordinateSpaceDimension", Value::Integer(3)),
                ("Precision", Value::Real(1e-5)),
                ("WorldCoordinateSystem", Value::Ref(placement)),
            ],
        )
        .unwrap();
    let project = m
        .create(
            "IfcProject",
            &[
                ("GlobalId", Value::String("0YvctVUKr0kugbFTf53O9L".into())),
                ("Name", Value::String("New project".into())),
                (
                    "RepresentationContexts",
                    Value::List(vec![Value::Ref(context)]),
                ),
            ],
        )
        .unwrap();
    assert_eq!((origin, project), (1, 4));
    // The dimension of the context is derived from its parameter.
    assert_eq!(m.get(placement, "Dim").unwrap(), Value::Integer(3));
    let v = m.validate(false).unwrap();
    assert_eq!(
        v.instances.diagnostics.errors, 0,
        "{:?}",
        v.instances.diagnostics.list
    );
    let text = String::from_utf8(m.write_step(Vec::new()).unwrap()).unwrap();
    assert!(text.contains("FILE_SCHEMA(('IFC4X3_ADD2'));"), "{text}");
    assert!(
        text.contains("#4=IFCPROJECT('0YvctVUKr0kugbFTf53O9L',$,'New project',$,$,$,$,(#3),$);"),
        "{text}"
    );
    let b = reopen(text.into_bytes(), &mut lib);
    assert_eq!(b.len(), 4);
    let xml = ifcforge_model::xml::write_ifcxml(&m, Vec::new()).unwrap();
    let c = reopen(xml, &mut lib);
    assert_eq!(
        c.get(4, "Name").unwrap(),
        Value::String("New project".into())
    );
}

#[test]
fn a_small_memory_budget_gives_the_same_results() {
    let Some(mut lib) = library() else { return };
    let Some((_, path)) = samples()
        .into_iter()
        .max_by_key(|(_, p)| p.metadata().map_or(0, |m| m.len()))
    else {
        return;
    };
    let plain = Model::open(&path, &mut lib, OpenOptions::default()).unwrap();
    let small = Model::open(
        &path,
        &mut lib,
        OpenOptions {
            memory_budget: Some(64 << 10),
            ..OpenOptions::default()
        },
    )
    .unwrap();
    let edit = |m: &mut Model| {
        let ids: Vec<u64> = m.instances_of("IfcCartesianPoint", false).unwrap();
        for &id in ids.iter().step_by(3) {
            m.set(
                id,
                "Coordinates",
                Value::List(vec![Value::Real(id as f64); 3]),
            )
            .unwrap();
        }
        for &id in ids.iter().skip(1).step_by(7) {
            m.delete(id).unwrap();
        }
        ids.len()
    };
    let mut plain = plain;
    let mut small = small;
    assert_eq!(edit(&mut plain), edit(&mut small));
    assert!(small.index_bytes() <= plain.index_bytes());
    assert_eq!(
        plain.write_step(Vec::new()).unwrap(),
        small.write_step(Vec::new()).unwrap()
    );
    let (a, b) = (plain.validate(true).unwrap(), small.validate(true).unwrap());
    assert_eq!(
        a.instances.diagnostics.errors,
        b.instances.diagnostics.errors
    );
    assert_eq!(a.rules.unwrap().violations, b.rules.unwrap().violations);
}
