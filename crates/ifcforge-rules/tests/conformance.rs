// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The test files of the rules (`gherkin/test/files`), each run with its
//! rule. The name of a file says the outcome the validation service gives:
//! `pass-` (the rule applies and finds no error), `fail-` (it finds
//! errors) or `na-` (it does not apply). The same test of the rules'
//! repository accepts a failure to run a rule on a `fail-` file; here, a
//! step with no implementation never counts as a match.
//!
//! `conformance.tsv` lists the files that give the expected outcome. The
//! test fails if one of them no longer does; `IFCFORGE_WRITE_CONFORMANCE=1`
//! rewrites the list and the tables generated from it (`docs/rules.md`,
//! `docs/coverage.md`, `web/coverage.html`), which the test checks too.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ifcforge_model::{Model, OpenOptions, SchemaLibrary};
use ifcforge_rules::Rules;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ifc")) {
            out.push(p);
        }
    }
}

#[derive(Debug)]
struct Verdict {
    file: String,
    code: String,
    ok: bool,
    detail: String,
}

#[test]
fn test_files_give_the_expected_outcome() {
    let schemas = root().join("../../schemas");
    if !schemas.join("IFC4X3_ADD2.exp").exists() {
        assert!(
            std::env::var("IFCFORGE_REQUIRE_SCHEMAS").as_deref() != Ok("1"),
            "schemas are missing"
        );
        return;
    }
    let mut lib = SchemaLibrary::new(&schemas);
    let rules = Rules::builtin();
    let base = root().join("gherkin/test/files");
    let mut files = Vec::new();
    walk(&base, &mut files);
    files.sort();
    let only = std::env::var("IFCFORGE_RULE").ok();
    let mut verdicts = Vec::new();
    for path in &files {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let mut parts = name.splitn(3, '-');
        let (Some(expected), Some(code)) = (parts.next(), parts.next()) else {
            continue;
        };
        if only
            .as_deref()
            .is_some_and(|o| !code.eq_ignore_ascii_case(o))
        {
            continue;
        }
        let rel = path
            .strip_prefix(&base)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let Some(feature) = rules.feature(code) else {
            verdicts.push(Verdict {
                file: rel,
                code: code.to_uppercase(),
                ok: false,
                detail: "no rule".into(),
            });
            continue;
        };
        if feature.has_tag("disabled") {
            continue;
        }
        let model = match Model::open(path, &mut lib, OpenOptions::default()) {
            Ok(m) => m,
            Err(e) => {
                // The rules' own test counts a file it cannot read as a
                // failure of the rule.
                verdicts.push(Verdict {
                    file: rel,
                    code: code.to_uppercase(),
                    ok: expected == "fail",
                    detail: format!("not read: {e}"),
                });
                continue;
            }
        };
        let r = rules.run_one(&model, feature);
        let errors = r.errors().count();
        let activated = r.activated();
        let missing = r
            .problems
            .iter()
            .any(|p| p.starts_with("no implementation"));
        let ok = !missing
            && match expected {
                "fail" => errors > 0 || !r.problems.is_empty(),
                "pass" => errors == 0 && activated,
                _ => errors == 0 && !activated,
            };
        let first = r
            .errors()
            .next()
            .map(|e| {
                format!(
                    " (first: #{:?} expected {:?} observed {:?})",
                    e.instance, e.expected, e.observed
                )
            })
            .unwrap_or_default();
        let detail = format!(
            "{errors} errors{first}, {}activated{}",
            if activated { "" } else { "not " },
            if r.problems.is_empty() {
                String::new()
            } else {
                format!("; {}", r.problems.join("; "))
            }
        );
        verdicts.push(Verdict {
            file: rel,
            code: code.to_uppercase(),
            ok,
            detail,
        });
    }

    // Per rule: files, matches.
    let mut per_rule: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for v in &verdicts {
        let e = per_rule.entry(v.code.clone()).or_default();
        e.0 += 1;
        e.1 += usize::from(v.ok);
    }
    let total = verdicts.len();
    let matching = verdicts.iter().filter(|v| v.ok).count();
    eprintln!("{matching} of {total} test files give the expected outcome");
    if std::env::var("IFCFORGE_SHOW_RULES").is_ok() {
        for v in verdicts.iter().filter(|v| !v.ok) {
            eprintln!("  {} — {}", v.file, v.detail);
        }
    }
    if only.is_some() {
        return;
    }

    let list = root().join("conformance.tsv");
    let now: BTreeSet<String> = verdicts
        .iter()
        .filter(|v| v.ok)
        .map(|v| v.file.clone())
        .collect();
    let before: BTreeSet<String> = std::fs::read_to_string(&list)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(str::to_string)
        .collect();
    let write = std::env::var("IFCFORGE_WRITE_CONFORMANCE").as_deref() == Ok("1");
    tables(&rules, &per_rule, write);
    if write {
        let mut text = String::from(
            "# The test files of the rules that give the outcome their name says\n# (written by tests/conformance.rs).\n",
        );
        for f in &now {
            text.push_str(f);
            text.push('\n');
        }
        std::fs::write(&list, text).unwrap();
        return;
    }
    let lost: Vec<String> = before
        .difference(&now)
        .map(|f| {
            let d = verdicts
                .iter()
                .find(|v| &v.file == f)
                .map_or("", |v| v.detail.as_str());
            format!("{f}: {d}")
        })
        .collect();
    assert!(
        lost.is_empty(),
        "test files that no longer give the expected outcome:\n{}",
        lost.join("\n")
    );
    let gained = now.difference(&before).count();
    if gained > 0 {
        eprintln!(
            "{gained} more test files give the expected outcome: IFCFORGE_WRITE_CONFORMANCE=1 records them"
        );
    }
}

