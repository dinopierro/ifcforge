// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Federation of the buildingSMART samples (scripts/fetch-samples.sh): the
//! architecture, structure and HVAC models of one building merged into one
//! model, with spatial elements and elements matched by GlobalId, by name or
//! by position, every unit converted, and a result valid in the schema that
//! breaks no rule the models did not break already.

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

use ifcforge_model::federate::{
    ElementMerge, FederateOptions, FederationReport, SpatialMerge, federate,
};
use ifcforge_model::{Model, OpenOptions, SchemaLibrary, Value};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn required(var: &str) -> bool {
    std::env::var(var).is_ok_and(|v| v == "1")
}

fn setup() -> Option<SchemaLibrary> {
    let dir = root().join("schemas");
    let all = ["IFC2X3_TC1", "IFC4_ADD2_TC1"];
    if !all.iter().all(|id| dir.join(format!("{id}.exp")).exists()) {
        assert!(!required("IFCFORGE_REQUIRE_SCHEMAS"), "schemas are missing");
        return None;
    }
    if !sample("4.0.2.1__Simple-Scene__Building-Architecture.ifc").exists() {
        assert!(!required("IFCFORGE_REQUIRE_SAMPLES"), "samples are missing");
        return None;
    }
    Some(SchemaLibrary::new(dir))
}

fn sample(name: &str) -> PathBuf {
    root().join("samples").join(name)
}

fn open(lib: &mut SchemaLibrary, name: &str) -> Model {
    Model::open(sample(name), lib, OpenOptions::default()).unwrap()
}

fn open_text(lib: &mut SchemaLibrary, text: String) -> Model {
    Model::open_source(Box::new(text.into_bytes()), lib, OpenOptions::default()).unwrap()
}

fn run(
    lib: &mut SchemaLibrary,
    models: &[&Model],
    spatial: SpatialMerge,
    elements: ElementMerge,
) -> (Model, FederationReport) {
    let options = FederateOptions {
        spatial,
        elements,
        ..FederateOptions::default()
    };
    let mut provide = |id: &str| lib.by_id(id);
    federate(models, &mut provide, &options).unwrap()
}

fn count(m: &Model, entity: &str) -> usize {
    m.instances_of(entity, true).unwrap().len()
}

fn names(m: &Model, entity: &str) -> Vec<String> {
    let mut v: Vec<String> = m
        .instances_of(entity, true)
        .unwrap()
        .into_iter()
        .filter_map(|i| match m.get(i, "Name") {
            Ok(Value::String(s)) => Some(s),
            _ => None,
        })
        .collect();
    v.sort();
    v
}

fn guids(m: &Model) -> (usize, usize) {
    let roots = m.instances_of("IfcRoot", true).unwrap();
    let set: HashSet<String> = roots
        .iter()
        .filter_map(|&i| match m.get(i, "GlobalId") {
            Ok(Value::String(s)) => Some(s),
            _ => None,
        })
        .collect();
    (roots.len(), set.len())
}

/// The rules a model breaks (kind, declaration, label).
fn broken(m: &Model) -> BTreeSet<String> {
    let v = m.validate(true).unwrap();
    assert!(
        v.instances.diagnostics.errors == 0,
        "instance errors: {:?}",
        &v.instances.diagnostics.list[..v.instances.diagnostics.list.len().min(5)]
    );
    v.rules
        .map(|r| {
            r.failures_by_rule
                .iter()
                .map(|(k, d, l, _, _)| format!("{k:?} {d}.{l}"))
                .collect()
        })
        .unwrap_or_default()
}

fn no_new_failures(result: &Model, inputs: &[&Model]) {
    let before: BTreeSet<String> = inputs.iter().flat_map(|m| broken(m)).collect();
    let after = broken(result);
    let new: Vec<_> = after.difference(&before).collect();
    assert!(new.is_empty(), "rules broken by the federation: {new:?}");
}

/// Every reference of the result points to an instance of it.
fn closed(m: &Model) {
    fn walk(v: &Value, m: &Model, bad: &mut Vec<u64>) {
        match v {
            Value::Ref(r) if !m.contains(*r) => bad.push(*r),
            Value::List(items) => items.iter().for_each(|i| walk(i, m, bad)),
            Value::Typed(_, inner) => walk(inner, m, bad),
            _ => {}
        }
    }
    let mut bad = Vec::new();
    for id in m.ids().collect::<Vec<_>>() {
        for r in m.instance(id).unwrap().body.records() {
            for p in &r.params {
                walk(p, m, &mut bad);
            }
        }
    }
    assert!(
        bad.is_empty(),
        "dangling references: {:?}",
        &bad[..bad.len().min(10)]
    );
}

