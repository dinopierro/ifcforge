// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Migration between schema versions, on the buildingSMART samples
//! (scripts/fetch-samples.sh) and the published schemas
//! (scripts/fetch-schemas.sh): the built-in tables name entities and
//! attributes that exist, and every sample migrates to every other IFC
//! generation into a model that is valid in the target schema.

use std::path::PathBuf;
use std::rc::Rc;

use ifcforge_model::migrate::{self, Generation, MigrateOptions, Verdict};
use ifcforge_model::{Model, ModelError, OpenOptions, SchemaIr, SchemaLibrary};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn required(var: &str) -> bool {
    std::env::var(var).is_ok_and(|v| v == "1")
}

fn library() -> Option<SchemaLibrary> {
    let dir = root().join("schemas");
    let all = ["IFC2X3_TC1", "IFC4_ADD2_TC1", "IFC4X3_ADD2"];
    if all.iter().all(|id| dir.join(format!("{id}.exp")).exists()) {
        Some(SchemaLibrary::new(dir))
    } else {
        assert!(!required("IFCFORGE_REQUIRE_SCHEMAS"), "schemas are missing");
        None
    }
}

fn has_attribute(ir: &SchemaIr, entity: &str, attribute: &str) -> bool {
    ir.entity_by_name(entity).is_some_and(|e| {
        e.layout
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(attribute))
    })
}

#[test]
fn built_in_tables_name_what_exists() {
    let Some(mut lib) = library() else { return };
    let pairs = [
        (Generation::Ifc2x2, Generation::Ifc2x3),
        (Generation::Ifc2x3, Generation::Ifc2x2),
        (Generation::Ifc4x4, Generation::Ifc4x3),
        (Generation::Ifc2x3, Generation::Ifc4),
        (Generation::Ifc4, Generation::Ifc2x3),
        (Generation::Ifc4, Generation::Ifc4x3),
        (Generation::Ifc4x3, Generation::Ifc4),
    ];
    for t in migrate::table::builtin_tables() {
        t.expect("a built-in table that parses");
    }
    let mut tables: Vec<_> = pairs
        .iter()
        .map(|&(from, to)| {
            let t = migrate::table::builtin(from, to).expect("a built-in table");
            (t, from.canonical(), to.canonical())
        })
        .collect();
    // The table below a generation: IFC2x2 down to IFC2x.
    tables.push((
        migrate::table::builtin_named("IFC2X2-IFC2X").expect("a built-in table"),
        "IFC2X2_ADD1",
        "IFC2X_ADD1",
    ));
    for (t, from, to) in tables {
        let s = lib.by_id(from).unwrap();
        let d = lib.by_id(to).unwrap();
        let mut bad = Vec::new();
        let src = |n: &str| s.entity_by_name(n).is_some();
        let dst = |n: &str| d.entity_by_name(n).is_some();
        for (a, b) in &t.entities {
            if !src(a) || !dst(b) {
                bad.push(format!("entity {a} {b}"));
            }
        }
        for (e, old, new) in &t.attributes {
            // The new name is that of the target entity the source one
            // becomes (renamed or not).
            let target = t.entities.get(e).cloned().unwrap_or_else(|| e.clone());
            let new_ok = has_attribute(&d, &target, new)
                || d.entities.iter().any(|x| {
                    d.entity_by_name(&target)
                        .is_some_and(|te| d.is_subtype_of(x.id, te.id))
                        && has_attribute(&d, &x.name, new)
                });
            let old_ok = has_attribute(&s, e, old)
                || s.entities.iter().any(|x| {
                    s.entity_by_name(e)
                        .is_some_and(|se| s.is_subtype_of(x.id, se.id))
                        && has_attribute(&s, &x.name, old)
                });
            if !old_ok || !new_ok {
                bad.push(format!("attribute {e}.{old} {new}"));
            }
        }
        for (e, a, _) in &t.defaults {
            if !has_attribute(&d, e, a) {
                bad.push(format!("default {e}.{a}"));
            }
        }
        for (e, a, _, _) in &t.strings {
            if !has_attribute(&d, e, a) {
                bad.push(format!("string {e}.{a}"));
            }
        }
        for (a, b) in &t.fallbacks {
            if !src(a) || !dst(b) {
                bad.push(format!("fallback {a} {b}"));
            }
        }
        for (e, a) in &t.name_into {
            if !has_attribute(&d, e, a) {
                bad.push(format!("name-into {e} {a}"));
            }
        }
        for e in t
            .transforms
            .keys()
            .chain(t.inline.keys())
            .chain(&t.absorbed)
        {
            if !src(e) {
                bad.push(format!("source entity {e}"));
            }
        }
        for e in &t.specialize {
            if !src(e) {
                bad.push(format!("specialize {e}"));
            }
        }
        for (e, all) in &t.adjust {
            for what in all {
                let known = [
                    "true-north-2d",
                    "virtual-element",
                    "unique-names",
                    "property-moves",
                    "standard-properties",
                    "attribute-moves",
                    "address-pset",
                    "material-elements",
                    "ports-connected",
                    "own-placement",
                    "single-decomposition",
                    "boundaries-2d-composite",
                    "compound-angles",
                    "csg-solids",
                    "directrix-range",
                ];
                if !dst(e) || !known.contains(&what.as_str()) {
                    bad.push(format!("adjust {e} {what}"));
                }
            }
        }
        // Deprecated attributes are named as in the target.
        for (e, a) in &t.unsets {
            if !has_attribute(&d, e, a) {
                bad.push(format!("unset {e}.{a}"));
            }
        }
        for (e, a, _, _, ty) in &t.into_psets {
            if !has_attribute(&d, e, a) || d.type_by_name(ty).is_none() {
                bad.push(format!("attribute-into {e}.{a} {ty}"));
            }
        }
        // The value types of standard properties exist on both sides.
        for (p, n, old, new) in &t.retypes {
            if s.type_by_name(old).is_none() || d.type_by_name(new).is_none() {
                bad.push(format!("property-type {p}.{n} {old} {new}"));
            }
        }
        for (a, b) in &t.wider {
            if s.type_by_name(a).is_none() || d.type_by_name(b).is_none() {
                bad.push(format!("wider {a} {b}"));
            }
        }
        for (e, a, w, inner) in &t.wraps {
            if !has_attribute(&d, e, a) || !has_attribute(&d, w, inner) {
                bad.push(format!("wrap {e}.{a} {w} {inner}"));
            }
        }
        assert!(bad.is_empty(), "{}: {bad:?}", t.name);
    }
}

