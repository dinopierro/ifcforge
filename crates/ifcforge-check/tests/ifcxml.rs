// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! ifcXML documents of both encodings transcoded to Part 21, then read and
//! validated. Needs `schemas/` (`./scripts/fetch-schemas.sh`); set
//! IFCFORGE_REQUIRE_SCHEMAS=1 to fail instead of skipping when missing.

use std::path::Path;

use ifcforge_check::{CheckOptions, compile_schema, ifcxml};
use ifcforge_schema::SchemaIr;
use ifcforge_step::{ByteSource, ReadOptions, StepFile, validate};

fn schema(id: &str) -> Option<SchemaIr> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas")
        .join(format!("{id}.exp"));
    match std::fs::read_to_string(&path) {
        Ok(text) => Some(compile_schema(&text, true).expect("compile").0),
        Err(_) => {
            assert!(
                std::env::var_os("IFCFORGE_REQUIRE_SCHEMAS").is_none(),
                "{} is missing",
                path.display()
            );
            None
        }
    }
}

/// Transcodes `doc`; returns the Part 21 text, the problems (with lines)
/// and the errors found reading and validating the result.
fn run(ir: &SchemaIr, doc: &str, budget: Option<usize>) -> (String, Vec<String>, Vec<String>) {
    let options = CheckOptions {
        memory_budget: budget,
        ..CheckOptions::default()
    };
    let t = ifcxml::transcode(doc.as_bytes(), ir, &options, None).expect("transcode");
    let problems = t
        .diagnostics
        .list
        .iter()
        .map(|d| {
            format!(
                "{:?} line {}: {}",
                d.severity,
                t.line_of(d.offset).unwrap_or(0),
                d.message
            )
        })
        .collect();
    let (source, _) = t.into_parts();
    let mut bytes = vec![0u8; source.len() as usize];
    source.read_exact_at(0, &mut bytes).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    let f = StepFile::open(text.as_bytes().to_vec(), ReadOptions::default()).expect("read");
    let v = validate(&f, ir).unwrap();
    let mut errors: Vec<String> = f
        .diagnostics
        .list
        .iter()
        .map(|d| d.message.clone())
        .collect();
    errors.extend(v.diagnostics.list.iter().map(|d| d.message.clone()));
    (text, problems, errors)
}

const IFC4: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<ifc:ifcXML xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:ifc="http://www.buildingsmart-tech.org/ifcXML/IFC4/Add2" xmlns="http://www.buildingsmart-tech.org/ifcXML/IFC4/Add2">
<header><name>test.ifcxml</name><time_stamp>2026-12-10T10:00:00</time_stamp><author>A</author></header>
<IfcProject GlobalId="0000000000000000000001" Name="P &amp; 'Q'">
 <IsDecomposedBy>
  <IfcRelAggregates GlobalId="0000000000000000000002">
   <RelatedObjects>
    <IfcSite id="s" GlobalId="0000000000000000000003" CompositionType="element">
     <ObjectPlacement xsi:type="IfcLocalPlacement">
      <RelativePlacement>
       <IfcAxis2Placement3D><Location id="o" Coordinates="0 0 0" /></IfcAxis2Placement3D>
      </RelativePlacement>
     </ObjectPlacement>
     <IsDefinedBy>
      <IfcRelDefinesByProperties GlobalId="0000000000000000000004">
       <RelatingPropertyDefinition xsi:type="IfcPropertySet" GlobalId="0000000000000000000005" Name="Pset">
        <HasProperties>
         <IfcPropertySingleValue Name="Area"><NominalValue><IfcAreaMeasure-wrapper>12,5</IfcAreaMeasure-wrapper></NominalValue></IfcPropertySingleValue>
         <IfcPropertySingleValue Name="Label"><NominalValue><IfcLabel-wrapper>caf&#233;</IfcLabel-wrapper></NominalValue></IfcPropertySingleValue>
        </HasProperties>
       </RelatingPropertyDefinition>
      </IfcRelDefinesByProperties>
     </IsDefinedBy>
    </IfcSite>
   </RelatedObjects>
  </IfcRelAggregates>
 </IsDecomposedBy>
 <RepresentationContexts>
  <IfcGeometricRepresentationContext ContextType="Model" CoordinateSpaceDimension="3" Precision="1E-05">
   <WorldCoordinateSystem xsi:type="IfcAxis2Placement3D"><Location ref="o" xsi:nil="true" /></WorldCoordinateSystem>
  </IfcGeometricRepresentationContext>
 </RepresentationContexts>
