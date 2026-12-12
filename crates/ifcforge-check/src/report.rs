// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The reading and validation report: everything read, every check with
//! its status (performed, not applicable and why), and the verdict. The
//! same report is produced by every application; it is written as JSON
//! (for programs) and as a self-contained HTML page (for people).

use serde::Serialize;

/// Version of the report layout; incremented on incompatible changes.
pub const REPORT_FORMAT: u32 = 1;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    pub report_format: u32,
    pub tool: Tool,
    pub options: OptionsUsed,
    pub input: Input,
    /// ZIP container (ifcZIP), when the file is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container: Option<Container>,
    /// ifcXML document, when the file (or the ZIP entry) is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xml: Option<XmlInfo>,
    /// Part 21 header (for ifcXML, the header as transcoded).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header: Option<HeaderInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema: Option<SchemaInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
    /// Every check, in the order performed.
    pub checks: Vec<Check>,
    /// Every rule of the schema: checked on how many instances or values,
    /// with how many failures, or why it did not apply.
    pub rules: Vec<RuleStatus>,
    /// Problems found while reading and checking against the schema.
    pub diagnostics: Vec<DiagnosticItem>,
    pub diagnostics_total: Counts,
    /// Failed rules (the first ones; `rule_failures_total` counts all).
    pub rule_failures: Vec<RuleFailureItem>,
    pub rule_failures_total: Counts,
    /// The normative rules of the buildingSMART Validation Service, when
    /// they were run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buildingsmart: Option<BsRules>,
    /// The geometry of the products as the geometry engine meshes it,
    /// when it was computed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geometry: Option<GeometryReport>,
    pub timings: Vec<Timing>,
    pub memory: Memory,
    pub result: Verdict,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Tool {
    pub name: String,
    pub version: String,
    /// `console (macOS aarch64)`, `web (WebAssembly)`, ...
    pub platform: String,
    /// When the check started, as given by the host (ISO 8601).
    pub started_at: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct OptionsUsed {
    pub strict: bool,
    /// Memory budget in bytes (`None`: no limit).
    pub memory_budget: Option<u64>,
    pub rules: bool,
    /// Items listed at most per list (the rest are counted).
    pub max_items: usize,
    /// Schema forced by the user instead of the one the file declares.
    pub schema_override: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Input {
    pub name: String,
    pub size: u64,
    /// `STEP (ISO 10303-21)`, `ifcXML`, `ifcZIP (STEP)`, `ifcZIP (ifcXML)`
    /// or `unknown`.
    pub format: String,
    /// Bytes of the STEP data actually read (after decompression and
    /// transcoding).
    pub step_bytes: u64,
    /// For a file of a format checked through a conversion (IFC5 IFCX,
    /// converted to IFC4.3 first): what was converted to what. The checks
    /// then describe the converted model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub converted: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Container {
    pub entries: Vec<ZipEntryInfo>,
    /// Name of the entry read.
    pub chosen: Option<String>,
    /// Whether the data of the entry matched its CRC-32 and size.
    pub integrity: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ZipEntryInfo {
    pub name: String,
    pub method: String,
    pub compressed_size: u64,
    pub size: u64,
    pub crc32: String,
    pub encrypted: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct XmlInfo {
    pub root: String,
    pub namespace: String,
    /// Header items found in the document (name, value).
    pub header: Vec<(String, String)>,
    pub elements: u64,
    pub instances: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct HeaderInfo {
    pub edition: Option<u32>,
    pub implementation_level: Option<String>,
    pub description: Vec<String>,
    pub name: Option<String>,
    pub time_stamp: Option<String>,
    pub author: Vec<String>,
    pub organization: Vec<String>,
    pub preprocessor_version: Option<String>,
    pub originating_system: Option<String>,
    pub authorization: Option<String>,
    pub file_schema: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SchemaInfo {
    /// Name declared by the file.
    pub declared: Option<String>,
    /// Registry id of the schema used (`IFC4X3_ADD2`), or the name of the
    /// schema file given by the user.
    pub id: String,
    /// Human-readable release (`IFC 4.3 ADD2 (ISO 16739-1:2024)`).
    pub release: String,
    /// `current`, `retired`, ...
    pub status: String,
    /// `exact`, `approximate` (the declared schema was never published as
    /// EXPRESS, this is the closest one) or `user`.
    pub matching: String,
    /// Where the EXPRESS text came from and its SHA-256.
    pub source: String,
    pub sha256: String,
    /// Warnings of the compilation (known defects of the published schema).
    pub compile_warnings: u64,
    pub entities: u64,
    pub types: u64,
    pub functions: u64,
    pub global_rules: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Content {
    pub instances: u64,
    pub complex_instances: u64,
    pub data_sections: u64,
    pub anchors: u64,
    pub references: u64,
    pub signatures: u64,
    /// Instances per type, most frequent first.
    pub types: Vec<TypeCount>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TypeCount {
    pub name: String,
    pub count: u64,
    /// Whether the schema defines the type.
    pub known: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Performed, nothing wrong found.
    Passed,
    /// Performed, problems found.
    Failed,
    /// Performed, only warnings found.
    Warnings,
    /// Not relevant for this file (the reason says why).
    NotApplicable,
    /// Relevant but not performed (disabled, or an earlier step failed).
    #[default]
    NotPerformed,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Passed => "passed",
            Status::Failed => "failed",
            Status::Warnings => "warnings",
            Status::NotApplicable => "not applicable",
            Status::NotPerformed => "not performed",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Check {
    /// Stable identifier (`step.syntax`, `rules.where`, ...).
    pub id: String,
    pub name: String,
    /// What the check verifies, and against which standard.
    pub description: String,
    pub status: Status,
    /// Items checked (bytes, instances, evaluations, ...).
    pub checked: u64,
    pub unit: String,
    pub errors: u64,
    pub warnings: u64,
    /// Why it did not apply or was not performed, or a remark.
    pub note: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RuleStatus {
    /// `WHERE`, `UNIQUE`, `INVERSE`, `RULE`, `DERIVE`.
    pub kind: String,
    /// Entity, defined type or global rule declaring it.
    pub declared_in: String,
    /// Label (`WR1`), attribute, or position.
    pub rule: String,
    pub status: Status,
    /// Instances or values it was checked on.
    pub checked: u64,
    pub violations: u64,
    pub errors: u64,
    pub note: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DiagnosticItem {
    pub severity: String,
    /// Which step found it (`syntax`, `schema`).
    pub stage: String,
    pub line: Option<u64>,
    pub offset: u64,
    pub instance: Option<u64>,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RuleFailureItem {
    pub instance: Option<u64>,
    /// Line of the instance in an ifcXML document.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    pub kind: String,
    pub declared_in: String,
    pub rule: String,
    pub attribute: Option<String>,
    /// `violated` or `not evaluable`.
    pub outcome: String,
    pub detail: String,
    pub text: String,
}

/// The normative rules of the buildingSMART Validation Service
/// (implementer agreements, informal propositions and industry practices,
/// from `ifc-gherkin-rules`), run on the file.
#[derive(Debug, Clone, Default, Serialize)]
pub struct BsRules {
    /// The rules run: their repository and revision.
    pub source: String,
    pub status: Status,
    pub note: String,
    /// Every rule: whether it applies, and its errors and warnings.
    pub rules: Vec<BsRule>,
    /// The problems found (the first ones; `totals` counts all).
    pub outcomes: Vec<BsOutcome>,
    pub totals: Counts,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct BsRule {
    /// `ALB001`.
    pub code: String,
    pub name: String,
    /// `implementer-agreement`, `informal-proposition`,
    /// `industry-practice`.
    pub kind: String,
    pub version: u32,
    /// Passed, failed, warnings, not applicable, or not performed (a step
    /// that could not be run).
    pub status: Status,
    pub errors: u64,
    pub warnings: u64,
    pub note: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct BsOutcome {
    pub code: String,
    /// `error` or `warning`.
    pub severity: String,
    pub instance: Option<u64>,
    /// The entity of the instance.
    pub entity: String,
    pub scenario: String,
    pub step: String,
    pub expected: Option<String>,
    pub observed: Option<String>,
}

impl Report {
    /// Adds the outcome of the buildingSMART rules: their section, a check
    /// and their errors and warnings in the verdict.
    pub fn add_buildingsmart(&mut self, bs: BsRules) {
        let applied = bs
            .rules
            .iter()
            .filter(|r| r.status != Status::NotApplicable)
            .count() as u64;
        self.checks.push(Check {
            id: "buildingsmart.rules".into(),
            name: "buildingSMART rules".into(),
            description: "The normative rules of the buildingSMART Validation Service (implementer agreements, informal propositions, industry practices).".into(),
            status: bs.status,
            checked: applied,
            unit: "rules".into(),
            errors: bs.totals.errors,
            warnings: bs.totals.warnings,
            note: bs.note.clone(),
        });
        let v = &mut self.result;
        if matches!(v.outcome, Outcome::Valid | Outcome::Invalid) {
            v.errors += bs.totals.errors;
            v.warnings += bs.totals.warnings;
            if bs.totals.errors > 0 {
                v.outcome = Outcome::Invalid;
            }
            if bs.totals.errors + bs.totals.warnings > 0 {
                v.summary = format!(
                    "{}; buildingSMART rules: {} errors, {} warnings",
                    v.summary, bs.totals.errors, bs.totals.warnings
                );
            }
        }
        self.buildingsmart = Some(bs);
    }
}

/// The geometry of the products, as the geometry engine meshes their
/// body: what could not be converted, what is wrong with the result, and
/// what the engine repaired.
#[derive(Debug, Clone, Default, Serialize)]
pub struct GeometryReport {
    pub status: Status,
    pub note: String,
    /// Products looked at (openings, and spaces, are cut or left out).
    pub products: u64,
    /// Products with a body representation.
    pub with_body: u64,
    /// Products whose every body item was converted.
    pub converted: u64,
    /// Products with some body items not converted.
    pub partly: u64,
    /// Products with a body of which nothing was converted.
    pub failed: u64,
    pub triangles: u64,
    /// Per kind of finding: how many products, and how many times.
    pub totals: Vec<GeometryTotal>,
    /// The number of findings (`issues` lists the first ones).
    pub findings: u64,
    /// The findings (the first ones; `totals` counts all).
    pub issues: Vec<GeometryIssue>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct GeometryTotal {
    /// `not-converted`, `open-mesh`, `gaps-closed`, ...
    pub kind: String,
    /// `error` (not converted), `warning` (a doubtful result) or `repair`
    /// (the file was not quite right; the result is).
    pub severity: String,
    pub description: String,
    pub products: u64,
    pub count: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct GeometryIssue {
    pub product: u64,
    pub entity: String,
    pub global_id: String,
    pub name: String,
    pub kind: String,
    pub severity: String,
    /// The representation item (or opening) concerned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<u64>,
    /// Edges, corners, faces or holes.
    pub count: u64,
    pub detail: String,
}

impl Report {
    /// Adds the geometry section and its check. It does not change the
    /// verdict: the geometry is not part of conformance to the schema.
    pub fn add_geometry(&mut self, g: GeometryReport) {
        let count = |sev: &str| {
            g.totals
                .iter()
                .filter(|t| t.severity == sev)
                .map(|t| t.count)
                .sum::<u64>()
        };
        self.checks.push(Check {
            id: "geometry".into(),
            name: "Geometry".into(),
            description: "The body of every product meshed by the geometry engine: items not converted, open or inside-out results, and repairs made to the geometry as written.".into(),
            status: g.status,
            checked: g.with_body,
            unit: "products".into(),
            errors: count("error"),
            warnings: count("warning"),
            note: g.note.clone(),
        });
        self.geometry = Some(g);
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Counts {
    pub errors: u64,
    pub warnings: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Timing {
    pub stage: String,
    pub ms: f64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Memory {
    pub budget: Option<u64>,
    /// Bytes of the instance index held in memory.
    pub index_bytes: u64,
    /// Bytes written to the spill store (index, decompressed or transcoded
    /// data).
    pub spilled_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Read and checked: no error.
    Valid,
    /// Read and checked: errors found.
    Invalid,
    /// Read, but not checked against a schema (unknown schema).
    ReadOnly,
    /// Could not be read.
    #[default]
    Unreadable,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Verdict {
    pub outcome: Outcome,
    pub errors: u64,
    pub warnings: u64,
    pub summary: String,
}

impl Report {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
    }

    /// A plain-text summary, as printed by the console application.
    pub fn summary_text(&self) -> String {
        use std::fmt::Write;
        let mut s = String::new();
        let _ = writeln!(
            s,
            "file      {} ({} bytes, {})",
            self.input.name, self.input.size, self.input.format
        );
        if let Some(c) = &self.input.converted {
            let _ = writeln!(s, "converted {c}");
        }
        if let Some(sc) = &self.schema {
            let _ = writeln!(
                s,
                "schema    {} -> {} ({}, {})",
                sc.declared.as_deref().unwrap_or("-"),
                sc.id,
                sc.release,
                sc.matching
            );
        }
        if let Some(c) = &self.content {
            let _ = writeln!(
                s,
                "content   {} instances, {} types",
                c.instances,
                c.types.len()
            );
        }
        for c in &self.checks {
            let extra = if c.errors + c.warnings > 0 {
                format!(" ({} errors, {} warnings)", c.errors, c.warnings)
            } else {
                String::new()
            };
            let note = if c.note.is_empty() {
                String::new()
            } else {
                format!(" - {}", c.note)
            };
            let _ = writeln!(
                s,
                "  [{:<14}] {}: {} {}{extra}{note}",
                c.status.label(),
                c.name,
                c.checked,
                c.unit
            );
        }
        let _ = writeln!(
            s,
            "result    {} - {}",
            match self.result.outcome {
                Outcome::Valid => "VALID",
                Outcome::Invalid => "INVALID",
                Outcome::ReadOnly => "READ (not validated)",
                Outcome::Unreadable => "UNREADABLE",
            },
            self.result.summary
        );
        s
    }
}