/// Rules of a newer schema that some valid samples of an older one cannot
/// follow (the information is not in the source).
fn known_gap(sample: &str, target: &str) -> bool {
    // IFC4.3 requires a surface feature to adhere to an element and not to
    // be contained in the spatial structure; the IFC4 sample contains its
    // line markings in the road. So does IFC4.4.
    sample.contains("4.0.2.1__Simple-Scene__Infra-Road")
        && (target == "IFC4X3_ADD2" || target == "IFC4X4_PREVIEW")
}

#[test]
fn every_sample_migrates_to_every_generation() {
    let Some(lib) = library() else { return };
    let lib = std::cell::RefCell::new(lib);
    let list = std::fs::read_to_string(root().join("crates/ifcforge-step/samples.tsv")).unwrap();
    let mut done = 0;
    for name in list
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split('\t').next())
    {
        let path = root().join("samples").join(name);
        if !path.exists() {
            assert!(!required("IFCFORGE_REQUIRE_SAMPLES"), "{name} is missing");
            continue;
        }
        let mut resolve = |declared: Option<&str>| {
            lib.borrow_mut()
                .for_file_schema(declared.unwrap_or(""))
                .map_err(|e| e.to_string())
        };
        let model = Model::open_with(
            Box::new(ifcforge_step::FileSource::open(&path).unwrap()),
            OpenOptions {
                read_only: true,
                ..OpenOptions::default()
            },
            &mut resolve,
        )
        .unwrap();
        for target in [
            "IFC2X_ADD1",
            "IFC2X2_ADD1",
            "IFC2X3_TC1",
            "IFC4_ADD2_TC1",
            "IFC4X3_ADD2",
            "IFC4X4_PREVIEW",
        ] {
            let mut provide =
                |id: &str| -> Result<Rc<SchemaIr>, ModelError> { lib.borrow_mut().by_id(id) };
            let mut options = MigrateOptions::new();
            // A small budget: the steps spill to temporary files.
            options.open.memory_budget = Some(1 << 20);
            let (out, mut report) =
                migrate::migrate(&model, target, &mut provide, &options).unwrap();
            assert_eq!(
                Generation::of(&out.schema().name),
                Generation::of(target),
                "{name}"
            );
            let v = out.validate(true).unwrap();
            report.set_validation(&v, 20);
            if !known_gap(name, target) {
                assert!(
                    v.is_valid(),
                    "{name} -> {target}: {:?}",
                    report.validation.as_ref().map(|r| &r.problems)
                );
            }
            // Same generation: nothing changes.
            let same = Generation::of(&model.schema().name) == Generation::of(target);
            if same {
                assert_eq!(report.verdict, Verdict::Unchanged, "{name} -> {target}");
                assert_eq!(out.len(), model.len());
            }
            // The report is consistent and serializes.
            let last = report.steps.last().unwrap();
            assert_eq!(
                last.instances_written as usize,
                out.len(),
                "{name} -> {target}"
            );
            assert!(report.to_json().starts_with('{'));
            assert!(report.to_html().contains("<html"));
            done += 1;
        }
    }
    eprintln!("{done} migrations");
}

/// A small IFC4.4 model with what IFC4.3 does not have: a tunnel with a
/// part, a geoscience feature and a dataset.
const TUNNEL: &str = "ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('ViewDefinition [ReferenceView]'),'2;1');
FILE_NAME('tunnel.ifc','2026-12-12T00:00:00',(''),(''),'ifcforge','ifcforge','');
FILE_SCHEMA(('IFC4X4_PREVIEW_20261126'));
ENDSEC;
DATA;
#1=IFCPROJECT('2u$7jFyl1EYQ8iv9kpXBYm',$,'Tunnel project',$,$,$,$,(#4),#2);
#2=IFCUNITASSIGNMENT((#3));
#3=IFCSIUNIT(*,.LENGTHUNIT.,$,.METRE.);
#4=IFCGEOMETRICREPRESENTATIONCONTEXT($,'Model',3,1.E-05,#5,$);
#5=IFCAXIS2PLACEMENT3D(#6,$,$);
#6=IFCCARTESIANPOINT((0.,0.,0.));
#7=IFCSITE('0Oe0QKD3j2ZRGZhCsrLqJ3',$,'Site',$,$,#8,$,$,.ELEMENT.,$,$,$,$,$);
#8=IFCLOCALPLACEMENT($,#5);
#9=IFCTUNNEL('3HfLJ8Ffj5Gx8Ud3cPCuCh',$,'Main tunnel',$,$,#10,$,$,.ELEMENT.,.ROAD.);
#10=IFCLOCALPLACEMENT(#8,#5);
#11=IFCTUNNELPART('1kQq$1GZr7qOFTpmZqZCpU',$,'Portal',$,$,#12,$,$,.ELEMENT.,.LONGITUDINAL.,.PORTAL.);
#12=IFCLOCALPLACEMENT(#10,#5);
#13=IFCRELAGGREGATES('2bOXJpNTnEaeVo6rdURZy2',$,$,$,#1,(#7));
#14=IFCRELAGGREGATES('0dq5xWTqT7cvdVWPWkAh7u',$,$,$,#7,(#9));
#15=IFCRELAGGREGATES('1Jd3YdFhb4gemDjI2O8Hj1',$,$,$,#9,(#11));
#16=IFCGEOSCIENCEFEATURE('0Ap0mzhVz6CRmB$vb4XlqF',$,'Fault zone',$,$,#10,$,$,.FAULT.);
#18=IFCRELCONTAINEDINSPATIALSTRUCTURE('3vUYK$x2v8yhGL0bxxzV9W',$,$,$,(#16),#9);
#20=IFCDATASETINFORMATION('DS-1','Borehole logs',$,$,$,$,$,$,$,$,$,$,$,$,$,$,$,$);
#21=IFCDATASETREFERENCE('https://example.org/logs.csv','L-1',$,$,#20,$);
#22=IFCRELASSOCIATESDATASET('2C7oAfa7r1VBhBYgGrJS_m',$,$,$,(#16),#21);
ENDSEC;
END-ISO-10303-21;
";