</IfcProject>
<IfcCartesianPointList3D id="pl" CoordList="0 0 0 1 0 0 1 1 0" />
<IfcTriangulatedFaceSet Closed="false" CoordIndex="1 2 3">
 <Coordinates ref="pl" xsi:nil="true" />
</IfcTriangulatedFaceSet>
<IfcSIUnit UnitType="lengthunit" Prefix="milli" Name="metre" />
</ifc:ifcXML>
"#;

#[test]
fn ifc4_encoding() {
    let Some(ir) = schema("IFC4_ADD2_TC1") else {
        return;
    };
    for budget in [None, Some(0)] {
        let (text, problems, errors) = run(&ir, IFC4, budget);
        assert!(errors.is_empty(), "{errors:?}\n{text}");
        for expected in [
            "FILE_NAME('test.ifcxml','2026-12-10T10:00:00',('A'),",
            "FILE_SCHEMA(('IFC4'));",
            // Nested in an inverse attribute: the forward attribute is the
            // parent.
            "=IFCRELAGGREGATES('0000000000000000000002',$,$,$,#1,(#3));",
            "#1=IFCPROJECT('0000000000000000000001',$,'P & ''Q''',$,$,$,$,(#",
            "#3=IFCSITE('0000000000000000000003',$,$,$,$,#4,$,$,.ELEMENT.,$,$,$,$,$);",
            "=IFCRELDEFINESBYPROPERTIES('0000000000000000000004',$,$,$,(#3),#8);",
            "#8=IFCPROPERTYSET('0000000000000000000005',$,'Pset',$,(#9,#10));",
            "=IFCPROPERTYSINGLEVALUE('Area',$,IFCAREAMEASURE(12.5),$);",
            "=IFCPROPERTYSINGLEVALUE('Label',$,IFCLABEL('caf\\X2\\00E9\\X0\\'),$);",
            "=IFCCARTESIANPOINTLIST3D(((0.,0.,0.),(1.,0.,0.),(1.,1.,0.)));",
            ",$,.F.,((1,2,3)),$);",
            "=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);",
            "=IFCGEOMETRICREPRESENTATIONCONTEXT($,'Model',3,1.E-05,#12,$);",
            "#12=IFCAXIS2PLACEMENT3D(#6,$,$);",
        ] {
            assert!(text.contains(expected), "missing {expected}\n{text}");
        }
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].contains("line 18") && problems[0].contains("decimal comma"),
            "{problems:?}"
        );
    }
}