const ARC: &str = "4.0.2.1__Simple-Scene__Building-Architecture.ifc";
const STR: &str = "4.0.2.1__Simple-Scene__Building-Structural.ifc";
const HVAC: &str = "4.0.2.1__Simple-Scene__Building-Hvac.ifc";

#[test]
fn disciplines_by_global_id() {
    let Some(mut lib) = setup() else { return };
    let a = open(&mut lib, ARC);
    let s = open(&mut lib, STR);
    let h = open(&mut lib, HVAC);
    let (m, report) = run(
        &mut lib,
        &[&a, &s, &h],
        SpatialMerge::GlobalId,
        ElementMerge::GlobalId,
    );
    println!("{}", report.to_json());
    assert_eq!(count(&m, "IfcProject"), 1);
    assert_eq!(count(&m, "IfcBuilding"), count(&a, "IfcBuilding"));
    assert_eq!(
        count(&m, "IfcBuildingStorey"),
        count(&a, "IfcBuildingStorey")
    );
    assert_eq!(count(&m, "IfcSite"), count(&a, "IfcSite"));
    let (roots, unique) = guids(&m);
    assert_eq!(roots, unique, "a GlobalId written twice");
    // Each storey is contained once in its building, each element once.
    for e in m.instances_of("IfcElement", true).unwrap() {
        let q = m.query();
        let n = q
            .used_in(e, "IfcRelContainedInSpatialStructure.RelatedElements")
            .unwrap()
            .len();
        assert!(n <= 1, "#{e} contained {n} times");
    }
    closed(&m);
    no_new_failures(&m, &[&a, &s, &h]);
}

#[test]
fn the_same_model_twice() {
    let Some(mut lib) = setup() else { return };
    let a = open(&mut lib, ARC);
    let b = open(&mut lib, ARC);
    let (m, report) = run(
        &mut lib,
        &[&a, &b],
        SpatialMerge::GlobalId,
        ElementMerge::GlobalId,
    );
    assert_eq!(count(&m, "IfcProduct"), count(&a, "IfcProduct"));
    assert_eq!(
        names(&m, "IfcPropertySet").len(),
        names(&a, "IfcPropertySet").len()
    );
    assert!(report.files[1].elements_merged > 0);
    closed(&m);
    no_new_failures(&m, &[&a]);
    // Kept apart: everything twice, with new GlobalIds.
    let (m, report) = run(
        &mut lib,
        &[&a, &b],
        SpatialMerge::Separate,
        ElementMerge::Keep,
    );
    assert_eq!(count(&m, "IfcProject"), 1);
    assert_eq!(count(&m, "IfcProduct"), 2 * count(&a, "IfcProduct"));
    let (roots, unique) = guids(&m);
    assert_eq!(roots, unique);
    assert!(report.files[1].global_ids_renewed > 0);
    closed(&m);
}

#[test]
fn spatial_elements_by_name_and_elements_by_position() {
    let Some(mut lib) = setup() else { return };
    let a = open(&mut lib, ARC);
    // The same building from another program: every GlobalId differs, and
    // lengths are in metres instead of millimetres.
    let text = std::fs::read_to_string(sample(ARC)).unwrap();
    let mut other = String::with_capacity(text.len());
    for line in text.lines() {
        let line = match line.find("('") {
            Some(i) if line[i + 2..].len() > 22 && line.as_bytes()[i + 24] == b'\'' => {
                let mut g: Vec<u8> = line[i + 2..i + 24].bytes().collect();
                g[21] = if g[21] == b'A' { b'B' } else { b'A' };
                format!(
                    "{}{}{}",
                    &line[..i + 2],
                    String::from_utf8(g).unwrap(),
                    &line[i + 24..]
                )
            }
            _ => line.to_string(),
        };
        other.push_str(&line);
        other.push('\n');
    }
    let metres = other.replace(
        "IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.)",
        "IFCSIUNIT(*,.LENGTHUNIT.,$,.METRE.)",
    );
    let metres = scale_lengths(&metres);
    let b = open_text(&mut lib, metres);
    let (m, report) = run(
        &mut lib,
        &[&a, &b],
        SpatialMerge::Name,
        ElementMerge::Position,
    );
    println!("{}", report.to_json());
    assert!(report.files[1].converted);
    assert_eq!(
        count(&m, "IfcBuildingStorey"),
        count(&a, "IfcBuildingStorey")
    );
    assert_eq!(count(&m, "IfcSite"), count(&a, "IfcSite"));
    let named = |m: &Model| {
        m.instances_of("IfcElement", true)
            .unwrap()
            .into_iter()
            .filter(|&e| matches!(m.get(e, "Name"), Ok(Value::String(s)) if !s.is_empty()))
            .filter(|&e| !matches!(m.get(e, "ObjectPlacement"), Ok(Value::Null)))
            .count()
    };
    let total = count(&a, "IfcElement");
    assert_eq!(
        count(&m, "IfcElement"),
        2 * total - named(&a),
        "{} elements of {total} merged",
        report.files[1].elements_merged
    );
    let (roots, unique) = guids(&m);
    assert_eq!(roots, unique);
    closed(&m);
    no_new_failures(&m, &[&a, &b]);
}

