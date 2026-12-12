// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Reading and validating a file, whatever its format, into a detailed
//! [`Report`]: STEP files (ISO 10303-21, any edition), ifcXML (ISO
//! 10303-28) and ifcZIP (a ZIP archive holding either). This is the engine
//! of the console and web applications; it runs single-threaded, within an
//! optional memory budget, and calls back with its progress.
//!
//! Steps: the container is opened (ZIP entries are decompressed to the
//! spill store), ifcXML is transcoded to Part 21, the Part 21 data is
//! scanned and indexed, the schema is identified and compiled, every
//! instance is checked against it, then every rule of the schema is
//! evaluated. Each step is recorded as a check, with what it covered, or
//! why it did not apply.

pub mod html;
pub mod ifcxml;
mod input;
mod open;
pub mod report;
pub mod sha256;
pub mod xml;

use std::rc::Rc;

use ifcforge_eval::{RuleKind, RuleOptions, check_rules};
use ifcforge_schema::SchemaIr;
use ifcforge_schema::registry::{self, Match, SchemaEntry};
use ifcforge_step::spill::SpillFactory;
use ifcforge_step::{
    ByteSource, Diagnostic, Progress, ReadOptions, Severity, StepFile, validate_with,
};

pub use input::{Format, Identified, Payload, identify};
pub use open::{Opened, SchemaResolver, open};
pub use report::*;

/// A step of the work, reported to the progress callback with what is done
/// out of a total (0 when it cannot be known in advance) and a detail.
///
/// The numbers (`as u32`) are part of the WebAssembly interface: `web/app.js`
/// lists the stages in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Detecting the format (and reading the ZIP directory); no total.
    Identify,
    /// Decompressing the ZIP entry (bytes of compressed data).
    Decompress,
    /// Parsing and compiling the EXPRESS schema (2 steps).
    Schema,
    /// Transcoding ifcXML to Part 21 (bytes of XML, per pass).
    Transcode,
    /// Scanning and indexing the Part 21 data (bytes).
    Scan,
    /// Checking instances against the schema (instances).
    Validate,
    /// Evaluating the rules of each instance (instances).
    Rules,
    /// Building the reverse reference index for inverse attributes
    /// (instances scanned, per pass).
    ReverseIndex,
    /// Comparing instances with equal UNIQUE hashes (instances).
    Unique,
    /// Evaluating the global rules (rules).
    Global,
    /// Locating the lines of the problems listed (bytes).
    Lines,
    /// Running the buildingSMART rules (rules).
    BuildingSmart,
    /// Meshing the body of every product (products).
    Geometry,
}

impl Stage {
    pub const ALL: [Stage; 13] = [
        Stage::Identify,
        Stage::Decompress,
        Stage::Schema,
        Stage::Transcode,
        Stage::Scan,
        Stage::Validate,
        Stage::Rules,
        Stage::ReverseIndex,
        Stage::Unique,
        Stage::Global,
        Stage::Lines,
        Stage::BuildingSmart,
        Stage::Geometry,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Stage::Identify => "identifying the file",
            Stage::Decompress => "decompressing",
            Stage::Schema => "compiling the schema",
            Stage::Transcode => "transcoding ifcXML",
            Stage::Scan => "reading",
            Stage::Validate => "checking instances",
            Stage::Rules => "evaluating rules",
            Stage::ReverseIndex => "indexing references",
            Stage::Unique => "comparing UNIQUE values",
            Stage::Global => "evaluating global rules",
            Stage::Lines => "locating lines",
            Stage::BuildingSmart => "running the buildingSMART rules",
            Stage::Geometry => "meshing the geometry",
        }
    }

    /// What `done` and `total` count.
    pub fn unit(self) -> &'static str {
        match self {
            Stage::Decompress | Stage::Transcode | Stage::Scan | Stage::Lines => "bytes",
            Stage::Validate | Stage::Rules | Stage::ReverseIndex | Stage::Unique => "instances",
            Stage::Global | Stage::BuildingSmart => "rules",
            Stage::Geometry => "products",
            Stage::Schema => "steps",
            Stage::Identify => "",
        }
    }
}

/// `(stage, done, total, detail)`; `total` is 0 when unknown.
pub type ProgressFn = Rc<dyn Fn(Stage, u64, u64, &str)>;

/// The EXPRESS text of a schema, as found by the host.
#[derive(Debug, Clone)]
pub struct SchemaText {
    pub text: String,
    /// Where it came from (path or URL).
    pub source: String,
}

/// How to check.
#[derive(Clone)]
pub struct CheckOptions {
    /// Name of the file, for the report.
    pub file_name: String,
    /// Reject any deviation from ISO 10303-21 instead of reading on.
    pub strict: bool,
    /// Bytes of memory for the structures that grow with the file (`None`:
    /// no limit); the rest goes to the spill store.
    pub memory_budget: Option<usize>,
    /// Makes spill stores (temporary files, an OPFS file).
    pub spill: Option<SpillFactory>,
    /// Evaluate the rules of the schema.
    pub rules: bool,
    /// Items listed at most per list of the report.
    pub max_items: usize,
    /// `console (macOS aarch64)`, `web (WebAssembly)`.
    pub platform: String,
    /// ISO 8601 time of the start, given by the host.
    pub started_at: String,
    /// A schema to use instead of the one the file declares (name, text).
    pub schema_override: Option<(String, SchemaText)>,
    pub progress: Option<ProgressFn>,
    /// Milliseconds from an arbitrary origin; `None`: the system clock
    /// (not available in WebAssembly without a host).
    pub clock: Option<Rc<dyn Fn() -> f64>>,
}

impl std::fmt::Debug for CheckOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckOptions")
            .field("file_name", &self.file_name)
            .field("strict", &self.strict)
            .field("memory_budget", &self.memory_budget)
            .field("rules", &self.rules)
            .finish()
    }
}

