// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Compiles the official buildingSMART schemas (see scripts/fetch-schemas.sh)
//! and checks facts taken from the IFC specifications.
//! Set IFCFORGE_REQUIRE_SCHEMAS=1 to fail instead of skipping when missing.

use ifcforge_schema::{SchemaIr, TypeRef, Underlying, compile_source_with, registry};
use std::path::PathBuf;

fn load(file: &str) -> Option<SchemaIr> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas")
        .join(file);
    let src = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(_) if std::env::var_os("IFCFORGE_REQUIRE_SCHEMAS").is_none() => {
            eprintln!("skipping {file}: run scripts/fetch-schemas.sh");
            return None;
        }
        Err(e) => panic!("cannot read {}: {e}", path.display()),
    };
    // Published schemas with known defects are compiled as the registry says.
    let id = file.trim_end_matches(".exp");
    let options = registry::by_id(id)
        .map(|e| e.parse_options())
        .unwrap_or_default();
    let (ir, _) = compile_source_with(&src, options)
        .unwrap_or_else(|e| panic!("{file}:\n{}", e.display_with(&src)));
    Some(ir)
}

fn layout(ir: &SchemaIr, entity: &str) -> Vec<String> {
    ir.entity_by_name(entity)
        .unwrap_or_else(|| panic!("{entity} missing"))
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

const ROOT: [&str; 4] = ["GlobalId", "OwnerHistory", "Name", "Description"];

#[test]
fn ifc2x3() {
    let Some(ir) = load("IFC2X3_TC1.exp") else {
        return;
    };
    assert_eq!((ir.entities.len(), ir.types.len()), (653, 327));
    let mut wall = ROOT.to_vec();
    wall.extend(["ObjectType", "ObjectPlacement", "Representation", "Tag"]);
    assert_eq!(layout(&ir, "IfcWall"), wall);
    assert_eq!(
        layout(&ir, "IfcSIUnit"),
        ["*Dimensions", "UnitType", "Prefix", "Name"]
    );
    common_checks(&ir, "IfcRelDecomposes");
}

#[test]
fn ifc4() {
    let Some(ir) = load("IFC4_ADD2_TC1.exp") else {
        return;
    };
    assert_eq!((ir.entities.len(), ir.types.len()), (776, 397));
    let mut wall = ROOT.to_vec();
    wall.extend([
        "ObjectType",
        "ObjectPlacement",
        "Representation",
        "Tag",
        "PredefinedType",
    ]);
    assert_eq!(layout(&ir, "IfcWall"), wall);
    assert_eq!(
        layout(&ir, "IfcSIUnit"),
        ["*Dimensions", "UnitType", "Prefix", "Name"]
    );
    common_checks(&ir, "IfcRelAggregates");
}

#[test]
fn ifc4x3() {
    let Some(ir) = load("IFC4X3_ADD2.exp") else {
        return;
    };
    assert_eq!((ir.entities.len(), ir.types.len()), (876, 436));
    let mut wall = ROOT.to_vec();
    wall.extend([
        "ObjectType",
        "ObjectPlacement",
        "Representation",
        "Tag",
        "PredefinedType",
    ]);
    assert_eq!(layout(&ir, "IfcWall"), wall);
    common_checks(&ir, "IfcRelAggregates");
}

fn common_checks(ir: &SchemaIr, decomposes: &str) {
    // Abstract supertypes.
    assert!(ir.entity_by_name("IfcRoot").unwrap().is_abstract);
    assert!(!ir.entity_by_name("IfcWall").unwrap().is_abstract);

    // Name lookup is case-insensitive and ids match positions.
    let wall = ir.entity_by_name("IFCWALL").unwrap();
    assert_eq!(ir.entity(wall.id).name, "IfcWall");
    for (i, e) in ir.entities.iter().enumerate() {
        assert_eq!(e.id as usize, i);
    }

    // Subtypes are the inverse of supertypes.
    let root = ir.entity_by_name("IfcRoot").unwrap();
    for sub in &root.subtypes {
        assert!(ir.entity(sub.id).supertypes.iter().any(|s| s.id == root.id));
    }
    assert!(ir.is_subtype_of(wall.id, root.id));

    // Derived redeclarations in geometric sub-contexts are written as '*'.
    let ctx = layout(ir, "IfcGeometricRepresentationSubContext");
    assert_eq!(
        &ctx[..6],
        [
            "ContextIdentifier",
            "ContextType",
            "*CoordinateSpaceDimension",
            "*Precision",
            "*WorldCoordinateSystem",
            "*TrueNorth"
        ]
    );

    // Inverse attributes are resolved to the forward attribute.
    let od = ir.entity_by_name("IfcObjectDefinition").unwrap();
    let inv = od
        .inverse
        .iter()
        .find(|i| i.name == "IsDecomposedBy")
        .unwrap();
    assert_eq!(inv.entity.name, decomposes);
    assert_eq!(inv.for_attribute, "RelatingObject");

    // Select leaves are flattened through nested selects.
    let value = ir.type_by_name("IfcValue").unwrap();
    let Underlying::Select { leaves, .. } = &value.underlying else {
        panic!()
    };
    let names: Vec<_> = leaves
        .iter()
        .map(|l| match l {
            TypeRef::Defined { name, .. } | TypeRef::Entity { name, .. } => name.as_str(),
            _ => "?",
        })
        .collect();
    assert!(names.contains(&"IfcLengthMeasure") && names.contains(&"IfcLabel"));
    assert!(
        !names.contains(&"IfcMeasureValue"),
        "nested select must be flattened"
    );

    // Aliases resolve to their primitive type.
    let Underlying::Alias { ultimate, .. } = &ir
        .type_by_name("IfcPositiveLengthMeasure")
        .unwrap()
        .underlying
    else {
        panic!()
    };
    assert_eq!(ultimate, &TypeRef::Real { precision: None });

    // JSON round trip is lossless (spans are not serialized, so compare JSON).
    let json = ir.to_json();
    assert_eq!(SchemaIr::from_json(&json).unwrap().to_json(), json);
}
