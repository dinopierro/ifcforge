// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The report of a migration: every change, counted, with whether it
//! loses information; as JSON and as an HTML page.

use std::collections::HashMap;

use serde::Serialize;

/// What happened to an entity, an attribute or a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    /// Instances removed: the target has no counterpart of their entity.
    EntityDropped,
    /// Instances became a supertype that exists in the target.
    EntityGeneralized,
    /// Instances became the fallback entity of one of their supertypes.
    EntityFallback,
    /// Parts of complex instances removed.
    ComplexPartDropped,
    /// Values removed: they do not fit the target type.
    ValueDropped,
    /// References removed: the instance they point to was removed.
    ReferenceRemoved,
    /// References removed: the instance is not of a type allowed there.
    ReferenceNotAllowed,
    /// Attribute values removed: the target entity has no such attribute.
    AttributeDropped,
    /// Enumeration items replaced by USERDEFINED or NOTDEFINED.
    EnumReplaced,
    /// Reals rounded to integers.
    ValueRounded,
    /// Converted by a built-in conversion that approximates or drops part
    /// of the data (see the note).
    Transformed,
    /// Mandatory attributes left without a value (the instance is not
    /// valid in the target).
    MandatoryUnset,
    /// The same entity under a new name.
    EntityRenamed,
    /// References replaced by the elements of an entity that does not
    /// exist in the target.
    EntityInlined,
    /// The same attribute under a new name.
    AttributeRenamed,
    /// The value has another type in the target (converted).
    TypeChanged,
    /// A defined type renamed (typed values).
    TypeRenamed,
    /// An enumeration item renamed.
    EnumMapped,
    /// A string value replaced (by a table rule).
    ValueMapped,
    /// A value converted to another representation (dates).
    ValueConverted,
    /// A derived attribute of the source evaluated and written.
    DerivedEvaluated,
    /// A value given by the migration table to an attribute.
    DefaultApplied,
    /// The original entity name written into an attribute.
    NameRecorded,
    /// Elements wrapped in a new instance.
    Wrapped,
    /// Instances converted to an equivalent representation of the target
    /// schema (see the note).
    EntityConverted,
    /// Instances removed whose data was written into the values that
    /// referenced them (dates, point lists of converted geometry).
    EntityAbsorbed,
    /// Instances created.
    InstanceCreated,
    /// Instances became the more specific entity their type object names
    /// (an IfcFlowSegment typed by an IfcPipeSegmentType, an IfcPipeSegment).
    EntitySpecialized,
    /// Relationships removed because none of the elements they related
    /// could be carried over.
    RelationshipEmptied,
    /// Placements and shapes removed with the product they belonged to.
    EntityOrphaned,
}

impl ChangeKind {
    /// Whether the change loses information.
    pub fn loses(self) -> bool {
        matches!(
            self,
            ChangeKind::EntityDropped
                | ChangeKind::EntityGeneralized
                | ChangeKind::EntityFallback
                | ChangeKind::ComplexPartDropped
                | ChangeKind::ValueDropped
                | ChangeKind::ReferenceRemoved
                | ChangeKind::ReferenceNotAllowed
                | ChangeKind::AttributeDropped
                | ChangeKind::EnumReplaced
                | ChangeKind::ValueRounded
                | ChangeKind::Transformed
                | ChangeKind::RelationshipEmptied
                | ChangeKind::EntityOrphaned
        )
    }

    /// Whether the change leaves the model invalid in the target.
    pub fn invalidates(self) -> bool {
        matches!(self, ChangeKind::MandatoryUnset)
    }

