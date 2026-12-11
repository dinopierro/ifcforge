// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The coverage of the geometry entities of each IFC schema.
//!
//! `coverage.tsv` says, for every geometry entity that can be instantiated
//! in IFC2X3_TC1, IFC4_ADD2_TC1 and IFC4X3_ADD2, what the engine does with
//! it. This test checks that the list is complete for the three schemas,
//! that every entity the engine meshes or uses appears in a test file of
//! `tests/data` (where the tests check its volume, area or position), and
//! that the coverage tables of `docs/coverage.md` and `web/coverage.html`
//! are the ones the list gives. `IFCFORGE_WRITE_COVERAGE=1` rewrites them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use ifcforge_model::SchemaLibrary;

const SCHEMAS: [(&str, &str); 3] = [
    ("IFC2X3_TC1", "IFC2x3 TC1"),
    ("IFC4_ADD2_TC1", "IFC4 ADD2 TC1"),
    ("IFC4X3_ADD2", "IFC4.3 ADD2"),
];

/// The supertypes of every geometry entity: representation items that
/// describe geometry, placements and profiles.
const ROOTS: [&str; 34] = [
    "IfcCurve",
    "IfcSurface",
    "IfcProfileDef",
    "IfcSolidModel",
    "IfcHalfSpaceSolid",
    "IfcBooleanResult",
    "IfcCsgPrimitive3D",
    "IfcFaceBasedSurfaceModel",
    "IfcShellBasedSurfaceModel",
    "IfcTessellatedItem",
    "IfcGeometricSet",
    "IfcTopologicalRepresentationItem",
    "IfcObjectPlacement",
    "IfcPlacement",
    "IfcCartesianTransformationOperator",
    "IfcMappedItem",
    "IfcPoint",
    "IfcBoundingBox",
    "IfcSectionedSpine",
    "IfcDirection",
    "IfcVector",
    "IfcAnnotationFillArea",
    "IfcTextLiteral",
    "IfcLightSource",
    "IfcStyledItem",
    "IfcPlanarExtent",
    "IfcFillAreaStyleTiles",
    "IfcFillAreaStyleHatching",
    "IfcOneDirectionRepeatFactor",
    "IfcDefinedSymbol",
    "IfcFillAreaStyleTileSymbolWithStyle",
    "IfcVirtualGridIntersection",
    "IfcCompositeCurveSegment",
    "IfcGeometricRepresentationItem",
];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct Entry {
    group: String,
    status: String,
}

fn read_list() -> (Vec<String>, BTreeMap<String, Entry>) {
    let text =
        std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("coverage.tsv"))
            .unwrap();
    let mut groups = Vec::new();
    let mut list = BTreeMap::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let f: Vec<&str> = line.split('\t').collect();
        assert_eq!(f.len(), 3, "coverage.tsv: {line}");
        assert!(
            matches!(f[2], "shape" | "part" | "nothing" | "drawing" | "missing"),
            "coverage.tsv: {line}"
        );
        if !groups.iter().any(|g| g == f[1]) {
            groups.push(f[1].to_string());
        }
        let old = list.insert(
            f[0].to_string(),
            Entry {
                group: f[1].to_string(),
                status: f[2].to_string(),
            },
        );
        assert!(old.is_none(), "coverage.tsv lists {} twice", f[0]);
    }
    (groups, list)
}

/// The entity names written in the test files of `tests/data`.
fn names_in_test_data() -> BTreeSet<String> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut names = BTreeSet::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        if path.extension().is_none_or(|x| x != "ifc") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap().to_ascii_uppercase();
        let b = text.as_bytes();
        let mut i = 0;
        while let Some(k) = text[i..].find("IFC") {
            let s = i + k;
            let mut e = s;
            while e < b.len() && b[e].is_ascii_alphanumeric() {
                e += 1;
            }
            // A name followed by its parameters, after '=' or within a list.
            let before = text[..s].trim_end().bytes().next_back();
            if e < b.len() && b[e] == b'(' && matches!(before, Some(b'=' | b'(' | b',')) {
                names.insert(text[s..e].to_string());
            }
            i = e.max(s + 3);
        }
    }
    names
}