#[test]
fn ifc4x4_comes_down_to_ifc4x3() {
    let Some(mut lib) = library() else { return };
    if !root().join("schemas/IFC4X4_PREVIEW.exp").exists() {
        assert!(
            !required("IFCFORGE_REQUIRE_SCHEMAS"),
            "IFC4X4_PREVIEW is missing"
        );
        return;
    }
    let model = Model::open_source(
        Box::new(TUNNEL.as_bytes().to_vec()),
        &mut lib,
        OpenOptions::default(),
    )
    .unwrap();
    assert!(model.validate(true).unwrap().is_valid());
    let lib = std::cell::RefCell::new(lib);
    let mut provide = |id: &str| -> Result<Rc<SchemaIr>, ModelError> { lib.borrow_mut().by_id(id) };
    let (out, report) =
        migrate::migrate(&model, "IFC4X3_ADD2", &mut provide, &MigrateOptions::new()).unwrap();
    assert_eq!(out.schema().name, "IFC4X3_ADD2");
    let v = out.validate(true).unwrap();
    assert!(v.is_valid(), "{:?}", report.to_json());
    let one = |e: &str| out.instances_of(e, false).unwrap();
    assert_eq!(one("IfcFacility").len(), 1);
    assert_eq!(one("IfcFacilityPartCommon").len(), 1);
    assert_eq!(one("IfcBuildingElementProxy").len(), 1);
    assert_eq!(one("IfcDocumentReference").len(), 1);
    assert_eq!(one("IfcRelAssociatesDocument").len(), 1);
    // What the tunnel and the feature were is kept in ObjectType.
    let text = String::from_utf8(out.write_step(Vec::new()).unwrap()).unwrap();
    assert!(
        text.contains("'IfcTunnel'") || text.contains("'IFCTUNNEL'"),
        "{text}"
    );
}