    /// A sentence for the report.
    pub fn describe(self) -> &'static str {
        match self {
            ChangeKind::EntityDropped => {
                "removed: the target schema has no such entity, nor a supertype that can be instantiated"
            }
            ChangeKind::EntityGeneralized => {
                "became its nearest supertype in the target schema: the specific type is lost"
            }
            ChangeKind::EntityFallback => {
                "became the fallback entity of its branch: the specific type is lost"
            }
            ChangeKind::ComplexPartDropped => "part of a complex instance removed",
            ChangeKind::ValueDropped => {
                "value removed: it does not fit the type of the attribute in the target schema"
            }
            ChangeKind::ReferenceRemoved => {
                "reference removed: the referenced instance does not exist in the target"
            }
            ChangeKind::ReferenceNotAllowed => {
                "reference removed: the referenced instance is of a type the target does not allow there"
            }
            ChangeKind::AttributeDropped => {
                "value removed: the attribute does not exist in the target schema"
            }
            ChangeKind::EnumReplaced => "enumeration item not in the target schema, replaced",
            ChangeKind::ValueRounded => "real rounded to an integer",
            ChangeKind::Transformed => "converted by a built-in conversion",
            ChangeKind::MandatoryUnset => {
                "mandatory in the target schema but no value is available: the instance is not valid"
            }
            ChangeKind::EntityRenamed => "same entity, renamed in the target schema",
            ChangeKind::EntityInlined => {
                "removed; references to it now point to the elements of this attribute"
            }
            ChangeKind::AttributeRenamed => "same attribute, renamed in the target schema",
            ChangeKind::TypeChanged => {
                "the attribute has another type in the target schema; the value was converted"
            }
            ChangeKind::TypeRenamed => "same type, renamed in the target schema",
            ChangeKind::EnumMapped => "enumeration item renamed in the target schema",
            ChangeKind::ValueMapped => "value replaced by its counterpart in the target schema",
            ChangeKind::ValueConverted => {
                "value converted to the representation of the target schema"
            }
            ChangeKind::DerivedEvaluated => {
                "derived in the source schema, explicit in the target: the computed value was written"
            }
            ChangeKind::DefaultApplied => {
                "new in the target schema: the value given by the migration table was written"
            }
            ChangeKind::NameRecorded => "the original entity name was kept in this attribute",
            ChangeKind::Wrapped => {
                "elements wrapped in a new instance, as the target schema requires"
            }
            ChangeKind::EntityConverted => {
                "converted to an equivalent representation that the target schema has"
            }
            ChangeKind::EntityAbsorbed => {
                "removed: its data was written into the values that referenced it"
            }
            ChangeKind::InstanceCreated => "instances created by the conversion",
            ChangeKind::EntitySpecialized => {
                "became the more specific entity of the target that its type object names"
            }
            ChangeKind::EntityOrphaned => "removed with the product it belonged to",
            ChangeKind::RelationshipEmptied => {
                "relationship removed: none of the elements it related were carried over"
            }
        }
    }
}

/// One kind of change at one place, counted.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Change {
    pub kind: ChangeKind,
    /// Whether information is lost.
    pub loss: bool,
    /// The entity (source spelling for entity changes, target spelling
    /// for attribute and value changes).
    pub entity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribute: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// How many times (instances or values).
    pub count: u64,
    /// The first instance ids (in the source numbering, which the result
    /// keeps).
    pub examples: Vec<u64>,
    /// The step of the migration (0 for the first).
    pub step: usize,
    pub explanation: String,
}

type Key = (
    ChangeKind,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// Counts changes by kind and place.
#[derive(Debug)]
pub(crate) struct Collector {
    map: HashMap<Key, (u64, Vec<u64>)>,
    examples: usize,
    step: usize,
}

impl Collector {
    pub(crate) fn new(examples: usize, step: usize) -> Self {
        Collector {
            map: HashMap::new(),
            examples,
            step,
        }
    }

    pub(crate) fn add(
        &mut self,
        kind: ChangeKind,
        entity: &str,
        attribute: Option<&str>,
        from: Option<&str>,
        to: Option<&str>,
        id: u64,
    ) {
        let key = (
            kind,
            entity.to_string(),
            attribute.map(str::to_string),
            from.map(str::to_string),
            to.map(str::to_string),
        );
        let e = self.map.entry(key).or_insert((0, Vec::new()));
        e.0 += 1;
        if id != 0 && e.1.len() < self.examples && e.1.last() != Some(&id) {
            e.1.push(id);
        }
    }

    pub(crate) fn into_changes(self) -> Vec<Change> {
        let step = self.step;
        let mut out: Vec<Change> = self
            .map
            .into_iter()
            .map(
                |((kind, entity, attribute, from, to), (count, examples))| Change {
                    kind,
                    loss: kind.loses(),
                    entity,
                    attribute,
                    from,
                    to,
                    count,
                    examples,
                    step,
                    explanation: kind.describe().to_string(),
                },
            )
            .collect();
        out.sort_by(|a, b| {
            (a.kind, std::cmp::Reverse(a.count), &a.entity, &a.attribute).cmp(&(
                b.kind,
                std::cmp::Reverse(b.count),
                &b.entity,
                &b.attribute,
            ))
        });
        out
    }
}

/// One schema to the next.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MigrationStep {
    pub from: String,
    pub to: String,
    /// The migration table used, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    pub instances_read: u64,
    pub instances_written: u64,
    pub instances_created: u64,
    pub instances_dropped: u64,
    #[serde(skip)]
    pub changes: Vec<Change>,
}