const IFC2X3: &str = "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?>
<ex:iso_10303_28 version=\"2.0\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xmlns:ex=\"urn:iso.org:standard:10303:part(28):version(2):xmlschema:common\">
 <ex:iso_10303_28_header><ex:name>two</ex:name><ex:time_stamp>2026-01-01T00:00:00</ex:time_stamp><ex:author/><ex:organization/><ex:preprocessor_version/><ex:originating_system/><ex:authorization/><ex:documentation>ViewDefinition [CoordinationView]</ex:documentation></ex:iso_10303_28_header>
 <uos id=\"uos_1\" configuration=\"i_ifc2x3\" xmlns=\"http://www.iai-tech.org/ifcXML/IFC2x3/FINAL\">
  <IfcDirection id=\"i2\"><DirectionRatios ex:cType=\"list\"><ex:double-wrapper pos=\"0\">0.</ex:double-wrapper><ex:double-wrapper pos=\"1\">1.</ex:double-wrapper></DirectionRatios></IfcDirection>
  <IfcCartesianPoint id=\"i1\"><Coordinates ex:cType=\"list\"><IfcLengthMeasure pos=\"0\">1.5</IfcLengthMeasure><IfcLengthMeasure pos=\"1\">-2</IfcLengthMeasure></Coordinates></IfcCartesianPoint>
  <IfcAxis2Placement2D id=\"i3\">
   <Location><IfcCartesianPoint ref=\"i1\" xsi:nil=\"true\"/></Location>
   <RefDirection><IfcDirection ref=\"i2\" xsi:nil=\"true\"/></RefDirection>
  </IfcAxis2Placement2D>
  <IfcPropertySingleValue id=\"i4\">
   <Name>Flag</Name>
   <Description/>
   <NominalValue><IfcBoolean>true</IfcBoolean></NominalValue>
  </IfcPropertySingleValue>
  <IfcSIUnit id=\"i5\"><UnitType>lengthunit</UnitType><Name>metre</Name></IfcSIUnit>
  <IfcPolyline id=\"i6\"><Points ex:cType=\"list\"><IfcCartesianPoint ref=\"i1\" xsi:nil=\"true\"/><IfcCartesianPoint pos=\"1\"><Coordinates><IfcLengthMeasure>3</IfcLengthMeasure><IfcLengthMeasure>4</IfcLengthMeasure></Coordinates></IfcCartesianPoint></Points></IfcPolyline>
  <IfcPolyline id=\"i7\"><Points><IfcCartesianPoint ref=\"missing\" xsi:nil=\"true\"/></Points></IfcPolyline>
 </uos>
</ex:iso_10303_28>
";

#[test]
fn ifc2x3_encoding() {
    let Some(ir) = schema("IFC2X3_TC1") else {
        return;
    };
    for budget in [None, Some(0)] {
        let (text, problems, errors) = run(&ir, IFC2X3, budget);
        for expected in [
            "FILE_DESCRIPTION(('ViewDefinition [CoordinationView]'),'2;1');",
            "FILE_SCHEMA(('IFC2X3'));",
            "#1=IFCDIRECTION((0.,1.));",
            "#2=IFCCARTESIANPOINT((1.5,-2.));",
            "#3=IFCAXIS2PLACEMENT2D(#2,#1);",
            // An empty element is an empty string; only xsi:nil is unset.
            "#4=IFCPROPERTYSINGLEVALUE('Flag','',IFCBOOLEAN(.T.),$);",
            "#5=IFCSIUNIT(*,.LENGTHUNIT.,$,.METRE.);",
            // Numbered in document order, written when complete.
            "#7=IFCCARTESIANPOINT((3.,4.));\n#6=IFCPOLYLINE((#2,#7));",
            "#8=IFCPOLYLINE(($));",
        ] {
            assert!(text.contains(expected), "missing {expected}\n{text}");
        }
        assert!(
            problems
                .iter()
                .any(|p| p.contains("line 18") && p.contains("unknown id 'missing'")),
            "{problems:?}"
        );
        assert!(
            !errors.is_empty(),
            "the unresolved reference must be an error when validating"
        );
    }
}

#[test]
fn malformed_documents_are_errors_not_panics() {
    let Some(ir) = schema("IFC4_ADD2_TC1") else {
        return;
    };
    let options = CheckOptions::default();
    for doc in [
        "",
        "<",
        "<ifcXML>",
        "<ifcXML><IfcWall GlobalId='x'></ifcXML>",
        "<ifcXML><IfcWall><OwnerHistory ref='a' xsi:nil='true'/></IfcWall></ifcXML>",
        "<ifcXML><IfcCartesianPoint Coordinates='a b c'/><IfcWall Unknown='1'/></ifcXML>",
        "<ifcXML><IfcProject><IsDecomposedBy><IfcRelAggregates ref='zz'/></IsDecomposedBy></IfcProject></ifcXML>",
    ] {
        let _ = ifcxml::transcode(doc.as_bytes(), &ir, &options, None);
    }
    // Deep nesting stops at the XML depth limit.
    let deep =
        "<ifcXML>".to_string() + &"<a>".repeat(100_000) + &"</a>".repeat(100_000) + "</ifcXML>";
    assert!(ifcxml::transcode(deep.as_bytes(), &ir, &options, None).is_err());
}