#[test]
fn geometry_coverage_of_every_schema() {
    let dir = root().join("schemas");
    if SCHEMAS
        .iter()
        .any(|(id, _)| !dir.join(format!("{id}.exp")).exists())
    {
        assert!(
            std::env::var("IFCFORGE_REQUIRE_SCHEMAS").as_deref() != Ok("1"),
            "schemas are missing"
        );
        return;
    }
    let mut lib = SchemaLibrary::new(&dir);
    let (groups, list) = read_list();
    let tested = names_in_test_data();
    let mut problems = Vec::new();
    // Per schema: group -> status -> count.
    let mut counts: Vec<BTreeMap<(String, String), usize>> = Vec::new();
    let mut seen = BTreeSet::new();
    for (id, _) in SCHEMAS {
        let ir = lib.by_id(id).unwrap();
        let roots: Vec<_> = ROOTS
            .iter()
            .filter_map(|r| ir.entity_by_name(r).map(|e| e.id))
            .collect();
        let mut c = BTreeMap::new();
        for e in &ir.entities {
            if e.is_abstract || !roots.iter().any(|&r| ir.is_subtype_of(e.id, r)) {
                continue;
            }
            seen.insert(e.name.clone());
            match list.get(&e.name) {
                Some(x) => *c.entry((x.group.clone(), x.status.clone())).or_insert(0) += 1,
                None => problems.push(format!("{id}: {} is not in coverage.tsv", e.name)),
            }
        }
        counts.push(c);
    }
    for (name, x) in &list {
        if !seen.contains(name) {
            problems.push(format!("coverage.tsv: {name} is in none of the schemas"));
        }
        if matches!(x.status.as_str(), "shape" | "part")
            && !tested.contains(&name.to_ascii_uppercase())
        {
            problems.push(format!("{name} is in no file of tests/data"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));

    let (md, html) = tables(&groups, &counts);
    for (path, text, start, end) in [
        (
            root().join("docs/coverage.md"),
            md,
            "<!-- geometry coverage: start -->",
            "<!-- geometry coverage: end -->",
        ),
        (
            root().join("web/coverage.html"),
            html,
            "<!-- geometry coverage: start -->",
            "<!-- geometry coverage: end -->",
        ),
    ] {
        let file = std::fs::read_to_string(&path).unwrap();
        let (Some(a), Some(b)) = (file.find(start), file.find(end)) else {
            panic!("{}: the coverage markers are missing", path.display());
        };
        let a = a + start.len();
        let want = format!("\n{text}");
        if file[a..b] != want {
            if std::env::var("IFCFORGE_WRITE_COVERAGE").as_deref() == Ok("1") {
                std::fs::write(&path, format!("{}{}{}", &file[..a], want, &file[b..])).unwrap();
            } else {
                panic!(
                    "{}: the coverage table is out of date (IFCFORGE_WRITE_COVERAGE=1 rewrites it)",
                    path.display()
                );
            }
        }
    }
}

/// The coverage tables, in Markdown and in HTML.
fn tables(groups: &[String], counts: &[BTreeMap<(String, String), usize>]) -> (String, String) {
    let get = |c: &BTreeMap<(String, String), usize>, g: &str, s: &str| {
        c.get(&(g.to_string(), s.to_string())).copied().unwrap_or(0)
    };
    let pct = |n: usize, d: usize| {
        if d == 0 {
            "—".to_string()
        } else {
            format!("{:.0}%", 100.0 * n as f64 / d as f64)
        }
    };
    let mut md = String::new();
    let mut html = String::new();
    md.push_str("| Group |");
    html.push_str("<table class=\"cov\">\n<thead><tr><th>Group</th>");
    for (_, label) in SCHEMAS {
        md.push_str(&format!(" {label} |"));
        html.push_str(&format!("<th>{label}</th>"));
    }
    md.push_str("\n|---|");
    md.push_str(&"---|".repeat(SCHEMAS.len()));
    md.push('\n');
    html.push_str("</tr></thead>\n<tbody>\n");
    let mut total = vec![(0usize, 0usize); SCHEMAS.len()];
    for g in groups
        .iter()
        .filter(|g| g.as_str() != "Drawing and presentation")
    {
        md.push_str(&format!("| {g} |"));
        html.push_str(&format!("<tr><th>{g}</th>"));
        for (i, c) in counts.iter().enumerate() {
            let done = get(c, g, "shape") + get(c, g, "part");
            let all = done + get(c, g, "missing");
            total[i].0 += done;
            total[i].1 += all;
            if all == 0 {
                md.push_str(" — |");
                html.push_str("<td class=\"none\">—</td>");
            } else {
                md.push_str(&format!(" {done} of {all} ({}) |", pct(done, all)));
                let class = if done == all { "full" } else { "part" };
                html.push_str(&format!(
                    "<td class=\"{class}\"><b>{}</b> <span>{done} of {all}</span></td>",
                    pct(done, all)
                ));
            }
        }
        md.push('\n');
        html.push_str("</tr>\n");
    }
    md.push_str("| **All geometry** |");
    html.push_str("</tbody>\n<tfoot><tr><th>All geometry</th>");
    for (done, all) in &total {
        md.push_str(&format!(" **{done} of {all} ({})** |", pct(*done, *all)));
        let class = if done == all { "full" } else { "part" };
        html.push_str(&format!(
            "<td class=\"{class}\"><b>{}</b> <span>{done} of {all}</span></td>",
            pct(*done, *all)
        ));
    }
    md.push('\n');
    html.push_str("</tr></tfoot>\n</table>\n");
    // What is left out, by definition or by scope.
    let other = |s: &str| -> Vec<usize> {
        counts
            .iter()
            .map(|c| {
                c.iter()
                    .filter(|((_, st), _)| st == s)
                    .map(|(_, n)| n)
                    .sum()
            })
            .collect()
    };
    let (nothing, drawing) = (other("nothing"), other("drawing"));
    let join = |v: &[usize]| {
        SCHEMAS
            .iter()
            .zip(v)
            .map(|((_, l), n)| format!("{n} in {l}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let note = format!(
        "Not counted: entities that describe no shape ({}: a bare profile, vertex, loop or path, a set of curves only), and drawing and presentation entities ({}: annotations, dimensions, text, hatches, lights).",
        join(&nothing),
        join(&drawing)
    );
    md.push_str(&format!("\n{note}\n"));
    html.push_str(&format!("<p class=\"muted\">{note}</p>\n"));
    (md, html)
}
