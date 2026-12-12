// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The rules' results as a section of the check report.

use ifcforge_check::{BsOutcome, BsRule, BsRules, Counts, Status};
use ifcforge_model::Model;

use crate::runner::{RuleResult, Severity};
use crate::{Feature, Rules};

/// The repository and revision of the embedded rules.
pub const SOURCE: &str = "buildingSMART/ifc-gherkin-rules 669bc4accf8aea5c286e60cdf72a2028cf179a6d";

const KINDS: [&str; 3] = [
    "implementer-agreement",
    "informal-proposition",
    "industry-practice",
];

/// The kind of a rule: `implementer-agreement`, `informal-proposition` or
/// `industry-practice`.
pub fn kind(f: &Feature) -> String {
    KINDS
        .iter()
        .find(|k| f.has_tag(k))
        .map_or(String::new(), |k| k.to_string())
}

/// Runs every enabled rule on a model and gives the section of the
/// report, listing at most `max_items` problems; `progress` is told the
/// rules done, their number and the rule starting.
pub fn section(
    rules: &Rules,
    model: &Model,
    max_items: usize,
    progress: &mut dyn FnMut(u64, u64, &str),
) -> BsRules {
    // Each rule keeps what the report can list; the rest is counted.
    let results = rules.run_keeping(model, max_items, progress);
    // What runs next (the geometry) does not need the inverse references.
    model.release_reverse_index();
    let mut out = BsRules {
        source: SOURCE.into(),
        ..BsRules::default()
    };
    let mut not_run = 0;
    for (f, r) in rules
        .features()
        .iter()
        .filter(|f| !f.has_tag("disabled"))
        .zip(&results)
    {
        out.rules.push(rule(
            f,
            r,
            model,
            &mut out.outcomes,
            &mut out.totals,
            max_items,
        ));
        if !r.problems.is_empty() {
            not_run += 1;
        }
    }
    out.status = if out.totals.errors > 0 {
        Status::Failed
    } else if out.totals.warnings > 0 {
        Status::Warnings
    } else if out.rules.iter().all(|r| r.status == Status::NotApplicable) {
        Status::NotApplicable
    } else {
        Status::Passed
    };
    if not_run > 0 {
        out.note = format!("{not_run} rules could not be fully run on this file (see their notes)");
    }
    out
}

fn rule(
    f: &Feature,
    r: &RuleResult,
    model: &Model,
    list: &mut Vec<BsOutcome>,
    totals: &mut Counts,
    max: usize,
) -> BsRule {
    let (mut errors, mut warnings) = (0, 0);
    for o in &r.outcomes {
        let severity = match o.severity {
            Severity::Executed => continue,
            Severity::Error => {
                errors += 1;
                "error"
            }
            Severity::Warning => {
                warnings += 1;
                "warning"
            }
        };
        if list.len() < max {
            list.push(BsOutcome {
                code: r.code.clone(),
                severity: severity.into(),
                instance: o.instance,
                entity: o
                    .instance
                    .and_then(|i| model.entity_name(i).ok())
                    .unwrap_or_default(),
                scenario: o.scenario.clone(),
                step: o.step.clone(),
                expected: o.expected.clone(),
                observed: o.observed.clone(),
            });
        }
    }
    errors += r.more_errors;
    warnings += r.more_warnings;
    totals.errors += errors;
    totals.warnings += warnings;
    let status = if errors > 0 {
        Status::Failed
    } else if warnings > 0 {
        Status::Warnings
    } else if !r.problems.is_empty() {
        Status::NotPerformed
    } else if r.activated() {
        Status::Passed
    } else {
        Status::NotApplicable
    };
    let name = f
        .name
        .split_once(" - ")
        .map_or(f.name.as_str(), |(_, n)| n)
        .trim()
        .to_string();
    BsRule {
        code: r.code.clone(),
        name,
        kind: kind(f),
        version: r.version.unwrap_or(0),
        status,
        errors,
        warnings,
        note: r
            .problems
            .iter()
            .chain(&r.deviations)
            .cloned()
            .collect::<Vec<_>>()
            .join("; "),
    }
}

/// Whether the rules concern the file a report describes: read with an
/// IFC schema (IFC2X3, IFC4 or IFC4X3).
pub fn applies(report: &ifcforge_check::Report) -> bool {
    use ifcforge_check::Outcome;
    let ifc = report.schema.as_ref().is_some_and(|s| {
        let id = s.id.to_ascii_uppercase();
        id.starts_with("IFC2X3") || id.starts_with("IFC4")
    });
    ifc && matches!(report.result.outcome, Outcome::Valid | Outcome::Invalid)
}

/// The section when the rules could not be run (the model could not be
/// opened).
pub fn not_performed(why: &str) -> BsRules {
    BsRules {
        source: SOURCE.into(),
        status: Status::NotPerformed,
        note: why.into(),
        ..BsRules::default()
    }
}