/// The overall outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// The same schema, or nothing changed.
    Unchanged,
    /// Changes, none losing information (renames, converted types).
    Lossless,
    /// Some information could not be carried over (see the changes).
    Lossy,
}

/// What the validation of the result found.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResultValidation {
    pub valid: bool,
    pub errors: u64,
    pub warnings: u64,
    pub rules_violated: u64,
    pub rules_not_evaluable: u64,
    /// The first problems.
    pub problems: Vec<String>,
}

/// The report of [`crate::migrate::migrate`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MigrationReport {
    pub source_schema: String,
    pub target_schema: String,
    pub verdict: Verdict,
    /// Changes losing information, counted.
    pub losses: u64,
    /// Changes leaving instances invalid, counted.
    pub invalidating: u64,
    pub steps: Vec<MigrationStep>,
    pub changes: Vec<Change>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub validation: Option<ResultValidation>,
    /// Free details set by the caller (file names, formats, times).
    pub context: Vec<(String, String)>,
}

impl MigrationReport {
    pub(crate) fn new(source: &str) -> Self {
        MigrationReport {
            source_schema: source.to_string(),
            target_schema: source.to_string(),
            verdict: Verdict::Unchanged,
            losses: 0,
            invalidating: 0,
            steps: Vec::new(),
            changes: Vec::new(),
            validation: None,
            context: Vec::new(),
        }
    }

    pub(crate) fn add_step(&mut self, mut step: MigrationStep) {
        self.changes.append(&mut step.changes);
        self.steps.push(step);
    }

    pub(crate) fn finish(&mut self) {
        self.losses = self
            .changes
            .iter()
            .filter(|c| c.loss)
            .map(|c| c.count)
            .sum();
        self.invalidating = self
            .changes
            .iter()
            .filter(|c| c.kind.invalidates())
            .map(|c| c.count)
            .sum();
        let same = self.source_schema.eq_ignore_ascii_case(&self.target_schema);
        self.verdict = if self.losses > 0 {
            Verdict::Lossy
        } else if same
            && self
                .changes
                .iter()
                .all(|c| matches!(c.kind, ChangeKind::InstanceCreated))
        {
            Verdict::Unchanged
        } else {
            Verdict::Lossless
        };
    }

    /// Sets the validation of the result from a [`crate::ModelValidation`].
    pub fn set_validation(&mut self, v: &crate::ModelValidation, max: usize) {
        let d = &v.instances.diagnostics;
        let rules = v.rules.as_ref();
        let mut problems: Vec<String> = d.list.iter().take(max).map(|x| x.to_string()).collect();
        for (t, n) in &v.instances.unknown_types {
            problems.push(format!("{n} instances of {t}, unknown to the schema"));
        }
        if let Some(r) = rules {
            for f in r.failures.iter().take(max.saturating_sub(problems.len())) {
                problems.push(f.to_string());
            }
        }
        self.validation = Some(ResultValidation {
            valid: v.is_valid(),
            errors: d.errors,
            warnings: d.warnings,
            rules_violated: rules.map_or(0, |r| r.violations),
            rules_not_evaluable: rules.map_or(0, |r| r.errors),
            problems,
        });
    }

