// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Where ifcforge runs a rule as fixed upstream before the fix is
//! published, with the files that show the difference.

use std::path::PathBuf;

use ifcforge_model::{Model, OpenOptions, SchemaLibrary};
use ifcforge_rules::Rules;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn library() -> Option<SchemaLibrary> {
    let schemas = root().join("../../schemas");
    if !schemas.join("IFC4X3_ADD2.exp").exists() {
        assert!(
            std::env::var("IFCFORGE_REQUIRE_SCHEMAS").as_deref() != Ok("1"),
            "schemas are missing"
        );
        return None;
    }
    Some(SchemaLibrary::new(&schemas))
}

/// GRP001 on `pass-grp001-path_of_length_1.ifc` with its group replaced by
/// `groups` and `extra` added: the errors and the note of the rule.
fn grp001(lib: &mut SchemaLibrary, groups: &str, extra: &str) -> (usize, String) {
    let path = root().join("gherkin/test/files/GRP/grp001/pass-grp001-path_of_length_1.ifc");
    let text = std::fs::read_to_string(path).unwrap();
    let start = text.find("#21=").unwrap();
    let end = start + text[start..].find('\n').unwrap() + 1;
    let tail = &text[end..];
    let tail_start = tail.find("ENDSEC;").unwrap();
    let text = format!(
        "{}{groups}\n{extra}\n{}",
        &text[..start],
        &tail[tail_start..]
    );
    let model =
        Model::open_source(Box::new(text.into_bytes()), lib, OpenOptions::default()).unwrap();
    let rules = Rules::builtin();
    let r = rules.run_one(&model, rules.feature("GRP001").unwrap());
    assert!(r.problems.is_empty(), "{:?}", r.problems);
    assert!(r.activated());
    (r.errors().count(), r.deviations.join("; "))
}

/// The reference implementation fails (KeyError) on every subtype of
/// IfcGroup and checks no zone or system (buildingSMART/ifc-gherkin-rules
/// issue 570, pull request 563): ifcforge checks them, and notes it.
#[test]
fn grp001_checks_zones_and_systems() {
    let Some(mut lib) = library() else { return };
    let zone = "#21=IFCZONE('0Q$4TPF0D5$OESIJVK50vz',$,'zone-0',$,$,$);";
    let (errors, note) = grp001(&mut lib, zone, "");
    assert_eq!(errors, 0);
    assert!(note.contains("IfcZone"), "{note}");
    let cycle = "#22=IFCRELASSIGNSTOGROUP('1Q$4TPF0D5$OESIJVK50vz',$,$,$,(#21),$,#21);";
    assert_eq!(grp001(&mut lib, zone, cycle).0, 1);
    // Three systems in a cycle: each is referenced by itself.
    let systems = "#21=IFCSYSTEM('0Q$4TPF0D5$OESIJVK50v1',$,'s1',$,$);
#23=IFCSYSTEM('0Q$4TPF0D5$OESIJVK50v2',$,'s2',$,$);
#24=IFCDISTRIBUTIONSYSTEM('0Q$4TPF0D5$OESIJVK50v3',$,'s3',$,$,$,.NOTDEFINED.);";
    let rels = "#25=IFCRELASSIGNSTOGROUP('1Q$4TPF0D5$OESIJVK50v1',$,$,$,(#21),$,#23);
#26=IFCRELASSIGNSTOGROUP('1Q$4TPF0D5$OESIJVK50v2',$,$,$,(#23),$,#24);
#27=IFCRELASSIGNSTOGROUP('1Q$4TPF0D5$OESIJVK50v3',$,$,$,(#24),$,#21);";
    let (errors, note) = grp001(&mut lib, systems, rels);
    assert_eq!(errors, 3);
    assert!(note.contains("IfcDistributionSystem, IfcSystem"), "{note}");
    // A group assigned to that cycle, outside it: it is not referenced by
    // itself, and the walk ends.
    let group = "#28=IFCGROUP('0Q$4TPF0D5$OESIJVK50v4',$,'g',$,$);";
    let into = "#29=IFCRELASSIGNSTOGROUP('1Q$4TPF0D5$OESIJVK50v4',$,$,$,(#28),$,#21);";
    let (errors, _) = grp001(
        &mut lib,
        &format!("{systems}\n{group}"),
        &format!("{rels}\n{into}"),
    );
    assert_eq!(errors, 3);
}