/// Every Cartesian point and length-valued number of a sample in
/// millimetres, written in metres (the values the samples use).
fn scale_lengths(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        if let Some(i) = line.find("IFCCARTESIANPOINT((") {
            let start = i + "IFCCARTESIANPOINT((".len();
            let end = line[start..].find(')').map_or(line.len(), |e| start + e);
            let coords: Vec<String> = line[start..end]
                .split(',')
                .map(|c| match c.trim().parse::<f64>() {
                    Ok(x) => format!("{:?}", x / 1000.0),
                    Err(_) => c.to_string(),
                })
                .collect();
            out.push_str(&line[..start]);
            out.push_str(&coords.join(","));
            out.push_str(&line[end..]);
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

#[test]
fn another_schema_is_migrated() {
    let Some(mut lib) = setup() else { return };
    let a = open(&mut lib, ARC);
    let h = open(&mut lib, "2.3.0.1__Simple-Scene__Building-Hvac.ifc");
    let (m, report) = run(
        &mut lib,
        &[&a, &h],
        SpatialMerge::GlobalId,
        ElementMerge::GlobalId,
    );
    assert_eq!(report.files[1].migrated_from.as_deref(), Some("IFC2X3"));
    assert_eq!(m.schema().name, a.schema().name);
    assert_eq!(
        count(&m, "IfcBuildingStorey"),
        count(&a, "IfcBuildingStorey")
    );
    closed(&m);
}

#[test]
fn an_element_in_both_gets_the_data_of_both() {
    let Some(mut lib) = setup() else { return };
    let a = open(&mut lib, ARC);
    // The same model, where one property set of the slab has one more
    // property.
    let text = std::fs::read_to_string(sample(ARC)).unwrap();
    let text = text.replace(
            "#52=IFCPROPERTYSET('0e$8R5fST3080JjRwmyWIc',#1,'Pset_SlabCommon',$,(#50,#51));",
            "#52=IFCPROPERTYSET('0e$8R5fST3080JjRwmyWIc',#1,'Pset_SlabCommon',$,(#50,#51,#99999));\n#99999=IFCPROPERTYSINGLEVALUE('AcousticRating',$,IFCLABEL('extra'),$);",
        );
    assert!(text.contains("#99999="));
    let b = open_text(&mut lib, text);
    let (m, report) = run(
        &mut lib,
        &[&a, &b],
        SpatialMerge::GlobalId,
        ElementMerge::GlobalId,
    );
    assert_eq!(report.files[1].properties_added, 1, "{}", report.to_json());
    assert_eq!(count(&m, "IfcProduct"), count(&a, "IfcProduct"));
    // The slab has one Pset_SlabCommon, with the extra property.
    let q = m.query();
    let mut found = false;
    for e in m.instances_of("IfcSlab", true).unwrap() {
        let mut seen = HashSet::new();
        for r in q
            .used_in(e, "IfcRelDefinesByProperties.RelatedObjects")
            .unwrap()
        {
            let Ok(Value::Ref(p)) = m.get(r, "RelatingPropertyDefinition") else {
                continue;
            };
            let Ok(Value::String(n)) = m.get(p, "Name") else {
                continue;
            };
            assert!(seen.insert(n.clone()), "#{e} has two sets named {n}");
            if let Ok(Value::List(props)) = m.get(p, "HasProperties") {
                for v in props {
                    if let Value::Ref(x) = v
                        && matches!(m.get(x, "Name"), Ok(Value::String(s)) if s == "AcousticRating")
                    {
                        found = true;
                    }
                }
            }
        }
    }
    assert!(found, "the extra property is lost");
    closed(&m);
    no_new_failures(&m, &[&a, &b]);
}

/// `text` with other `GlobalId`s for its type objects and for the first
/// element they type (ending with `own`), which shares its type with the
/// second one.
fn other_types(text: &str, own: &str) -> String {
    let rels: Vec<&str> = text
        .lines()
        .filter(|l| l.contains("IFCRELDEFINESBYTYPE("))
        .take(2)
        .collect();
    let element = |l: &str| {
        l.split("(#")
            .nth(1)
            .and_then(|r| r.split([',', ')']).next())
            .unwrap()
            .to_string()
    };
    let (e1, e2) = (element(rels[0]), element(rels[1]));
    let first = format!("#{e1}=");
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        if line == rels[1] {
            continue;
        }
        let line = if line == rels[0] {
            line.replacen(&format!("(#{e1})"), &format!("(#{e1},#{e2})"), 1)
        } else {
            line.to_string()
        };
        let name = line
            .split_once('=')
            .map(|(_, r)| r.split('(').next().unwrap_or("").trim())
            .unwrap_or("");
        let ty = name.ends_with("TYPE") && name != "IFCRELDEFINESBYTYPE";
        let mine = line.starts_with(&first);
        match line.find("('") {
            Some(i) if ty || mine => {
                let last = i + 2 + 21;
                let c = if mine {
                    own
                } else if &line[last..=last] == "A" {
                    "B"
                } else {
                    "A"
                };
                out.push_str(&line[..last]);
                out.push_str(c);
                out.push_str(&line[last + 1..]);
            }
            _ => out.push_str(&line),
        }
        out.push('\n');
    }
    out
}

#[test]
fn an_element_typed_in_several_models_keeps_one_type() {
    let Some(mut lib) = setup() else { return };
    let a = open(&mut lib, ARC);
    // The same elements typed by other types, twice, one of them with an
    // element of each model's own: the third model's types merge into the
    // second's, whose other elements are typed in the first.
    let text = std::fs::read_to_string(sample(ARC)).unwrap();
    let b = open_text(&mut lib, other_types(&text, "x"));
    let c = open_text(&mut lib, other_types(&text, "y"));
    let (m, _) = run(
        &mut lib,
        &[&a, &b, &c],
        SpatialMerge::GlobalId,
        ElementMerge::GlobalId,
    );
    let q = m.query();
    let mut typed = 0;
    for e in m.instances_of("IfcObject", true).unwrap() {
        let n = q
            .used_in(e, "IfcRelDefinesByType.RelatedObjects")
            .unwrap()
            .len();
        assert!(n <= 1, "#{e} has {n} types");
        typed += n;
    }
    assert!(typed > 0);
    closed(&m);
    no_new_failures(&m, &[&a, &b, &c]);
    // IFC2x allows one type per object: the federation, converted, is
    // valid.
    let mut provide = |id: &str| lib.by_id(id);
    let (x, report) = ifcforge_model::migrate::migrate(
        &m,
        "IFC2X_ADD1",
        &mut provide,
        &ifcforge_model::migrate::MigrateOptions::new(),
    )
    .unwrap();
    let v = x.validate(true).unwrap();
    assert!(v.is_valid(), "{v:?}\n{}", report.to_json());
}

/// The ten models of the sample scene, federated with spatial elements by
/// name: placements replaced twice (into the base's coordinates, then
/// under a merged storey) leave nothing unused behind (buildingSMART rule
/// IFC106), and an object decomposed in two models is decomposed once
/// (IFC2x3 IfcRoof WR1).
#[test]
fn the_whole_scene_leaves_nothing_unused() {
    let Some(mut lib) = setup() else { return };
    for version in ["2.3.0.1", "4.0.2.1"] {
        let mut files: Vec<String> = std::fs::read_dir(root().join("samples"))
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.starts_with(&format!("{version}__Simple-Scene__")))
            .collect();
        files.sort_by_key(|n| !n.contains("Building-Architecture"));
        assert_eq!(files.len(), 10, "{files:?}");
        let models: Vec<Model> = files.iter().map(|n| open(&mut lib, n)).collect();
        let refs: Vec<&Model> = models.iter().collect();
        let (m, report) = run(&mut lib, &refs, SpatialMerge::Name, ElementMerge::GlobalId);
        let unused: Vec<u64> = ["IfcAxis2Placement3D", "IfcCartesianPoint", "IfcDirection"]
            .iter()
            .flat_map(|e| m.instances_of(e, true).unwrap())
            .filter(|&i| m.query().used_in(i, "").unwrap().is_empty())
            .collect();
        // The points and directions of the base's own unused resources,
        // if any, were there before.
        let before: usize = models
            .iter()
            .map(|s| {
                ["IfcAxis2Placement3D", "IfcCartesianPoint", "IfcDirection"]
                    .iter()
                    .flat_map(|e| s.instances_of(e, true).unwrap())
                    .filter(|&i| s.query().used_in(i, "").unwrap().is_empty())
                    .count()
            })
            .sum();
        assert!(
            unused.len() <= before,
            "{version}: {} unused resources, {before} in the models: {:?}\n{}",
            unused.len(),
            &unused[..unused.len().min(10)],
            report.to_json()
        );
        let mut decomposed = HashSet::new();
        for r in m.instances_of("IfcRelAggregates", true).unwrap() {
            let Ok(Value::Ref(o)) = m.get(r, "RelatingObject") else {
                continue;
            };
            assert!(decomposed.insert(o), "{version}: #{o} decomposed twice");
        }
        closed(&m);
        no_new_failures(&m, &refs);
    }
}