/// An IFC2x3 file with what IFC4 deprecates or requires otherwise.
const IFC2X3_CHANGES: &str = r#"ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('ViewDefinition [CoordinationView]'),'2;1');
FILE_NAME('changes.ifc','2026-12-12T00:00:00',(''),(''),'ifcforge','ifcforge','');
FILE_SCHEMA(('IFC2X3'));
ENDSEC;
DATA;
#1=IFCPERSON($,'Doe',$,$,$,$,$,$);
#2=IFCORGANIZATION($,'ifcforge',$,$,$);
#3=IFCPERSONANDORGANIZATION(#1,#2,$);
#4=IFCAPPLICATION(#2,'1','ifcforge','ifcforge');
#5=IFCOWNERHISTORY(#3,#4,$,.NOCHANGE.,$,$,$,0);
#6=IFCSIUNIT(*,.LENGTHUNIT.,$,.METRE.);
#7=IFCMONETARYUNIT(.EUR.);
#8=IFCUNITASSIGNMENT((#6,#7));
#9=IFCCARTESIANPOINT((0.,0.,0.));
#10=IFCAXIS2PLACEMENT3D(#9,$,$);
#11=IFCDIRECTION((0.,1.,0.));
#12=IFCGEOMETRICREPRESENTATIONCONTEXT($,'Model',3,1.E-05,#10,#11);
#13=IFCPROJECT('2u$7jFyl1EYQ8iv9kpXBYm',#5,'Project',$,$,$,$,(#12),#8);
#14=IFCLOCALPLACEMENT($,#10);
#15=IFCSITE('0YvctVUKr0kugbFTf53O9L',#5,'Site',$,$,#14,$,$,.ELEMENT.,$,$,$,$,$);
#16=IFCLOCALPLACEMENT(#14,#10);
#17=IFCBUILDING('2FCZDorxHDT8NI01kdXi8P',#5,'Building',$,$,#16,$,$,.ELEMENT.,$,$,#58);
#18=IFCLOCALPLACEMENT(#16,#10);
#19=IFCBUILDINGSTOREY('0DWgwt6o1FOx7466fPk$jl',#5,'Storey',$,$,#18,$,$,.ELEMENT.,3.);
#20=IFCRELAGGREGATES('1Kx8n4Szj7QhqqnRV7YQXz',#5,$,$,#13,(#15));
#21=IFCRELAGGREGATES('2Kx8n4Szj7QhqqnRV7YQXz',#5,$,$,#15,(#17));
#22=IFCRELAGGREGATES('3Kx8n4Szj7QhqqnRV7YQXz',#5,$,$,#17,(#19));
#23=IFCLOCALPLACEMENT(#18,#10);
#24=IFCSPACE('1Q8y5S6lz3d9ijkW$yMTJw',#5,'Space',$,$,#23,$,$,.ELEMENT.,.INTERNAL.,$);
#25=IFCRELAGGREGATES('0Lx8n4Szj7QhqqnRV7YQXz',#5,$,$,#19,(#24));
#26=IFCRELSPACEBOUNDARY('3Ym$v9Re95Ixz7nZVHC5Vo',#5,$,$,#24,$,$,.VIRTUAL.,.INTERNAL.);
#27=IFCDOORSTYLE('2Rm$v9Re95Ixz7nZVHC5Vo',#5,'Door style',$,$,(#62,#63),$,$,.SINGLE_SWING_LEFT.,.WOOD.,.F.,.F.);
#28=IFCLOCALPLACEMENT(#18,#10);
#29=IFCDOOR('1Rm$v9Re95Ixz7nZVHC5Vo',#5,'Door',$,$,#28,$,$,1.,1.);
#30=IFCRELDEFINESBYTYPE('0Rm$v9Re95Ixz7nZVHC5Vo',#5,$,$,(#29),#27);
#31=IFCPIPESEGMENTTYPE('3Rm$v9Re95Ixz7nZVHC5Vo',#5,'Pipe',$,$,$,$,$,$,.RIGIDSEGMENT.);
#32=IFCLOCALPLACEMENT(#18,#10);
#33=IFCFLOWSEGMENT('1Sm$v9Re95Ixz7nZVHC5Vo',#5,'Pipe run',$,$,#32,$,$);
#34=IFCRELDEFINESBYTYPE('0Sm$v9Re95Ixz7nZVHC5Vo',#5,$,$,(#33),#31);
#35=IFCRELCONTAINEDINSPATIALSTRUCTURE('2Sm$v9Re95Ixz7nZVHC5Vo',#5,$,$,(#29,#33,#53),#19);
#36=IFCCOLOURRGB($,1.,0.,0.);
#37=IFCSURFACESTYLESHADING(#36);
#38=IFCSURFACESTYLE('Red',.BOTH.,(#37));
#39=IFCPRESENTATIONSTYLEASSIGNMENT((#38));
#40=IFCSTYLEDITEM($,(#39),'Style');
#41=IFCPROPERTYSINGLEVALUE('Note',$,IFCLABEL('LONG'),$);
#42=IFCPROPERTYSET('3Sm$v9Re95Ixz7nZVHC5Vo',#5,'Notes',$,(#41));
#43=IFCRELDEFINESBYPROPERTIES('1Tm$v9Re95Ixz7nZVHC5Vo',#5,$,$,(#29),#42);
#44=IFCPROPERTYSINGLEVALUE('A',$,IFCLABEL('1'),$);
#45=IFCPROPERTYSINGLEVALUE('A',$,IFCLABEL('2'),$);
#46=IFCPROPERTYSET('0Um$v9Re95Ixz7nZVHC5Vo',#5,'Notes',$,(#44,#45));
#47=IFCRELDEFINESBYPROPERTIES('1Um$v9Re95Ixz7nZVHC5Vo',#5,$,$,(#29),#46);
#48=IFCPROPERTYSINGLEVALUE('FloorCovering',$,IFCLABEL('Tiles'),$);
#49=IFCPROPERTYSINGLEVALUE('Reference',$,IFCIDENTIFIER('S1'),$);
#50=IFCPROPERTYSET('2Um$v9Re95Ixz7nZVHC5Vo',#5,'Pset_SpaceCommon',$,(#48,#49));
#51=IFCRELDEFINESBYPROPERTIES('3Um$v9Re95Ixz7nZVHC5Vo',#5,$,$,(#24),#50);
#52=IFCLOCALPLACEMENT(#18,#10);
#53=IFCSTAIRFLIGHT('0Vm$v9Re95Ixz7nZVHC5Vo',#5,'Flight',$,$,#52,$,$,16,15,0.18,0.28);
#54=IFCMATERIAL('Steel');
#55=IFCMATERIAL('Wood');
#56=IFCMATERIALLIST((#54,#55));
#57=IFCRELASSOCIATESMATERIAL('1Vm$v9Re95Ixz7nZVHC5Vo',#5,$,$,(#29),#56);
#58=IFCPOSTALADDRESS($,$,$,$,('Main street 1'),$,'Turin',$,'10100','IT');
#59=IFCDISTRIBUTIONPORT('2Vm$v9Re95Ixz7nZVHC5Vo',#5,'Port',$,$,$,$,.SOURCE.);
#60=IFCRELCONNECTSPORTTOELEMENT('3Vm$v9Re95Ixz7nZVHC5Vo',#5,$,$,#59,#33);
#61=IFCPROPERTYSET('0Wm$v9Re95Ixz7nZVHC5Vo',#5,'Pset_DoorCommon',$,(#49));
#62=IFCDOORLININGPROPERTIES('1Wm$v9Re95Ixz7nZVHC5Vo',#5,'Lining',$,0.1,0.05,$,$,$,$,$,$,$,$,$);
#65=IFCLOCALPLACEMENT(#18,#10);
#66=IFCSPACE('3Xm$v9Re95Ixz7nZVHC5Vo',#5,'Second space',$,$,#65,$,$,.ELEMENT.,.INTERNAL.,$);
#67=IFCRELAGGREGATES('2Xm$v9Re95Ixz7nZVHC5Vo',#5,$,$,#19,(#66));
#63=IFCDOORLININGPROPERTIES('2Wm$v9Re95Ixz7nZVHC5Vo',#5,'Empty lining',$,$,$,$,$,$,$,$,$,$,$,$);
ENDSEC;
END-ISO-10303-21;
"#;

