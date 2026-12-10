// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! SDAI operations of the model runtime on a certification dataset:
//! deleting with the references, transactions, read-only access, aggregate
//! elements, validation of one instance, and the schema dictionary.

use std::path::PathBuf;

use ifcforge_model::{Model, OpenOptions, SchemaLibrary, TypeKind, Value};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn open(options: OpenOptions) -> Option<Model> {
    let root = root();
    let sample = root
        .join("samples/4.0.2.1__ISO_Spec_-_ReferenceView_V1.2__wall-with-opening-and-window.ifc");
    let required = |v: &str| std::env::var(v).is_ok_and(|x| x == "1");
    if !root.join("schemas/IFC4_ADD2_TC1.exp").exists() {
        assert!(!required("IFCFORGE_REQUIRE_SCHEMAS"), "schemas are missing");
        return None;
    }
    if !sample.exists() {
        assert!(!required("IFCFORGE_REQUIRE_SAMPLES"), "samples are missing");
        return None;
    }
    let mut lib = SchemaLibrary::new(root.join("schemas"));
    Some(Model::open(&sample, &mut lib, options).unwrap())
}

fn text(m: &Model) -> String {
    String::from_utf8(m.write_step(Vec::new()).unwrap()).unwrap()
}

#[test]
fn deleting_removes_the_references() {
    let Some(mut m) = open(OpenOptions::default()) else {
        return;
    };
    let wall = m.instances_of("IfcWall", true).unwrap()[0];
    let users = m.query().used_in(wall, "").unwrap();
    assert!(!users.is_empty());
    let rel = m
        .instances_of("IfcRelContainedInSpatialStructure", true)
        .unwrap()[0];
    let before = m.aggregate_len(rel, "RelatedElements").unwrap();
    m.delete(wall).unwrap();
    assert!(!m.contains(wall));
    assert_eq!(m.aggregate_len(rel, "RelatedElements").unwrap(), before - 1);
    for u in users {
        if m.contains(u) {
            let inst = m.instance(u).unwrap();
            let s = format!("{:?}", inst.body);
            assert!(
                !s.contains(&format!("Ref({wall})")),
                "#{u} still refers to #{wall}"
            );
        }
    }
    assert!(!text(&m).contains(&format!("#{wall},")));
    // The relations whose single reference went are reported by validation.
    let report = m.validate(false).unwrap();
    assert!(report.instances.diagnostics.errors > 0);
}

#[test]
fn transactions_undo_every_change() {
    let Some(mut m) = open(OpenOptions::default()) else {
        return;
    };
    let original = text(&m);
    let n = m.len();
    let wall = m.instances_of("IfcWall", true).unwrap()[0];
    assert!(m.commit().is_err());
    m.begin().unwrap();
    assert!(m.begin().is_err());
    m.set(wall, "Name", Value::String("changed".into()))
        .unwrap();
    let p = m
        .create(
            "IfcCartesianPoint",
            &[("Coordinates", Value::List(vec![Value::Real(1.0)]))],
        )
        .unwrap();
    let door = m.instances_of("IfcWindow", true).unwrap()[0];
    m.delete(door).unwrap();
    let mut header = m.header.clone();
    header.entities.pop();
    m.set_header(header).unwrap();
    assert_eq!(m.len(), n);
    m.rollback().unwrap();
    assert!(!m.in_transaction());
    assert_eq!(m.len(), n);
    assert!(!m.contains(p));
    assert!(m.contains(door));
    assert_eq!(text(&m), original);
    // The ids freed by the rollback are given again.
    let q = m.create("IfcCartesianPoint", &[]).unwrap();
    assert_eq!(q, p);
    // A committed transaction stays.
    m.begin().unwrap();
    m.set(wall, "Name", Value::String("kept".into())).unwrap();
    m.commit().unwrap();
    assert!(m.rollback().is_err());
    assert_eq!(m.get(wall, "Name").unwrap(), Value::String("kept".into()));
}

#[test]
fn read_only_access_refuses_changes() {
    let Some(mut m) = open(OpenOptions {
        read_only: true,
        ..OpenOptions::default()
    }) else {
        return;
    };
    assert!(m.is_read_only());
    let wall = m.instances_of("IfcWall", true).unwrap()[0];
    assert!(m.set(wall, "Name", Value::Null).is_err());
    assert!(m.create("IfcCartesianPoint", &[]).is_err());
    assert!(m.delete(wall).is_err());
    assert!(m.begin().is_err());
    assert!(m.aggregate_add(wall, "Name", Value::Null).is_err());
    assert!(m.set_header(m.header.clone()).is_err());
    assert!(m.get(wall, "Name").is_ok());
    m.set_read_only(false);
    m.set(wall, "Name", Value::Null).unwrap();
}

