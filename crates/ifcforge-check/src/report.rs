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