/// The property sets named `name` of `out`, with their property names.
fn psets(out: &Model, name: &str) -> Vec<(u64, Vec<String>)> {
    use ifcforge_step::Value;
    let mut v = Vec::new();
    for p in out.instances_of("IfcPropertySet", false).unwrap() {
        if out.get(p, "Name").unwrap() != Value::String(name.into()) {
            continue;
        }
        let Value::List(props) = out.get(p, "HasProperties").unwrap() else {
            panic!()
        };
        let names = props
            .iter()
            .map(|r| match r {
                Value::Ref(r) => match out.get(*r, "Name").unwrap() {
                    Value::String(s) => s,
                    x => panic!("{x:?}"),
                },
                x => panic!("{x:?}"),
            })
            .collect();
        v.push((p, names));
    }
    v
}

/// IFC2X3_CHANGES converted to `target`, checked against its schema.
fn changes_to(target: &str) -> Option<Model> {
    let mut lib = library()?;
    let text = IFC2X3_CHANGES.replace("'LONG'", &format!("'{}'", "L".repeat(300)));
    let model = Model::open_source(
        Box::new(text.into_bytes()),
        &mut lib,
        OpenOptions::default(),
    )
    .unwrap();
    let lib = std::cell::RefCell::new(lib);
    let mut provide = |id: &str| -> Result<Rc<SchemaIr>, ModelError> { lib.borrow_mut().by_id(id) };
    let (out, report) =
        migrate::migrate(&model, target, &mut provide, &MigrateOptions::new()).unwrap();
    let v = out.validate(true).unwrap();
    assert!(
        v.is_valid(),
        "{target}: {v:?}\n{:?}\n{}",
        v.instances
            .diagnostics
            .list
            .iter()
            .take(5)
            .collect::<Vec<_>>(),
        report.to_json()
    );
    Some(out)
}

#[test]
fn ifc2x3_becomes_what_ifc4_requires() {
    use ifcforge_step::Value;
    let Some(out) = changes_to("IFC4_ADD2_TC1") else {
        return;
    };
    // One property set of a name per object, one property of a name per set.
    let notes = psets(&out, "Notes");
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(psets(&out, "Notes (2)")[0].1, ["A"]);
    // Coverings moved out of Pset_SpaceCommon.
    assert_eq!(psets(&out, "Pset_SpaceCommon")[0].1, ["Reference"]);
    assert_eq!(
        psets(&out, "Pset_SpaceCoveringRequirements")[0].1,
        ["FloorCovering"]
    );
    // Stair counts and sizes are properties.
    let flight = out.instances_of("IfcStairFlight", false).unwrap()[0];
    assert_eq!(out.get(flight, "NumberOfRisers").unwrap(), Value::Null);
    assert_eq!(
        psets(&out, "Pset_StairFlightCommon")[0].1,
        [
            "NumberOfRiser",
            "NumberOfTreads",
            "RiserHeight",
            "TreadLength"
        ]
    );
    let n = |e: &str| out.instances_of(e, false).unwrap().len();
    // Styles became types, generic elements what their type names.
    assert_eq!(n("IfcDoorType"), 1);
    assert_eq!(n("IfcMaterialList"), 0);
    assert_eq!(n("IfcMaterialConstituentSet"), 1);
    assert_eq!(n("IfcDoorStyle"), 0);
    assert_eq!(n("IfcPipeSegment"), 1);
    assert_eq!(n("IfcFlowSegment"), 0);
    assert_eq!(n("IfcPresentationStyleAssignment"), 0);
    // The virtual boundary has its element, contained in the space.
    assert_eq!(n("IfcVirtualElement"), 1);
    let v = out.instances_of("IfcVirtualElement", false).unwrap()[0];
    let rel = out
        .query()
        .used_in(v, "IfcRelContainedInSpatialStructure.RelatedElements")
        .unwrap();
    assert_eq!(rel.len(), 1);
    assert_eq!(
        out.get(rel[0], "RelatingStructure").unwrap(),
        ifcforge_step::Value::Ref(24)
    );
    let step = String::from_utf8(out.write_step(Vec::new()).unwrap()).unwrap();
    // The currency as text, the long label as a text, the true north 2D.
    assert!(step.contains("IFCMONETARYUNIT('EUR')"), "{step}");
    assert!(step.contains("IFCTEXT('LLLL"), "{step}");
    let north = out.get(12, "TrueNorth").unwrap();
    let ifcforge_step::Value::Ref(d) = north else {
        panic!("{north:?}")
    };
    let ifcforge_step::Value::List(r) = out.get(d, "DirectionRatios").unwrap() else {
        panic!()
    };
    assert_eq!(r.len(), 2);
}