#[test]
fn aggregate_elements() {
    let Some(mut m) = open(OpenOptions::default()) else {
        return;
    };
    let p = m.create("IfcCartesianPoint", &[]).unwrap();
    assert_eq!(m.aggregate_len(p, "Coordinates").unwrap(), 0);
    m.aggregate_add(p, "Coordinates", Value::Real(1.0)).unwrap();
    m.aggregate_add(p, "Coordinates", Value::Real(3.0)).unwrap();
    m.aggregate_insert(p, "Coordinates", 1, Value::Real(2.0))
        .unwrap();
    assert_eq!(
        m.get(p, "Coordinates").unwrap(),
        Value::List(vec![Value::Real(1.0), Value::Real(2.0), Value::Real(3.0)])
    );
    m.aggregate_set(p, "Coordinates", 2, Value::Real(4.0))
        .unwrap();
    assert_eq!(
        m.aggregate_get(p, "Coordinates", 2).unwrap(),
        Value::Real(4.0)
    );
    m.aggregate_remove(p, "Coordinates", 0).unwrap();
    assert_eq!(m.aggregate_len(p, "Coordinates").unwrap(), 2);
    assert!(m.aggregate_get(p, "Coordinates", 2).is_err());
    assert!(
        m.aggregate_insert(p, "Coordinates", 5, Value::Real(0.0))
            .is_err()
    );
    assert!(
        m.aggregate_add(p, "Coordinates", Value::String("x".into()))
            .is_err()
    );
    assert!(m.aggregate_add(p, "Coordinates", Value::Null).is_err());
    let wall = m.instances_of("IfcWall", true).unwrap()[0];
    assert!(m.aggregate_len(wall, "Name").is_err());
    // A list of references, element by element.
    let rel = m
        .instances_of("IfcRelContainedInSpatialStructure", true)
        .unwrap()[0];
    let n = m.aggregate_len(rel, "RelatedElements").unwrap();
    m.aggregate_add(rel, "RelatedElements", Value::Ref(p))
        .unwrap_err();
    let proxy = m
        .create(
            "IfcBuildingElementProxy",
            &[("GlobalId", Value::String("0123456789012345678901".into()))],
        )
        .unwrap();
    m.aggregate_add(rel, "RelatedElements", Value::Ref(proxy))
        .unwrap();
    assert_eq!(m.aggregate_len(rel, "RelatedElements").unwrap(), n + 1);
    assert!(m.get(proxy, "ContainedInStructure").unwrap() == Value::List(vec![Value::Ref(rel)]));
}

#[test]
fn validating_one_instance() {
    let Some(mut m) = open(OpenOptions::default()) else {
        return;
    };
    let wall = m.instances_of("IfcWall", true).unwrap()[0];
    let ok = m.validate_instance(wall).unwrap();
    assert!(ok.is_valid(), "{:?}", ok.rules);
    // A placement whose axis and reference direction have zero length
    // breaks the WHERE rules of IfcAxis2Placement3D.
    let d = m
        .create(
            "IfcDirection",
            &[(
                "DirectionRatios",
                Value::List(vec![Value::Real(0.0), Value::Real(0.0), Value::Real(0.0)]),
            )],
        )
        .unwrap();
    let p = m
        .create(
            "IfcCartesianPoint",
            &[("Coordinates", Value::List(vec![Value::Real(0.0); 3]))],
        )
        .unwrap();
    let a = m
        .create(
            "IfcAxis2Placement3D",
            &[
                ("Location", Value::Ref(p)),
                ("Axis", Value::Ref(d)),
                ("RefDirection", Value::Ref(d)),
            ],
        )
        .unwrap();
    let bad = m.validate_instance(a).unwrap();
    assert!(!bad.is_valid());
    assert!(
        bad.rules
            .unwrap()
            .failures
            .iter()
            .any(|f| f.declared_in == "IfcAxis2Placement3D")
    );
    // A mandatory attribute left unset.
    m.unset(wall, "GlobalId").unwrap();
    assert!(
        m.validate_instance(wall)
            .unwrap()
            .instances
            .diagnostics
            .errors
            > 0
    );
    assert!(m.validate_instance(1 << 40).is_err());
}

#[test]
fn the_schema_as_data() {
    let Some(m) = open(OpenOptions::default()) else {
        return;
    };
    assert!(m.schema_entity_names().iter().any(|n| n == "IfcWall"));
    assert!(m.schema_type_names().iter().any(|n| n == "IfcLabel"));
    let wall = m.entity_info("ifcwall").unwrap();
    assert_eq!(wall.name, "IfcWall");
    assert_eq!(wall.supertypes, vec!["IfcBuildingElement"]);
    assert!(wall.subtypes.iter().any(|s| s == "IfcWallStandardCase"));
    assert!(!wall.is_abstract);
    assert!(
        wall.where_rules
            .iter()
            .any(|r| r == "CorrectPredefinedType")
    );
    let root = m.entity_info("IfcRoot").unwrap();
    assert!(root.is_abstract);
    assert_eq!(
        root.unique_rules,
        vec![("UR1".to_string(), vec!["GlobalId".to_string()])]
    );
    assert_eq!(
        m.type_info("IfcLabel").unwrap().kind,
        TypeKind::Defined("STRING(255)".into())
    );
    let TypeKind::Enumeration(items) = m.type_info("IfcWallTypeEnum").unwrap().kind else {
        panic!("an enumeration")
    };
    assert!(items.iter().any(|i| i == "SOLIDWALL"));
    let TypeKind::Select(members) = m.type_info("IfcValue").unwrap().kind else {
        panic!("a select")
    };
    assert!(members.iter().any(|i| i == "IfcMeasureValue"));
    assert!(
        m.global_rules()
            .iter()
            .any(|r| r.name == "IfcSingleProjectInstance")
    );
    assert!(m.entity_info("NoSuchThing").is_err());
    assert!(m.type_info("IfcWall").is_err());
}