impl Default for CheckOptions {
    fn default() -> Self {
        Self {
            file_name: String::new(),
            strict: false,
            memory_budget: None,
            spill: ReadOptions::default().spill,
            rules: true,
            max_items: 1000,
            platform: String::new(),
            started_at: String::new(),
            schema_override: None,
            progress: None,
            clock: None,
        }
    }
}

/// Finds the EXPRESS text of a registered schema (a file, a download).
pub type SchemaProvider<'a> = dyn FnMut(&'static SchemaEntry) -> Result<SchemaText, String> + 'a;

struct Clock {
    host: Option<Rc<dyn Fn() -> f64>>,
    #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
    start: std::time::Instant,
}

impl Clock {
    fn new(host: Option<Rc<dyn Fn() -> f64>>) -> Self {
        Self {
            host,
            #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
            start: std::time::Instant::now(),
        }
    }

    fn now(&self) -> f64 {
        if let Some(h) = &self.host {
            return h();
        }
        #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
        return self.start.elapsed().as_secs_f64() * 1000.0;
        #[cfg(all(target_family = "wasm", target_os = "unknown"))]
        0.0
    }
}

/// Compiles EXPRESS text into a schema; `lenient` accepts the known
/// defects of some published schemas, reporting them as warnings.
pub fn compile_schema(text: &str, lenient: bool) -> Result<(SchemaIr, u64), String> {
    compile_schema_with(text, lenient, &|_, _| {})
}

/// [`compile_schema`], telling `step(n, what)` as it goes (2 steps).
fn compile_schema_with(
    text: &str,
    lenient: bool,
    step: &dyn Fn(u64, &str),
) -> Result<(SchemaIr, u64), String> {
    let options = ifcforge_express::ParseOptions { lenient };
    step(0, "parsing the EXPRESS text");
    let parsed = ifcforge_express::parse_with(text, options)
        .map_err(|e| format!("EXPRESS syntax: {}", e.display_with(text)))?;
    step(1, "resolving names, compiling declarations and layouts");
    let name = ifcforge_schema::top_level_schema(&parsed.syntax)
        .map_err(|e| e.display_with(text).to_string())?;
    let (ir, semantic) =
        ifcforge_schema::compile_in(&parsed.syntax, &name, lenient).map_err(|diags| {
            diags
                .iter()
                .take(5)
                .map(|d| d.message.clone())
                .collect::<Vec<_>>()
                .join("; ")
        })?;
    Ok((ir, (parsed.warnings.len() + semantic.len()) as u64))
}

/// Reads and checks `source`, returning the report. Never fails: problems
/// are in the report.
pub fn check<S: ByteSource>(
    source: S,
    options: &CheckOptions,
    schemas: &mut SchemaProvider<'_>,
) -> Report {
    let clock = Clock::new(options.clock.clone());
    let mut r = Run {
        options,
        clock,
        report: Report {
            report_format: REPORT_FORMAT,
            tool: Tool {
                name: "ifcforge".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                platform: options.platform.clone(),
                started_at: options.started_at.clone(),
            },
            options: OptionsUsed {
                strict: options.strict,
                memory_budget: options.memory_budget.map(|b| b as u64),
                rules: options.rules,
                max_items: options.max_items,
                schema_override: options.schema_override.as_ref().map(|s| s.0.clone()),
            },
            input: Input {
                name: options.file_name.clone(),
                size: source.len(),
                ..Input::default()
            },
            memory: Memory {
                budget: options.memory_budget.map(|b| b as u64),
                ..Memory::default()
            },
            ..Report::default()
        },
        spilled: 0,
        xml_lines: None,
    };
    r.run(source, schemas);
    r.report
}

struct Run<'o> {
    options: &'o CheckOptions,
    clock: Clock,
    report: Report,
    /// Bytes of decompressed or transcoded data in the spill store.
    spilled: u64,
    /// For ifcXML: the line in the document of each transcoded instance.
    xml_lines: Option<ifcforge_step::spill::Stash<u64>>,
}

fn check_item(id: &str, name: &str, description: &str) -> Check {
    Check {
        id: id.into(),
        name: name.into(),
        description: description.into(),
        ..Check::default()
    }
}