#[test]
fn ifc2x3_becomes_what_ifc4x3_requires() {
    use ifcforge_step::Value;
    let Some(out) = changes_to("IFC4X3_ADD2") else {
        return;
    };
    let n = |e: &str| out.instances_of(e, false).unwrap().len();
    // Deprecated entities replaced (rule IFC102).
    for e in [
        "IfcPostalAddress",
        "IfcRelConnectsPortToElement",
        "IfcDoorLiningProperties",
        "IfcMaterialList",
    ] {
        assert_eq!(n(e), 0, "{e}");
    }
    assert_eq!(
        psets(&out, "Pset_Address")[0].1,
        ["Town", "PostalCode", "Country", "AddressLines"]
    );
    let nests = out.instances_of("IfcRelNests", false).unwrap();
    assert!(
        nests
            .iter()
            .any(|&r| out.get(r, "RelatingObject").unwrap() == Value::Ref(33))
    );
    // The lining with values became a property set, the empty one is no
    // longer one of the type.
    assert_eq!(
        psets(&out, "Pset_DoorLiningProperties")[0].1,
        ["LiningDepth", "LiningThickness"]
    );
    let ty = out.instances_of("IfcDoorType", false).unwrap()[0];
    let Value::List(sets) = out.get(ty, "HasPropertySets").unwrap() else {
        panic!()
    };
    assert_eq!(sets.len(), 1);
    assert_eq!(n("IfcRelDefinesByProperties"), 7);
    // Deprecated attributes moved.
    assert_eq!(out.get(19, "Elevation").unwrap(), Value::Null);
    assert_eq!(
        psets(&out, "Pset_BuildingStoreyCommon")[0].1,
        ["ElevationOfFFLRelative"]
    );
    assert_eq!(out.get(17, "BuildingAddress").unwrap(), Value::Null);
}

#[test]
fn ifc2x3_becomes_what_ifc2x_requires() {
    use ifcforge_step::Value;
    let Some(out) = changes_to("IFC2X_ADD1") else {
        return;
    };
    // The storey had two aggregations: one, with both spaces.
    let q = out.query();
    let rels = q.used_in(19, "IfcRelDecomposes.RelatingObject").unwrap();
    assert_eq!(rels.len(), 1);
    let Value::List(spaces) = out.get(rels[0], "RelatedObjects").unwrap() else {
        panic!()
    };
    assert_eq!(spaces.len(), 2);
    // Materials are for elements only.
    assert_eq!(
        out.instances_of("IfcRelAssociatesMaterial", false)
            .unwrap()
            .len(),
        1
    );
}

/// An IFC4 file with standard properties that IFC4.3 renamed, retyped or
/// no longer has.
const IFC4_PROPERTIES: &str = "ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('ViewDefinition [ReferenceView]'),'2;1');
FILE_NAME('properties.ifc','2026-12-12T00:00:00',(''),(''),'ifcforge','ifcforge','');
FILE_SCHEMA(('IFC4'));
ENDSEC;
DATA;
#1=IFCPROJECT('2u$7jFyl1EYQ8iv9kpXBYm',$,'Project',$,$,$,$,(#4),#2);
#2=IFCUNITASSIGNMENT((#3));
#3=IFCSIUNIT(*,.LENGTHUNIT.,$,.METRE.);
#4=IFCGEOMETRICREPRESENTATIONCONTEXT($,'Model',3,1.E-05,#5,$);
#5=IFCAXIS2PLACEMENT3D(#6,$,$);
#6=IFCCARTESIANPOINT((0.,0.,0.));
#7=IFCBUILDING('0Oe0QKD3j2ZRGZhCsrLqJ3',$,'Building',$,$,$,$,$,.ELEMENT.,$,$,$);
#8=IFCRELAGGREGATES('2bOXJpNTnEaeVo6rdURZy2',$,$,$,#1,(#7));
#10=IFCPROPERTYSINGLEVALUE('NumberOfStoreys',$,IFCINTEGER(4),$);
#11=IFCPROPERTYSET('3HfLJ8Ffj5Gx8Ud3cPCuCh',$,'Pset_BuildingCommon',$,(#10));
#12=IFCPROPERTYSINGLEVALUE('FinishColor',$,IFCLABEL('White'),$);
#13=IFCPROPERTYSET('1kQq$1GZr7qOFTpmZqZCpU',$,'Pset_AirTerminalTypeCommon',$,(#12));
#14=IFCPROPERTYSINGLEVALUE('ConnectionSize',$,IFCLENGTHMEASURE(0.),$);
#15=IFCPROPERTYSINGLEVALUE('Length',$,IFCLENGTHMEASURE(1.5),$);
#16=IFCPROPERTYSET('0dq5xWTqT7cvdVWPWkAh7u',$,'Pset_CooledBeamTypeActive',$,(#14));
#17=IFCPROPERTYSET('1Jd3YdFhb4gemDjI2O8Hj1',$,'Pset_DuctSilencerTypeCommon',$,(#15));
#18=IFCPROPERTYSINGLEVALUE('Reference',$,IFCIDENTIFIER('A-1'),$);
#19=IFCPROPERTYSINGLEVALUE('Status',$,IFCLABEL('New'),$);
#20=IFCPROPERTYSET('0Ap0mzhVz6CRmB$vb4XlqF',$,'Pset_ActuatorTypeCommon',$,(#18,#19));
#21=IFCPROPERTYSINGLEVALUE('Note',$,IFCLABEL('x'),$);
#22=IFCPROPERTYSET('3vUYK$x2v8yhGL0bxxzV9W',$,'Pset_CoveringCeiling',$,(#21));
#30=IFCRELDEFINESBYPROPERTIES('2C7oAfa7r1VBhBYgGrJS_m',$,$,$,(#7),#11);
#31=IFCRELDEFINESBYPROPERTIES('1pQ1H8kxv8z9tRgQHgK5mC',$,$,$,(#7),#13);
#32=IFCRELDEFINESBYPROPERTIES('2zV$9mY3P0nvz0XGJ3p2nV',$,$,$,(#7),#16);
#33=IFCRELDEFINESBYPROPERTIES('0bJ2r4a5X3x8b2NqfHn7aT',$,$,$,(#7),#17);
#34=IFCRELDEFINESBYPROPERTIES('3sG0hX1Kz5bB7m0w0pVv1Q',$,$,$,(#7),#20);
#35=IFCRELDEFINESBYPROPERTIES('1yX4cQ7mD9u2Pz6bLr0kTa',$,$,$,(#7),#22);
ENDSEC;
END-ISO-10303-21;
";