    /// One line per outcome, for consoles.
    pub fn summary_text(&self) -> String {
        let mut s = format!(
            "migration {} -> {}: {}\n",
            self.source_schema,
            self.target_schema,
            match self.verdict {
                Verdict::Unchanged => "nothing to change",
                Verdict::Lossless => "no information lost",
                Verdict::Lossy => "some information could not be carried over",
            }
        );
        for st in &self.steps {
            s.push_str(&format!(
                "  {} -> {}{}: {} instances read, {} written ({} created), {} removed\n",
                st.from,
                st.to,
                st.table
                    .as_ref()
                    .map_or(String::new(), |t| format!(" (table {t})")),
                st.instances_read,
                st.instances_written,
                st.instances_created,
                st.instances_dropped
            ));
        }
        let lossy: Vec<&Change> = self.changes.iter().filter(|c| c.loss).collect();
        let other = self.changes.iter().filter(|c| !c.loss).count();
        s.push_str(&format!(
            "  {} changes losing information ({} occurrences), {} other changes\n",
            lossy.len(),
            self.losses,
            other
        ));
        for c in lossy.iter().take(15) {
            s.push_str(&format!("    {}\n", c.line()));
        }
        if lossy.len() > 15 {
            s.push_str(&format!(
                "    ... {} more in the report\n",
                lossy.len() - 15
            ));
        }
        if self.invalidating > 0 {
            s.push_str(&format!(
                "  {} mandatory values could not be given\n",
                self.invalidating
            ));
        }
        s
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
    }

    pub fn to_html(&self) -> String {
        html(self)
    }
}

impl Change {
    /// The change on one line.
    pub fn line(&self) -> String {
        let place = match &self.attribute {
            Some(a) => format!("{}.{a}", self.entity),
            None => self.entity.clone(),
        };
        let mut s = format!("{:?} {place}", self.kind);
        match (&self.from, &self.to) {
            (Some(f), Some(t)) => s.push_str(&format!(": {f} -> {t}")),
            (None, Some(t)) => s.push_str(&format!(": -> {t}")),
            (Some(f), None) => s.push_str(&format!(": {f}")),
            _ => {}
        }
        s.push_str(&format!(" ({}x", self.count));
        if !self.examples.is_empty() {
            let ex: Vec<String> = self.examples.iter().map(|i| format!("#{i}")).collect();
            s.push_str(&format!(", e.g. {}", ex.join(" ")));
        }
        s.push(')');
        s
    }
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            _ => o.push(c),
        }
    }
    o
}

fn num(n: u64) -> String {
    let s = n.to_string();
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            o.push(',');
        }
        o.push(c);
    }
    o
}

const STYLE: &str = "body{font:15px/1.5 system-ui,-apple-system,Segoe UI,Roboto,sans-serif;margin:0;color:#1f2328;background:#f6f8fa}main{max-width:1100px;margin:0 auto;padding:24px}h1{font-size:22px;margin:0 0 4px}h2{font-size:17px;margin:28px 0 8px}.sub{color:#59636e;margin:0 0 16px}.verdict{border-radius:8px;padding:14px 16px;margin:16px 0;border:1px solid}.lossy{background:#fff8c5;border-color:#d4a72c}.lossless,.unchanged{background:#dafbe1;border-color:#4ac26b}table{border-collapse:collapse;width:100%;background:#fff;border:1px solid #d1d9e0;border-radius:6px;overflow:hidden}th,td{text-align:left;padding:6px 10px;border-bottom:1px solid #d1d9e0;vertical-align:top}th{background:#f6f8fa;font-weight:600}td.n{text-align:right;white-space:nowrap}code{font:13px ui-monospace,SFMono-Regular,Menlo,monospace}.tag{display:inline-block;padding:0 6px;border-radius:10px;font-size:12px;font-weight:600}.loss{background:#ffebe9;color:#cf222e}.ok{background:#ddf4ff;color:#0969da}.bad{background:#fff1e5;color:#bc4c00}dl{display:grid;grid-template-columns:max-content 1fr;gap:2px 16px;margin:0}dt{color:#59636e}dd{margin:0}.ex{color:#59636e;font-size:13px}@media(max-width:640px){main{padding:12px}td,th{padding:4px 6px}}";