/// The tables of the documentation generated from the outcomes, between
/// markers: checked, or rewritten when `write`.
fn tables(rules: &Rules, per_rule: &BTreeMap<String, (usize, usize)>, write: bool) {
    let enabled: Vec<_> = rules
        .features()
        .iter()
        .filter(|f| !f.has_tag("disabled"))
        .collect();
    let files: usize = per_rule.values().map(|x| x.0).sum();
    let matching: usize = per_rule.values().map(|x| x.1).sum();
    let tested = per_rule.len();
    let whole = per_rule.values().filter(|x| x.0 == x.1).count();
    let short: Vec<&str> = per_rule
        .iter()
        .filter(|(_, x)| x.0 != x.1)
        .map(|(c, _)| c.as_str())
        .collect();
    let pct = |n: usize, d: usize| {
        if d == 0 {
            0.0
        } else {
            100.0 * n as f64 / d as f64
        }
    };
    let thousands = |n: usize| {
        let s = n.to_string();
        let mut out = String::new();
        for (i, c) in s.chars().enumerate() {
            if i > 0 && (s.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
        out
    };

    // docs/rules.md: every rule.
    let mut md = String::from(
        "| Rule | Name | Kind | Test files | Expected outcome |\n|---|---|---|---|---|\n",
    );
    for f in &enabled {
        let code = f.code().to_uppercase();
        let name = f
            .name
            .trim()
            .split_once('-')
            .map_or("", |x| x.1)
            .trim()
            .to_string();
        let (n, ok) = per_rule.get(&code).copied().unwrap_or((0, 0));
        let outcome = if n == 0 {
            "no test file".to_string()
        } else if ok == n {
            format!("✅ {ok} of {n}")
        } else {
            format!("{ok} of {n}")
        };
        md.push_str(&format!(
            "| `{code}` | {name} | {} | {n} | {outcome} |\n",
            ifcforge_rules::report::kind(f)
        ));
    }

    // docs/coverage.md and web/coverage.html: the summary.
    let short_md = if short.is_empty() {
        "Every rule gives the outcome of the validation service on every one of its test files."
            .to_string()
    } else {
        format!(
            "Rules short of it: {}.",
            short
                .iter()
                .map(|c| format!("`{c}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let short_html = if short.is_empty() {
        "Every rule gives the outcome of the validation service on every one of its test files."
            .to_string()
    } else {
        format!("Rules short of it: {}.", short.join(", "))
    };
    let cov_md = format!(
        "| | Rules | Test files with the expected outcome |\n|---|---|---|\n| Run natively | {} of {} enabled rules | {} of {} ({:.0}%) |\n| Every test file of the rule as expected | {} of {} rules with test files | |\n\n{}\n",
        enabled.len(),
        enabled.len(),
        thousands(matching),
        thousands(files),
        pct(matching, files),
        whole,
        tested,
        short_md
    );
    let cell = |n: usize, d: usize, what: &str| {
        let p = pct(n, d);
        format!(
            "<td class=\"{}\"><b>{:.0}%</b> <span>{} of {} {what}</span></td>",
            if n == d { "full" } else { "part" },
            p,
            thousands(n),
            thousands(d)
        )
    };
    let cov_html = format!(
        "    <table class=\"cov\">\n      <tbody>\n        <tr><th>Rules run natively</th>{}</tr>\n        <tr><th>Test files giving the outcome the validation service gives</th>{}</tr>\n        <tr><th>Rules giving it on every one of their test files</th>{}</tr>\n      </tbody>\n    </table>\n    <p class=\"muted\">{}</p>\n",
        cell(enabled.len(), enabled.len(), "enabled rules"),
        cell(matching, files, "files"),
        cell(whole, tested, "rules"),
        short_html
    );

    let docs = root().join("../../docs");
    let web = root().join("../../web");
    let mut stale = Vec::new();
    for (path, text, marker) in [
        (docs.join("rules.md"), md, "rules table"),
        (docs.join("coverage.md"), cov_md, "rules coverage"),
        (web.join("coverage.html"), cov_html, "rules coverage"),
    ] {
        let (start, end) = (
            format!("<!-- {marker}: start -->"),
            format!("<!-- {marker}: end -->"),
        );
        let file = std::fs::read_to_string(&path).unwrap();
        let (Some(a), Some(b)) = (file.find(&start), file.find(&end)) else {
            panic!(
                "{}: the markers of the {marker} are missing",
                path.display()
            );
        };
        let a = a + start.len();
        let want = format!("\n{text}");
        if file[a..b] != want {
            if write {
                std::fs::write(&path, format!("{}{}{}", &file[..a], want, &file[b..])).unwrap();
            } else {
                stale.push(path.display().to_string());
            }
        }
    }
    assert!(
        stale.is_empty(),
        "out of date (IFCFORGE_WRITE_CONFORMANCE=1 rewrites them): {}",
        stale.join(", ")
    );
}