#[test]
fn standard_properties_follow_ifc4x3() {
    use ifcforge_step::Value;
    let Some(mut lib) = library() else { return };
    let model = Model::open_source(
        Box::new(IFC4_PROPERTIES.as_bytes().to_vec()),
        &mut lib,
        OpenOptions::default(),
    )
    .unwrap();
    assert!(model.validate(true).unwrap().is_valid());
    let lib = std::cell::RefCell::new(lib);
    let mut provide = |id: &str| -> Result<Rc<SchemaIr>, ModelError> { lib.borrow_mut().by_id(id) };
    let (out, report) =
        migrate::migrate(&model, "IFC4X3_ADD2", &mut provide, &MigrateOptions::new()).unwrap();
    let v = out.validate(true).unwrap();
    assert!(v.is_valid(), "{v:?}\n{}", report.to_json());
    let typed = |id: u64| match out.get(id, "NominalValue").unwrap() {
        Value::Typed(t, _) => t,
        x => panic!("{x:?}"),
    };
    // Retyped (a count), but not when the value breaks the new type's rule
    // (a zero length is not a positive length).
    assert_eq!(typed(10), "IFCCOUNTMEASURE");
    assert_eq!(typed(15), "IFCPOSITIVELENGTHMEASURE");
    assert_eq!(typed(14), "IFCLENGTHMEASURE");
    // Renamed.
    assert_eq!(
        psets(&out, "Pset_AirTerminalTypeCommon")[0].1,
        ["FinishColour"]
    );
    // No longer standard: kept in sets of the project.
    assert_eq!(psets(&out, "Pset_ActuatorTypeCommon")[0].1, ["Reference"]);
    assert_eq!(psets(&out, "ActuatorTypeCommon")[0].1, ["Status"]);
    assert!(psets(&out, "Pset_CoveringCeiling").is_empty());
    assert_eq!(psets(&out, "CoveringCeiling")[0].1, ["Note"]);
    // The moved property's set describes the building too.
    let moved = psets(&out, "ActuatorTypeCommon")[0].0;
    let rels = out
        .instances_of("IfcRelDefinesByProperties", false)
        .unwrap();
    assert!(rels.iter().any(|&r| {
        out.get(r, "RelatingPropertyDefinition").unwrap() == Value::Ref(moved)
            && out.get(r, "RelatedObjects").unwrap() == Value::List(vec![Value::Ref(7)])
    }));
}

/// An IFC4 file with what IFC2x3 writes otherwise: a currency as text, an
/// item with two styles, a port nested in its element.
const IFC4_DOWN: &str = "ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('ViewDefinition [ReferenceView]'),'2;1');
FILE_NAME('down.ifc','2026-12-12T00:00:00',(''),(''),'ifcforge','ifcforge','');
FILE_SCHEMA(('IFC4'));
ENDSEC;
DATA;
#1=IFCPROJECT('2u$7jFyl1EYQ8iv9kpXBYm',#40,'Project',$,$,$,$,(#4),#2);
#2=IFCUNITASSIGNMENT((#3,#9));
#3=IFCSIUNIT(*,.LENGTHUNIT.,$,.METRE.);
#9=IFCMONETARYUNIT('EUR');
#4=IFCGEOMETRICREPRESENTATIONCONTEXT($,'Model',3,1.E-05,#5,$);
#5=IFCAXIS2PLACEMENT3D(#6,$,$);
#6=IFCCARTESIANPOINT((0.,0.,0.));
#7=IFCBUILDING('0Oe0QKD3j2ZRGZhCsrLqJ3',#40,'Building',$,$,#8,$,$,.ELEMENT.,$,$,$);
#8=IFCLOCALPLACEMENT($,#5);
#10=IFCRELAGGREGATES('2bOXJpNTnEaeVo6rdURZy2',#40,$,$,#1,(#7));
#11=IFCPIPESEGMENT('3HfLJ8Ffj5Gx8Ud3cPCuCh',#40,'Pipe',$,$,#36,#61,$,.RIGIDSEGMENT.);
#12=IFCDISTRIBUTIONPORT('1kQq$1GZr7qOFTpmZqZCpU',#40,'Inlet',$,$,#36,$,.SINK.,.PIPE.,.DOMESTICCOLDWATER.);
#30=IFCCARTESIANPOINT((0.,0.));
#31=IFCCARTESIANPOINT((10.,0.));
#32=IFCCARTESIANPOINT((0.,10.));
#33=IFCGRIDAXIS('A',#45,.T.);
#34=IFCGRIDAXIS('1',#46,.T.);
#35=IFCVIRTUALGRIDINTERSECTION((#33,#34),(0.,0.));
#36=IFCGRIDPLACEMENT(#35,$);
#37=IFCGRID('3vUYK$x2v8yhGL0bxxzV9W',#40,'Grid',$,$,#8,$,(#33),(#34),$,$);
#38=IFCRELCONTAINEDINSPATIALSTRUCTURE('2C7oAfa7r1VBhBYgGrJS_m',#40,$,$,(#37),#7);
#45=IFCPOLYLINE((#30,#31));
#46=IFCPOLYLINE((#30,#32));
#13=IFCRELNESTS('0dq5xWTqT7cvdVWPWkAh7u',#40,$,$,#11,(#12));
#14=IFCRELCONTAINEDINSPATIALSTRUCTURE('1Jd3YdFhb4gemDjI2O8Hj1',#40,$,$,(#11),#7);
#20=IFCCOLOURRGB($,1.,0.,0.);
#21=IFCSURFACESTYLESHADING(#20,$);
#22=IFCSURFACESTYLE('Red',.BOTH.,(#21));
#23=IFCCURVESTYLE('Edge',$,$,#20,$);
#24=IFCSTYLEDITEM($,(#22,#23),$);
#50=IFCBLOCK(#5,1.,1.,1.);
#51=IFCCOLOURRGB($,0.,0.,1.);
#52=IFCSURFACESTYLESHADING(#51,0.5);
#53=IFCSURFACESTYLE('Glass',.BOTH.,(#52));
#54=IFCSTYLEDITEM(#50,(#53),$);
#55=IFCSHAPEREPRESENTATION(#4,'Body','CSG',(#50));
#56=IFCPOLYLINE((#6,#57,#58));
#57=IFCCARTESIANPOINT((0.,0.,1.));
#58=IFCCARTESIANPOINT((1.,0.,1.));
#59=IFCSWEPTDISKSOLID(#56,0.1,$,$,$);
#60=IFCSHAPEREPRESENTATION(#4,'Body','AdvancedSweptSolid',(#59));
#61=IFCPRODUCTDEFINITIONSHAPE($,$,(#55,#60));
#40=IFCOWNERHISTORY(#41,#44,$,.NOCHANGE.,$,$,$,0);
#41=IFCPERSONANDORGANIZATION(#42,#43,$);
#42=IFCPERSON($,'Doe',$,$,$,$,$,$);
#43=IFCORGANIZATION($,'Org',$,$,$);
#44=IFCAPPLICATION(#43,'1','App','App');
ENDSEC;
END-ISO-10303-21;
";