fn html(r: &MigrationReport) -> String {
    let mut o = String::new();
    o.push_str(&format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Migration {} to {}</title><style>{STYLE}</style></head><body><main>",
        esc(&r.source_schema),
        esc(&r.target_schema)
    ));
    o.push_str(&format!(
        "<h1>Migration from {} to {}</h1><p class=\"sub\">ifcforge {}</p>",
        esc(&r.source_schema),
        esc(&r.target_schema),
        env!("CARGO_PKG_VERSION")
    ));
    let (class, text) = match r.verdict {
        Verdict::Unchanged => ("unchanged", "Nothing had to change.".to_string()),
        Verdict::Lossless => (
            "lossless",
            "No information was lost: every change is a rename or a conversion to the representation of the target schema.".to_string(),
        ),
        Verdict::Lossy => (
            "lossy",
            format!(
                "Some information could not be carried over: {} occurrences in {} kinds of change, listed below.",
                num(r.losses),
                r.changes.iter().filter(|c| c.loss).count()
            ),
        ),
    };
    o.push_str(&format!(
        "<div class=\"verdict {class}\"><strong>{}</strong></div>",
        esc(&text)
    ));
    if !r.context.is_empty() {
        o.push_str("<dl>");
        for (k, v) in &r.context {
            o.push_str(&format!("<dt>{}</dt><dd>{}</dd>", esc(k), esc(v)));
        }
        o.push_str("</dl>");
    }
    o.push_str("<h2>Steps</h2><table><tr><th>From</th><th>To</th><th>Table</th><th>Read</th><th>Written</th><th>Created</th><th>Removed</th></tr>");
    for s in &r.steps {
        o.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td></tr>",
            esc(&s.from),
            esc(&s.to),
            esc(s.table.as_deref().unwrap_or("none (schemas only)")),
            num(s.instances_read),
            num(s.instances_written),
            num(s.instances_created),
            num(s.instances_dropped)
        ));
    }
    o.push_str("</table>");
    if let Some(v) = &r.validation {
        o.push_str(&format!(
            "<h2>Validation of the result</h2><p>{}: {} errors, {} warnings, {} rules violated, {} rules not evaluable.</p>",
            if v.valid { "Valid" } else { "Not valid" },
            num(v.errors),
            num(v.warnings),
            num(v.rules_violated),
            num(v.rules_not_evaluable)
        ));
        if !v.problems.is_empty() {
            o.push_str("<ul>");
            for p in &v.problems {
                o.push_str(&format!("<li><code>{}</code></li>", esc(p)));
            }
            o.push_str("</ul>");
        }
    }
    let sections = [
        ("Information lost", 0),
        ("Instances left invalid", 1),
        ("Changes without loss", 2),
    ];
    for (title, which) in sections {
        let list: Vec<&Change> = r
            .changes
            .iter()
            .filter(|c| match which {
                0 => c.loss,
                1 => c.kind.invalidates(),
                _ => !c.loss && !c.kind.invalidates(),
            })
            .collect();
        o.push_str(&format!("<h2>{title} ({})</h2>", list.len()));
        if list.is_empty() {
            o.push_str("<p>None.</p>");
            continue;
        }
        o.push_str("<table><tr><th>Where</th><th>Change</th><th>Count</th><th>Examples</th></tr>");
        for c in list {
            let place = match &c.attribute {
                Some(a) => format!("{}.{a}", c.entity),
                None => c.entity.clone(),
            };
            let mut what = String::new();
            match (&c.from, &c.to) {
                (Some(f), Some(t)) => what.push_str(&format!(
                    "<code>{}</code> → <code>{}</code><br>",
                    esc(f),
                    esc(t)
                )),
                (None, Some(t)) => what.push_str(&format!("→ <code>{}</code><br>", esc(t))),
                (Some(f), None) => what.push_str(&format!("<code>{}</code><br>", esc(f))),
                _ => {}
            }
            let tag = if c.loss {
                "<span class=\"tag loss\">loss</span> "
            } else if c.kind.invalidates() {
                "<span class=\"tag bad\">invalid</span> "
            } else {
                "<span class=\"tag ok\">kept</span> "
            };
            let ex: Vec<String> = c.examples.iter().map(|i| format!("#{i}")).collect();
            o.push_str(&format!(
                "<tr><td><code>{}</code></td><td>{tag}{what}<span class=\"ex\">{}{}</span></td><td class=\"n\">{}</td><td class=\"ex\">{}</td></tr>",
                esc(&place),
                esc(&c.explanation),
                if r.steps.len() > 1 {
                    format!(" (step {})", c.step + 1)
                } else {
                    String::new()
                },
                num(c.count),
                esc(&ex.join(" "))
            ));
        }
        o.push_str("</table>");
    }
    o.push_str("</main></body></html>\n");
    o
}