impl Run<'_> {
    /// The line in the ifcXML document of transcoded instance `#n`.
    fn xml_line(&self, n: u64) -> Option<u64> {
        let lines = self.xml_lines.as_ref()?;
        let i = n.checked_sub(1)? as usize;
        (i < lines.len()).then(|| lines.get(i))
    }

    /// Reports a step as complete.
    fn done(&self, stage: Stage, total: u64) {
        self.tell(stage, total, total, "");
    }

    fn tell(&self, stage: Stage, done: u64, total: u64, detail: &str) {
        if let Some(p) = &self.options.progress {
            p(stage, done, total, detail);
        }
    }

    fn progress_of(&self, stage: Stage, total: u64) -> Option<Progress> {
        self.progress_detailed(stage, total, String::new())
    }

    fn progress_detailed(&self, stage: Stage, total: u64, detail: String) -> Option<Progress> {
        let p = self.options.progress.clone()?;
        p(stage, 0, total, &detail);
        Some(Progress::new(move |n| p(stage, n, total, &detail)))
    }

    fn timed<T>(&mut self, stage: &str, f: impl FnOnce(&mut Self) -> T) -> T {
        let t0 = self.clock.now();
        let out = f(self);
        let ms = self.clock.now() - t0;
        self.report.timings.push(Timing {
            stage: stage.into(),
            ms: (ms * 10.0).round() / 10.0,
        });
        out
    }

    fn fatal(&mut self, why: String) {
        self.report.result = Verdict {
            outcome: Outcome::Unreadable,
            errors: self.report.diagnostics_total.errors.max(1),
            warnings: self.report.diagnostics_total.warnings,
            summary: why,
        };
    }

    fn run<S: ByteSource>(&mut self, source: S, schemas: &mut SchemaProvider<'_>) {
        self.tell(Stage::Identify, 0, 0, "detecting the format");
        let identified = identify(&source);
        self.tell(Stage::Identify, 1, 1, "");
        let id = match identified {
            Ok(id) => id,
            Err(e) => {
                self.report.input.format = "unknown".into();
                return self.fatal(format!("cannot read the file: {e}"));
            }
        };
        self.report.input.format = id.describe();
        // The container.
        let mut c = check_item(
            "container.zip",
            "ZIP container (ifcZIP)",
            "The archive's central directory is read (PKWARE APPNOTE, ZIP64 included), one IFC entry is chosen and decompressed (stored or DEFLATE, RFC 1951), and its data is checked against the CRC-32 and size of the directory.",
        );
        let payload = match &id.zip {
            None => {
                c.status = Status::NotApplicable;
                c.note = "the file is not a ZIP archive".into();
                self.report.checks.push(c);
                input::Payload::Plain(source)
            }
            Some(z) => {
                let mut container = Container {
                    entries: z
                        .entries
                        .iter()
                        .map(|e| ZipEntryInfo {
                            name: e.name.clone(),
                            method: e.method_name(),
                            compressed_size: e.compressed_size,
                            size: e.size,
                            crc32: format!("{:08x}", e.crc),
                            encrypted: e.encrypted,
                        })
                        .collect(),
                    chosen: z.chosen.map(|i| z.entries[i].name.clone()),
                    integrity: None,
                };
                c.checked = z.entries.len() as u64;
                c.unit = "entries".into();
                let Some(chosen) = z.chosen else {
                    c.status = Status::Failed;
                    c.errors = 1;
                    c.note = "no .ifc, .ifcXML or .xml entry in the archive".into();
                    self.report.checks.push(c);
                    self.report.container = Some(container);
                    return self.fatal("the ZIP archive holds no IFC file".into());
                };
                if z.entries
                    .iter()
                    .filter(|e| input::is_ifc_name(&e.name))
                    .count()
                    > 1
                {
                    c.warnings += 1;
                    c.note = format!(
                        "several IFC entries: the first one, {}, is read",
                        z.entries[chosen].name
                    );
                }
                let entry = z.entries[chosen].clone();
                let progress = self.progress_detailed(
                    Stage::Decompress,
                    entry.compressed_size,
                    format!(
                        "{} ({}, {} bytes)",
                        entry.name,
                        entry.method_name(),
                        entry.size
                    ),
                );
                let opened = self.timed("decompress", |me| {
                    input::open_entry(source, &entry, me.options, progress.as_ref())
                });
                match opened {
                    Ok((payload, spilled)) => {
                        self.done(Stage::Decompress, entry.compressed_size);
                        self.spilled += spilled;
                        container.integrity = Some(true);
                        c.status = if c.warnings > 0 {
                            Status::Warnings
                        } else {
                            Status::Passed
                        };
                        self.report.checks.push(c);
                        self.report.container = Some(container);
                        payload
                    }
                    Err(e) => {
                        container.integrity = Some(false);
                        c.status = Status::Failed;
                        c.errors += 1;
                        c.note = e.clone();
                        self.report.checks.push(c);
                        self.report.container = Some(container);
                        return self.fatal(e);
                    }
                }
            }
        };
        if id.inner == Format::Xml {
            self.run_xml(payload, &id, schemas);
        } else if id.inner == Format::Step {
            let mut x = check_item(
                "xml.transcode",
                "ifcXML document (ISO 10303-28)",
                "An ifcXML document is parsed as XML 1.0 and every element is mapped to the entity instances and attribute values of the schema.",
            );
            x.status = Status::NotApplicable;
            x.note = "the data is STEP (ISO 10303-21), not ifcXML".into();
            self.report.checks.push(x);
            self.run_step(payload, None, schemas);
        } else {
            self.fatal("the file is neither STEP (ISO 10303-21) nor ifcXML".into());
        }
    }

    fn run_xml<S: ByteSource>(
        &mut self,
        payload: input::Payload<S>,
        id: &Identified,
        schemas: &mut SchemaProvider<'_>,
    ) {
        let mut x = check_item(
            "xml.transcode",
            "ifcXML document (ISO 10303-28)",
            "An ifcXML document is parsed as XML 1.0 and every element is mapped to the entity instances and attribute values of the schema (ISO 10303-28 configuration of buildingSMART), producing the equivalent STEP data, which then goes through every check below.",
        );
        let root = id
            .xml_root
            .as_ref()
            .map(|r| r.0.to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(root.as_str(), "ifcxml" | "iso_10303_28" | "uos") {
            x.status = Status::Failed;
            x.errors = 1;
            x.note = if root.is_empty() {
                "the document has no root element".into()
            } else {
                format!("the root element <{root}> is not ifcXML (iso_10303_28, uos or ifcXML)")
            };
            let note = x.note.clone();
            self.report.checks.push(x);
            return self.fatal(format!("not an ifcXML document: {note}"));
        }
        let declared = id.schema.clone();
        let Some(resolved) = self.resolve_schema(declared.as_deref(), schemas) else {
            x.status = Status::NotPerformed;
            x.note =
                "the schema of the document is unknown: ifcXML cannot be mapped without it".into();
            self.report.checks.push(x);
            return self.fatal("unknown ifcXML schema".into());
        };
        let total = payload.len();
        let tell = self.options.progress.clone();
        let progress = move |done: u64, total: u64, detail: &str| {
            if let Some(p) = &tell {
                p(Stage::Transcode, done, total, detail);
            }
        };
        let result = self.timed("transcode", |me| {
            ifcxml::transcode(&payload, &resolved.0, me.options, Some(&progress))
        });
        drop(payload);
        self.done(Stage::Transcode, total);
        match result {
            Ok(t) => {
                self.spilled += t.source.len();
                x.checked = t.info.elements;
                x.unit = "elements".into();
                x.errors = t.diagnostics.errors;
                x.warnings = t.diagnostics.warnings;
                x.status = if x.errors > 0 {
                    Status::Failed
                } else if x.warnings > 0 {
                    Status::Warnings
                } else {
                    Status::Passed
                };
                self.report.xml = Some(t.info.clone());
                self.report.checks.push(x);
                for d in &t.diagnostics.list {
                    self.push_diagnostic(d, "ifcXML", t.line_of(d.offset));
                }
                self.report.diagnostics_total.errors += t.diagnostics.errors;
                self.report.diagnostics_total.warnings += t.diagnostics.warnings;
                let (source, lines) = t.into_parts();
                self.xml_lines = Some(lines);
                self.run_step(
                    input::Payload::<S>::store(source, self.options),
                    Some(resolved),
                    schemas,
                );
            }
            Err(e) => {
                x.status = Status::Failed;
                x.errors = 1;
                x.note = e.clone();
                self.report.checks.push(x);
                self.fatal(e);
            }
        }
    }

    /// The schema for `declared` (or the override): compiled, with its
    /// description recorded in the report and the check of the step.
    fn resolve_schema(
        &mut self,
        declared: Option<&str>,
        schemas: &mut SchemaProvider<'_>,
    ) -> Option<(SchemaIr, SchemaInfo)> {
        let mut c = check_item(
            "schema.identify",
            "Schema identification",
            "The schema named by the file (FILE_SCHEMA, or the ifcXML namespace) is looked up among the registered IFC releases; its published EXPRESS text is verified (SHA-256) and compiled (ISO 10303-11).",
        );
        let mut info = SchemaInfo {
            declared: declared.map(str::to_string),
            ..SchemaInfo::default()
        };
        let (text, lenient) = if let Some((name, text)) = &self.options.schema_override {
            info.id = name.clone();
            info.release = "given by the user".into();
            info.status = "-".into();
            info.matching = "user".into();
            (text.clone(), false)
        } else {
            let Some(name) = declared else {
                c.status = Status::Failed;
                c.errors = 1;
                c.note = "the file declares no schema".into();
                self.report.checks.push(c);
                return None;
            };
            let Some((entry, m)) = registry::resolve_file_schema(name) else {
                c.status = Status::Failed;
                c.errors = 1;
                c.note = format!(
                    "'{name}' is not a known IFC schema: only the reading checks are performed (give the EXPRESS schema to validate against it)"
                );
                self.report.checks.push(c);
                return None;
            };
            info.id = entry.id.into();
            info.release = entry.release.into();
            info.status = entry.status.as_str().into();
            info.matching = match m {
                Match::Exact => "exact".into(),
                Match::Approximate => "approximate".into(),
            };
            if m == Match::Approximate {
                c.warnings += 1;
                c.note = format!(
                    "'{name}' was never published as EXPRESS; {} is the closest published schema",
                    entry.id
                );
            }
            match schemas(entry) {
                Ok(t) => {
                    let sum = sha256::sha256_hex(t.text.as_bytes());
                    if sum != entry.sha256 {
                        c.status = Status::Failed;
                        c.errors += 1;
                        c.note = format!(
                            "the EXPRESS text of {} from {} has SHA-256 {sum}, expected {}",
                            entry.id, t.source, entry.sha256
                        );
                        self.report.checks.push(c);
                        self.report.schema = Some(info);
                        return None;
                    }
                    (t, entry.lenient)
                }
                Err(e) => {
                    c.status = Status::Failed;
                    c.errors += 1;
                    c.note = format!("the EXPRESS text of {} is not available: {e}", entry.id);
                    self.report.checks.push(c);
                    self.report.schema = Some(info);
                    return None;
                }
            }
        };
        info.source = text.source.clone();
        info.sha256 = sha256::sha256_hex(text.text.as_bytes());
        let what = format!(
            "{} ({} KiB of EXPRESS{})",
            info.id,
            text.text.len() >> 10,
            if lenient { ", lenient" } else { "" }
        );
        let tell = self.options.progress.clone();
        let step = move |n: u64, detail: &str| {
            if let Some(p) = &tell {
                p(Stage::Schema, n, 2, &format!("{what}: {detail}"));
            }
        };
        let compiled = self.timed("schema", |_| {
            compile_schema_with(&text.text, lenient, &step)
        });
        self.done(Stage::Schema, 2);
        match compiled {
            Ok((ir, warnings)) => {
                info.compile_warnings = warnings;
                info.entities = ir.entities.len() as u64;
                info.types = ir.types.len() as u64;
                info.functions = ir.functions.len() as u64;
                info.global_rules = ir.rules.len() as u64;
                c.checked = 1;
                c.unit = "schema".into();
                c.status = if c.warnings > 0 {
                    Status::Warnings
                } else {
                    Status::Passed
                };
                if c.note.is_empty() && warnings > 0 {
                    c.note = format!(
                        "{warnings} known defects of the published schema accepted in lenient mode"
                    );
                }
                self.report.checks.push(c);
                self.report.schema = Some(info.clone());
                Some((ir, info))
            }
            Err(e) => {
                c.status = Status::Failed;
                c.errors += 1;
                c.note = format!("the schema does not compile: {e}");
                self.report.checks.push(c);
                self.report.schema = Some(info);
                None
            }
        }
    }

    fn push_diagnostic(&mut self, d: &Diagnostic, stage: &str, line: Option<u64>) {
        if self.report.diagnostics.len() >= self.options.max_items {
            return;
        }
        self.report.diagnostics.push(DiagnosticItem {
            severity: match d.severity {
                Severity::Error => "error".into(),
                Severity::Warning => "warning".into(),
            },
            stage: stage.into(),
            line,
            offset: d.offset,
            instance: d.instance,
            message: d.message.clone(),
        });
    }

    fn run_step<S: ByteSource>(
        &mut self,
        payload: input::Payload<S>,
        resolved: Option<(SchemaIr, SchemaInfo)>,
        schemas: &mut SchemaProvider<'_>,
    ) {
        let transcoded = matches!(payload, input::Payload::Store(_)) && resolved.is_some();
        let step_len = payload.len();
        self.report.input.step_bytes = step_len;
        let budget = self.options.memory_budget;
        let read_options = ReadOptions {
            strict: self.options.strict,
            memory_budget: budget.map(|b| b / 2),
            spill: self.options.spill.clone(),
            progress: self.progress_of(Stage::Scan, step_len),
            max_diagnostics: self.options.max_items,
            ..ReadOptions::default()
        };
        let mut syntax = check_item(
            "step.syntax",
            "STEP syntax (ISO 10303-21)",
            "The exchange structure is split into statements and tokens: ISO-10303-21 / END-ISO-10303-21 markers, HEADER, DATA, ANCHOR, REFERENCE and SIGNATURE sections, instance names, comments, string and binary encodings (all editions).",
        );
        let opened = self.timed("read", |_| StepFile::open(payload, read_options));
        self.done(Stage::Scan, step_len);
        let f = match opened {
            Ok(f) => f,
            Err(e) => {
                syntax.status = Status::Failed;
                syntax.errors = 1;
                syntax.note = e.to_string();
                self.report.checks.push(syntax);
                return self.fatal(format!("the STEP data cannot be read: {e}"));
            }
        };
        self.report.memory.index_bytes = f.index_bytes() as u64;
        syntax.checked = step_len;
        syntax.unit = "bytes".into();
        let (mut syntax_errors, mut syntax_warnings) = (0, 0);
        for d in &f.diagnostics.list {
            match d.severity {
                Severity::Error => syntax_errors += 1,
                Severity::Warning => syntax_warnings += 1,
            }
        }
        // Diagnostics beyond the list are counted in the totals.
        syntax_errors = syntax_errors.max(f.diagnostics.errors);
        syntax_warnings = syntax_warnings.max(f.diagnostics.warnings);
        syntax.errors = syntax_errors;
        syntax.warnings = syntax_warnings;
        syntax.status = status_of(syntax_errors, syntax_warnings);
        self.report.checks.push(syntax);
        // Header.
        let h = &f.header;
        let mut header = check_item(
            "step.header",
            "Header section",
            "FILE_DESCRIPTION, FILE_NAME and FILE_SCHEMA are present with valid values; the edition and implementation level are read from FILE_DESCRIPTION.",
        );
        header.checked = 3;
        header.unit = "entities".into();
        let missing: Vec<&str> = ["FILE_DESCRIPTION", "FILE_NAME", "FILE_SCHEMA"]
            .into_iter()
            .filter(|n| h.entity(n).is_none())
            .collect();
        if missing.is_empty() {
            header.status = Status::Passed;
        } else {
            header.status = Status::Failed;
            header.errors = missing.len() as u64;
            header.note = format!("missing {}", missing.join(", "));
        }
        if transcoded {
            header.note = "header produced from the ifcXML document".into();
        }
        self.report.checks.push(header);
        self.report.header = Some(HeaderInfo {
            edition: h.edition(),
            implementation_level: h.implementation_level().map(str::to_string),
            description: h.description().into_iter().map(str::to_string).collect(),
            name: h.name().map(str::to_string),
            time_stamp: h.time_stamp().map(str::to_string),
            author: h.author().into_iter().map(str::to_string).collect(),
            organization: h.organization().into_iter().map(str::to_string).collect(),
            preprocessor_version: h.preprocessor_version().map(str::to_string),
            originating_system: h.originating_system().map(str::to_string),
            authorization: h.authorization().map(str::to_string),
            file_schema: h.schemas().into_iter().map(str::to_string).collect(),
        });
        let mut e3 = check_item(
            "step.edition3",
            "Edition 3 sections",
            "ANCHOR, REFERENCE and SIGNATURE sections and several DATA sections (ISO 10303-21:2016) are read; references to external instances and values are resolved against the REFERENCE section.",
        );
        let extra = f.anchors.len() + f.references.len() + f.signatures.len();
        if extra == 0 && f.sections.len() <= 1 {
            e3.status = Status::NotApplicable;
            e3.note =
                "the file has a single DATA section and no ANCHOR, REFERENCE or SIGNATURE section"
                    .into();
        } else {
            e3.status = Status::Passed;
            e3.checked = (extra + f.sections.len()) as u64;
            e3.unit = "sections and entries".into();
            if !f.signatures.is_empty() {
                e3.note = "signatures are read but not verified".into();
            }
        }
        self.report.checks.push(e3);
        // Content.
        let counts = f.counts();
        let complex = if counts.len() > f.type_names().len() {
            counts.last().copied().unwrap_or(0)
        } else {
            0
        };
        // Schema.
        let declared = h.schemas().first().map(|s| s.to_string());
        let resolved = match resolved {
            Some(r) => Some(r),
            None => self.resolve_schema(declared.as_deref(), schemas),
        };
        let mut types: Vec<TypeCount> = counts
            .iter()
            .zip(f.type_names())
            .map(|(&n, name)| TypeCount {
                name: name.clone(),
                count: n,
                known: resolved
                    .as_ref()
                    .is_some_and(|(ir, _)| ir.entity_by_name(name).is_some()),
            })
            .filter(|t| t.count > 0)
            .collect();
        types.sort_by(|a, b| b.count.cmp(&a.count).then(a.name.cmp(&b.name)));
        self.report.content = Some(Content {
            instances: f.len() as u64,
            complex_instances: complex,
            data_sections: f.sections.len() as u64,
            anchors: f.anchors.len() as u64,
            references: f.references.len() as u64,
            signatures: f.signatures.len() as u64,
            types,
        });
        let mut diags: Vec<(Diagnostic, &str)> = f
            .diagnostics
            .list
            .iter()
            .map(|d| (d.clone(), "syntax"))
            .collect();
        self.report.diagnostics_total.errors += f.diagnostics.errors;
        self.report.diagnostics_total.warnings += f.diagnostics.warnings;
        let Some((ir, _info)) = resolved else {
            for id in [
                "schema.instances",
                "schema.complex",
                "rules.where",
                "rules.unique",
                "rules.inverse",
                "rules.aggregates",
                "rules.derived",
                "rules.bounds",
                "rules.global",
            ] {
                let mut c = schema_check(id);
                c.status = Status::NotPerformed;
                c.note = "no schema to check against".into();
                self.report.checks.push(c);
            }
            self.finish(&f, diags, transcoded);
            return;
        };
        // Instances against the schema.
        let progress = self.progress_of(Stage::Validate, f.len() as u64);
        let validation = self.timed("validate", |_| validate_with(&f, &ir, progress.as_ref()));
        self.done(Stage::Validate, f.len() as u64);
        let mut c = schema_check("schema.instances");
        match validation {
            Ok(v) => {
                c.checked = v.checked;
                c.unit = "instances".into();
                let unknown: u64 = v.unknown_types.iter().map(|(_, n)| n).sum();
                c.errors = v.diagnostics.errors + unknown;
                c.warnings = v.diagnostics.warnings;
                c.status = status_of(c.errors, c.warnings);
                if unknown > 0 {
                    c.note = format!(
                        "{unknown} instances of types the schema does not define: {}",
                        v.unknown_types
                            .iter()
                            .take(10)
                            .map(|(t, n)| format!("{t} ({n})"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                    for (t, n) in &v.unknown_types {
                        diags.push((
                            Diagnostic {
                                severity: Severity::Error,
                                offset: 0,
                                instance: None,
                                message: format!(
                                    "{n} instances of {t}, which the schema does not define"
                                ),
                            },
                            "schema",
                        ));
                    }
                }
                self.report.diagnostics_total.errors += v.diagnostics.errors + unknown;
                self.report.diagnostics_total.warnings += v.diagnostics.warnings;
                diags.extend(v.diagnostics.list.into_iter().map(|d| (d, "schema")));
            }
            Err(e) => {
                c.status = Status::Failed;
                c.errors = 1;
                c.note = format!("reading failed: {e}");
                self.report.diagnostics_total.errors += 1;
            }
        }
        self.report.checks.push(c);
        let mut cx = schema_check("schema.complex");
        if complex == 0 {
            cx.status = Status::NotApplicable;
            cx.note = "the file has no complex instance".into();
        } else {
            cx.status = Status::Passed;
            cx.checked = complex;
            cx.unit = "complex instances".into();
            cx.note = "checked with the instances (errors are listed there)".into();
        }
        self.report.checks.push(cx);
        // Rules.
        if self.options.rules {
            let progress = self.options.progress.clone().map(|p| {
                ifcforge_eval::RuleProgress::new(move |phase, done, total, detail| {
                    let stage = match phase {
                        ifcforge_eval::RulePhase::Instances => Stage::Rules,
                        ifcforge_eval::RulePhase::ReverseIndex => Stage::ReverseIndex,
                        ifcforge_eval::RulePhase::Unique => Stage::Unique,
                        ifcforge_eval::RulePhase::Global => Stage::Global,
                    };
                    p(stage, done, total, detail)
                })
            });
            let rule_options = RuleOptions {
                max_failures: self.options.max_items,
                memory_budget: budget.map(|b| b / 2),
                progress,
                ..RuleOptions::default()
            };
            let rules = self.timed("rules", |_| check_rules(&f, &ir, &rule_options));
            match rules {
                Ok(rr) => self.rule_checks(&ir, &rr),
                Err(e) => {
                    for id in RULE_CHECKS {
                        let mut c = schema_check(id);
                        c.status = Status::Failed;
                        c.errors = 1;
                        c.note = format!("evaluation stopped: {e}");
                        self.report.checks.push(c);
                    }
                }
            }
        } else {
            for id in RULE_CHECKS {
                let mut c = schema_check(id);
                c.status = Status::NotPerformed;
                c.note = "rule evaluation disabled".into();
                self.report.checks.push(c);
            }
        }
        self.finish(&f, diags, transcoded);
    }

    fn rule_checks(&mut self, ir: &SchemaIr, rr: &ifcforge_eval::RuleReport) {
        // Failures by rule.
        let failures: std::collections::HashMap<(RuleKind, &str, &str), (u64, u64)> = rr
            .failures_by_rule
            .iter()
            .map(|(k, d, r, v, e)| ((*k, d.as_str(), r.as_str()), (*v, *e)))
            .collect();
        let fail_of =
            |k: RuleKind, d: &str, r: &str| failures.get(&(k, d, r)).copied().unwrap_or((0, 0));
        let mut kind_failures = [(0u64, 0u64); RuleKind::COUNT];
        for (k, _, _, v, e) in &rr.failures_by_rule {
            kind_failures[k.index()].0 += v;
            kind_failures[k.index()].1 += e;
        }
        let mut rules = Vec::new();
        let mut push =
            |kind: &str, rk: RuleKind, declared: &str, rule: String, checked: u64, unit: &str| {
                let (v, e) = fail_of(rk, declared, &rule);
                let (status, note) = if checked == 0 && v + e == 0 {
                    (Status::NotApplicable, format!("no {unit} in the file"))
                } else {
                    (status_of(v + e, 0), String::new())
                };
                rules.push(RuleStatus {
                    kind: kind.into(),
                    declared_in: declared.into(),
                    rule,
                    status,
                    checked,
                    violations: v,
                    errors: e,
                    note,
                });
            };
        for ent in &ir.entities {
            let n = rr
                .entity_instances
                .get(ent.id as usize)
                .copied()
                .unwrap_or(0);
            let unit = format!("instances of {}", ent.name);
            for (k, w) in ent.where_rules.iter().enumerate() {
                let label = rule_label(w.label.as_ref().map(|l| l.name.as_str()), k);
                push("WHERE", RuleKind::Where, &ent.name, label, n, &unit);
            }
            for (k, u) in ent.unique.iter().enumerate() {
                let label = rule_label(u.label.as_ref().map(|l| l.name.as_str()), k);
                push("UNIQUE", RuleKind::Unique, &ent.name, label, n, &unit);
            }
            for inv in &ent.inverse {
                push(
                    "INVERSE",
                    RuleKind::Inverse,
                    &ent.name,
                    inv.name.clone(),
                    n,
                    &unit,
                );
            }
            for d in &ent.derived {
                push(
                    "DERIVE",
                    RuleKind::Derived,
                    &ent.name,
                    d.name.clone(),
                    n,
                    &unit,
                );
            }
        }
        for t in &ir.types {
            let n = rr.type_values.get(t.id as usize).copied().unwrap_or(0);
            let unit = format!("values of {}", t.name);
            for (k, w) in t.where_rules.iter().enumerate() {
                let label = rule_label(w.label.as_ref().map(|l| l.name.as_str()), k);
                push("WHERE", RuleKind::Where, &t.name, label, n, &unit);
            }
        }
        for g in &ir.rules {
            for (k, w) in g.where_rules.iter().enumerate() {
                let label = rule_label(w.label.as_ref().map(|l| l.name.as_str()), k);
                push(
                    "RULE",
                    RuleKind::Global,
                    &g.name.name,
                    label,
                    1,
                    "population",
                );
            }
            let (v, e) = fail_of(RuleKind::Global, &g.name.name, "body");
            if v + e > 0 {
                push(
                    "RULE",
                    RuleKind::Global,
                    &g.name.name,
                    "body".into(),
                    1,
                    "population",
                );
            }
        }
        // Checks attached to attributes rather than declared rules.
        for (k, d, r, v, e) in &rr.failures_by_rule {
            let kind = match k {
                RuleKind::Bounds => "SIZE",
                RuleKind::AggregateUnique => "UNIQUE ELEMENTS",
                _ => continue,
            };
            rules.push(RuleStatus {
                kind: kind.into(),
                declared_in: d.clone(),
                rule: r.clone(),
                status: Status::Failed,
                checked: 0,
                violations: *v,
                errors: *e,
                note: String::new(),
            });
        }
        for row in rules.iter_mut().filter(|r| r.kind == "RULE") {
            if let Some((_, why)) = rr.not_evaluated.iter().find(|(n, _)| *n == row.declared_in) {
                row.status = Status::NotPerformed;
                row.checked = 0;
                row.note = why.clone();
            }
        }
        self.report.rules = rules;
        // The checks by kind.
        let schema_has = |k: RuleKind| match k {
            RuleKind::Where => {
                ir.entities.iter().any(|e| !e.where_rules.is_empty())
                    || ir.types.iter().any(|t| !t.where_rules.is_empty())
            }
            RuleKind::Unique => ir.entities.iter().any(|e| !e.unique.is_empty()),
            RuleKind::Inverse => ir.entities.iter().any(|e| !e.inverse.is_empty()),
            RuleKind::Derived => ir.entities.iter().any(|e| !e.derived.is_empty()),
            RuleKind::Global => !ir.rules.is_empty(),
            RuleKind::AggregateUnique | RuleKind::Bounds => true,
        };
        for (id, kind) in [
            ("rules.where", RuleKind::Where),
            ("rules.unique", RuleKind::Unique),
            ("rules.inverse", RuleKind::Inverse),
            ("rules.aggregates", RuleKind::AggregateUnique),
            ("rules.derived", RuleKind::Derived),
            ("rules.bounds", RuleKind::Bounds),
            ("rules.global", RuleKind::Global),
        ] {
            let mut c = schema_check(id);
            let n = rr.by_kind[kind.index()];
            let (v, e) = kind_failures[kind.index()];
            c.checked = n;
            c.unit = "evaluations".into();
            c.errors = v + e;
            if !schema_has(kind) {
                c.status = Status::NotApplicable;
                c.note = "the schema declares none".into();
            } else if kind == RuleKind::Global && !rr.not_evaluated.is_empty() && v + e == 0 {
                c.status = Status::Warnings;
                c.warnings = rr.not_evaluated.len() as u64;
                c.note = format!(
                    "{} global rules not evaluated: their extents do not fit in the memory budget",
                    rr.not_evaluated.len()
                );
            } else if n == 0 && v + e == 0 {
                c.status = Status::NotApplicable;
                c.note = "nothing in the file it applies to".into();
            } else {
                c.status = status_of(v + e, 0);
                if e > 0 {
                    c.note = format!("{v} violated, {e} not evaluable");
                }
            }
            self.report.checks.push(c);
        }
        if kind_failures.iter().all(|&(v, e)| v + e == 0) && rr.unknown > 0 {
            if let Some(c) = self
                .report
                .checks
                .iter_mut()
                .find(|c| c.id == "rules.where")
            {
                c.note = format!("{} evaluations were UNKNOWN (the rule holds)", rr.unknown);
            }
        }
        self.report.rule_failures_total = Counts {
            errors: rr.violations + rr.errors,
            warnings: 0,
        };
        self.report.rule_failures = rr
            .failures
            .iter()
            .map(|x| RuleFailureItem {
                instance: x.id,
                line: x.id.and_then(|n| self.xml_line(n)),
                kind: x.kind.name().into(),
                declared_in: x.declared_in.clone(),
                rule: x.rule.clone(),
                attribute: x.attribute.clone(),
                outcome: match &x.outcome {
                    ifcforge_eval::Outcome::Violated => "violated".into(),
                    ifcforge_eval::Outcome::Error(_) => "not evaluable".into(),
                },
                detail: match &x.outcome {
                    ifcforge_eval::Outcome::Error(e) => e.clone(),
                    ifcforge_eval::Outcome::Violated => x.detail.clone().unwrap_or_default(),
                },
                text: x.to_string(),
            })
            .collect();
    }

    fn finish<S: ByteSource>(
        &mut self,
        f: &StepFile<S>,
        mut diags: Vec<(Diagnostic, &str)>,
        transcoded: bool,
    ) {
        // Lines of the diagnostics listed (in the STEP data; for ifcXML the
        // transcoded data).
        diags.truncate(self.options.max_items);
        let mut offsets: Vec<u64> = diags
            .iter()
            .filter(|(d, _)| d.offset > 0)
            .map(|(d, _)| d.offset)
            .collect();
        // And of the instances of the rule failures listed.
        let failure_offsets: Vec<Option<u64>> = self
            .report
            .rule_failures
            .iter()
            .map(|x| {
                if transcoded {
                    return None;
                }
                let p = f.position(x.instance?)?;
                Some(f.span(p).0)
            })
            .collect();
        offsets.extend(failure_offsets.iter().flatten().filter(|&&o| o > 0));
        offsets.sort_unstable();
        offsets.dedup();
        let lines = if transcoded || offsets.is_empty() {
            Vec::new()
        } else {
            let progress = self.progress_of(Stage::Lines, f.source().len());
            self.timed("lines", |_| {
                input::lines_at(f.source(), &offsets, progress.as_ref()).unwrap_or_default()
            })
        };
        for (d, stage) in &diags {
            let line = if transcoded {
                d.instance.and_then(|n| self.xml_line(n))
            } else {
                offsets
                    .binary_search(&d.offset)
                    .ok()
                    .and_then(|i| lines.get(i).copied())
            };
            self.push_diagnostic(d, stage, line);
        }
        for (x, o) in self.report.rule_failures.iter_mut().zip(&failure_offsets) {
            if let Some(o) = o {
                x.line = offsets
                    .binary_search(o)
                    .ok()
                    .and_then(|i| lines.get(i).copied());
            }
        }
        self.report.memory.index_bytes = self.report.memory.index_bytes.max(f.index_bytes() as u64);
        self.report.memory.spilled_bytes = f.spilled_bytes() + self.spilled;
        let errors = self.report.diagnostics_total.errors + self.report.rule_failures_total.errors;
        // Warnings of checks not already counted as diagnostics (an
        // approximate schema, rules not evaluated within the budget, ...).
        let check_warnings: u64 = self
            .report
            .checks
            .iter()
            .filter(|c| {
                !matches!(
                    c.id.as_str(),
                    "step.syntax" | "schema.instances" | "xml.transcode"
                )
            })
            .map(|c| c.warnings)
            .sum();
        let warnings = self.report.diagnostics_total.warnings + check_warnings;
        let checked = self.report.schema.is_some()
            && self
                .report
                .checks
                .iter()
                .any(|c| c.id == "schema.instances" && c.status != Status::NotPerformed);
        let failed_checks = self
            .report
            .checks
            .iter()
            .filter(|c| c.status == Status::Failed)
            .count() as u64;
        let errors = if errors == 0 { failed_checks } else { errors };
        self.report.result = if !checked {
            Verdict {
                outcome: Outcome::ReadOnly,
                errors,
                warnings,
                summary: format!(
                    "read with {errors} errors and {warnings} warnings; not validated: no schema to check against"
                ),
            }
        } else if errors == 0 {
            Verdict {
                outcome: Outcome::Valid,
                errors,
                warnings,
                summary: if warnings == 0 {
                    "the file conforms to its schema: no error, no warning".into()
                } else {
                    format!("the file conforms to its schema, with {warnings} warnings")
                },
            }
        } else {
            Verdict {
                outcome: Outcome::Invalid,
                errors,
                warnings,
                summary: format!(
                    "{errors} errors ({} while reading and checking instances, {} rule failures) and {warnings} warnings",
                    self.report.diagnostics_total.errors, self.report.rule_failures_total.errors
                ),
            }
        };
    }
}

const RULE_CHECKS: [&str; 7] = [
    "rules.where",
    "rules.unique",
    "rules.inverse",
    "rules.aggregates",
    "rules.derived",
    "rules.bounds",
    "rules.global",
];

fn rule_label(label: Option<&str>, k: usize) -> String {
    label.map_or_else(|| format!("#{}", k + 1), str::to_string)
}

fn status_of(errors: u64, warnings: u64) -> Status {
    if errors > 0 {
        Status::Failed
    } else if warnings > 0 {
        Status::Warnings
    } else {
        Status::Passed
    }
}

fn schema_check(id: &str) -> Check {
    let (name, description) = match id {
        "schema.instances" => (
            "Instances against the schema",
            "Each instance is decoded and checked against the declarations of the schema (ISO 10303-21 clauses 11-12, ISO 10303-11): known, instantiable entity type, number of attributes, '$' only for OPTIONAL attributes, '*' exactly for attributes redeclared as derived, value kinds, enumeration items, SELECT members, aggregate sizes, string and binary widths, references to existing instances of a compatible type.",
        ),
        "schema.complex" => (
            "Complex instances",
            "Complex (multi-leaf) instances list valid partial entities, in alphabetical order, forming a combination allowed by the subtype constraints (ISO 10303-11 Annex B).",
        ),
        "rules.where" => (
            "WHERE rules",
            "The domain rules (WHERE) of every entity and defined type are evaluated on each instance and value they apply to (ISO 10303-11 clause 9.2.2); a rule fails only when it evaluates to FALSE.",
        ),
        "rules.unique" => (
            "UNIQUE rules",
            "The uniqueness rules (UNIQUE) of each entity are checked across all its instances, subtypes included (ISO 10303-11 clause 9.2.3).",
        ),
        "rules.inverse" => (
            "Inverse attribute cardinalities",
            "The number of instances referencing each instance through an inverse attribute is within the declared bounds (ISO 10303-11 clause 9.2.1.3).",
        ),
        "rules.aggregates" => (
            "Unique aggregate elements",
            "SET and '... OF UNIQUE' aggregates hold no two equal elements (ISO 10303-11 clauses 8.2.3-8.2.4), compared by instance and by value.",
        ),
        "rules.derived" => (
            "Derived attribute values",
            "Every derived attribute is evaluated and its value checked against its declared type (type rules, aggregate sizes, widths, unique elements).",
        ),
        "rules.bounds" => (
            "Bounds depending on values",
            "Aggregate bounds and string widths that depend on other attribute values are evaluated and checked.",
        ),
        "rules.global" => (
            "Global rules",
            "The global rules (RULE ... FOR) are evaluated once on the extents of their entities (ISO 10303-11 clause 9.6).",
        ),
        _ => (id, ""),
    };
    check_item(id, name, description)
}