#[test]
fn ifc4_comes_down_to_what_ifc2x3_requires() {
    use ifcforge_step::Value;
    let Some(mut lib) = library() else { return };
    let model = Model::open_source(
        Box::new(IFC4_DOWN.as_bytes().to_vec()),
        &mut lib,
        OpenOptions::default(),
    )
    .unwrap();
    let v = model.validate(true).unwrap();
    assert!(v.is_valid(), "{v:?}");
    let lib = std::cell::RefCell::new(lib);
    let mut provide = |id: &str| -> Result<Rc<SchemaIr>, ModelError> { lib.borrow_mut().by_id(id) };
    let (out, report) =
        migrate::migrate(&model, "IFC2X3_TC1", &mut provide, &MigrateOptions::new()).unwrap();
    let v = out.validate(true).unwrap();
    assert!(v.is_valid(), "{v:?}\n{}", report.to_json());
    // The currency is the enumeration item again.
    assert_eq!(
        out.get(9, "Currency").unwrap(),
        Value::Enumeration("EUR".into())
    );
    // Both styles in one assignment (IfcStyledItem WR11).
    let Value::List(styles) = out.get(24, "Styles").unwrap() else {
        panic!()
    };
    assert_eq!(styles.len(), 1);
    let Value::Ref(a) = styles[0] else { panic!() };
    let Value::List(inner) = out.get(a, "Styles").unwrap() else {
        panic!()
    };
    assert_eq!(inner.len(), 2);
    // The nested port is connected to its element; the emptied nest is gone.
    let connects = out
        .instances_of("IfcRelConnectsPortToElement", false)
        .unwrap();
    assert_eq!(connects.len(), 1);
    assert_eq!(
        out.get(connects[0], "RelatingPort").unwrap(),
        Value::Ref(12)
    );
    assert_eq!(
        out.get(connects[0], "RelatedElement").unwrap(),
        Value::Ref(11)
    );
    assert!(out.instances_of("IfcRelNests", false).unwrap().is_empty());
    // Products sharing a placement, local or on a grid, get one each.
    let placement = |id: u64| match out.get(id, "ObjectPlacement").unwrap() {
        Value::Ref(p) => p,
        x => panic!("{x:?}"),
    };
    assert_eq!(placement(7), 8);
    assert_ne!(placement(37), 8);
    assert_eq!(placement(11), 36);
    assert_ne!(placement(12), 36);
    let grid = |id: u64| out.get(placement(id), "PlacementLocation").unwrap();
    assert_eq!(grid(12), grid(11));
    // A CSG primitive as an IfcCsgSolid of a SolidModel representation
    // (IfcShapeRepresentation WR24), its style following it.
    assert_eq!(
        out.get(55, "RepresentationType").unwrap(),
        Value::String("SolidModel".into())
    );
    let Value::List(items) = out.get(55, "Items").unwrap() else {
        panic!()
    };
    let Value::Ref(solid) = items[0] else {
        panic!()
    };
    assert_eq!(out.entity_name(solid).unwrap(), "IfcCsgSolid");
    assert_eq!(
        out.get(solid, "TreeRootExpression").unwrap(),
        Value::Ref(50)
    );
    assert_eq!(out.get(54, "Item").unwrap(), Value::Ref(solid));
    // A transparent shading as a rendering; an opaque one stays.
    assert_eq!(out.entity_name(52).unwrap(), "IfcSurfaceStyleRendering");
    assert_eq!(out.get(52, "Transparency").unwrap(), Value::Real(0.5));
    assert_eq!(out.entity_name(21).unwrap(), "IfcSurfaceStyleShading");
    // The swept disk along the whole of its directrix.
    assert_eq!(out.get(59, "StartParam").unwrap(), Value::Real(0.0));
    assert_eq!(out.get(59, "EndParam").unwrap(), Value::Real(2.0));
}
