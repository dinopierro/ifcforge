// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The report as a self-contained HTML page (no external resources), the
//! same for the console and the web applications.

use std::fmt::Write;

use crate::report::{BsRules, Check, GeometryReport, Outcome, Report, Status};

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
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

fn bytes(n: u64) -> String {
    let b = n as f64;
    if b >= 1073741824.0 {
        format!("{:.2} GiB", b / 1073741824.0)
    } else if b >= 1048576.0 {
        format!("{:.1} MiB", b / 1048576.0)
    } else if b >= 1024.0 {
        format!("{:.1} KiB", b / 1024.0)
    } else {
        format!("{n} B")
    }
}

fn pill(s: Status) -> String {
    let class = match s {
        Status::Passed => "ok",
        Status::Failed => "bad",
        Status::Warnings => "warn",
        Status::NotApplicable => "na",
        Status::NotPerformed => "np",
    };
    format!("<span class=\"pill {class}\">{}</span>", s.label())
}

const STYLE: &str = r#"
:root{--bg:#fbfbfa;--fg:#1d1d1b;--mute:#6b6b66;--line:#e4e3df;--card:#fff;--ok:#1f7a45;--okbg:#e5f3ea;--bad:#b3261e;--badbg:#fbe9e7;--warn:#8a5a00;--warnbg:#fdf1d8;--na:#5c5c58;--nabg:#efefec;--accent:#24508f}
@media (prefers-color-scheme:dark){:root{--bg:#161615;--fg:#ececea;--mute:#a3a39e;--line:#2f2f2c;--card:#1e1e1c;--ok:#6fd096;--okbg:#17301f;--bad:#ff8a80;--badbg:#3a1a17;--warn:#f0c060;--warnbg:#352a12;--na:#b0b0aa;--nabg:#2a2a27;--accent:#8fb3ec}}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--fg);font:14px/1.5 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif}
main{max-width:1180px;margin:0 auto;padding:32px 24px 64px}
h1{font-size:22px;margin:0 0 4px}
h2{font-size:17px;margin:40px 0 12px;padding-bottom:6px;border-bottom:1px solid var(--line)}
h3{font-size:14px;margin:20px 0 8px}
p.sub{color:var(--mute);margin:0 0 20px;word-break:break-all}
.verdict{border-radius:10px;padding:16px 20px;margin:16px 0 24px;border:1px solid var(--line);background:var(--card)}
.verdict b{font-size:18px;letter-spacing:.02em}
.verdict.valid{border-color:var(--ok);background:var(--okbg)} .verdict.valid b{color:var(--ok)}
.verdict.invalid,.verdict.unreadable{border-color:var(--bad);background:var(--badbg)} .verdict.invalid b,.verdict.unreadable b{color:var(--bad)}
.verdict.read_only{border-color:var(--warn);background:var(--warnbg)} .verdict.read_only b{color:var(--warn)}
.cards{display:grid;grid-template-columns:repeat(auto-fit,minmax(170px,1fr));gap:12px}
.card{background:var(--card);border:1px solid var(--line);border-radius:8px;padding:12px 14px}
.card .k{color:var(--mute);font-size:12px} .card .v{font-size:16px;font-weight:600;word-break:break-word}
table{width:100%;border-collapse:collapse;background:var(--card);border:1px solid var(--line);border-radius:8px;overflow:hidden}
th,td{text-align:left;padding:7px 10px;border-bottom:1px solid var(--line);vertical-align:top}
th{font-size:12px;color:var(--mute);font-weight:600;background:var(--bg)}
td.n,th.n{text-align:right;font-variant-numeric:tabular-nums;white-space:nowrap}
tr:last-child td{border-bottom:0}
.desc{color:var(--mute);font-size:12.5px;margin-top:2px}
.pill{display:inline-block;padding:1px 8px;border-radius:999px;font-size:12px;font-weight:600;white-space:nowrap}
.ok{color:var(--ok);background:var(--okbg)} .bad{color:var(--bad);background:var(--badbg)} .warn{color:var(--warn);background:var(--warnbg)} .na{color:var(--na);background:var(--nabg)} .np{color:var(--warn);background:var(--nabg)}
dl{display:grid;grid-template-columns:max-content 1fr;gap:4px 16px;margin:0;background:var(--card);border:1px solid var(--line);border-radius:8px;padding:12px 14px}
dt{color:var(--mute)} dd{margin:0;word-break:break-word}
code{font:12.5px ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}
.tools{display:flex;gap:8px;flex-wrap:wrap;margin:0 0 10px}
.tools input{flex:1;min-width:200px;padding:6px 10px;border:1px solid var(--line);border-radius:6px;background:var(--card);color:var(--fg)}
.tools button{padding:6px 12px;border:1px solid var(--line);border-radius:6px;background:var(--card);color:var(--fg);cursor:pointer}
.tools button[aria-pressed=true]{border-color:var(--accent);color:var(--accent)}
details summary{cursor:pointer;color:var(--accent);margin:8px 0}
.muted{color:var(--mute)}
footer{margin-top:48px;color:var(--mute);font-size:12px}
"#;

const SCRIPT: &str = r#"
function filt(id){const q=document.getElementById(id+'-q').value.toLowerCase();const only=document.getElementById(id+'-f').getAttribute('aria-pressed')==='true';
for(const tr of document.querySelectorAll('#'+id+' tbody tr')){const t=tr.textContent.toLowerCase();const bad=tr.dataset.s==='failed'||tr.dataset.s==='warnings'||tr.dataset.s==='not performed';tr.hidden=!(t.includes(q)&&(!only||bad));}}
function tog(id){const b=document.getElementById(id+'-f');b.setAttribute('aria-pressed',b.getAttribute('aria-pressed')==='true'?'false':'true');filt(id);}
"#;

/// The section of the buildingSMART rules: the problems found, then every
/// rule with its status.
fn buildingsmart(o: &mut String, bs: &BsRules) {
    let applied = bs
        .rules
        .iter()
        .filter(|x| x.status != Status::NotApplicable)
        .count();
    let _ = write!(
        o,
        "<h2>buildingSMART rules ({} errors, {} warnings)</h2><p class=\"muted\">The normative rules of the buildingSMART Validation Service, run natively: {} rules, {} applied to this file. Source: {}.</p>",
        num(bs.totals.errors),
        num(bs.totals.warnings),
        num(bs.rules.len() as u64),
        num(applied as u64),
        esc(&bs.source)
    );
    if !bs.note.is_empty() {
        let _ = write!(o, "<p class=\"muted\">{}</p>", esc(&bs.note));
    }
    if !bs.outcomes.is_empty() {
        let total = bs.totals.errors + bs.totals.warnings;
        if total > bs.outcomes.len() as u64 {
            let _ = write!(
                o,
                "<p class=\"muted\">The first {} problems are listed; the table of rules counts them all.</p>",
                num(bs.outcomes.len() as u64)
            );
        }
        o.push_str("<table><thead><tr><th>Severity</th><th>Rule</th><th class=\"n\">Instance</th><th>Scenario</th><th>Expected</th><th>Observed</th></tr></thead><tbody>");
        for x in &bs.outcomes {
            let _ = write!(
                o,
                "<tr><td>{}</td><td><code>{}</code></td><td class=\"n\">{}</td><td>{}<div class=\"desc\">{}</div></td><td>{}</td><td>{}</td></tr>",
                if x.severity == "error" {
                    pill(Status::Failed).replace(">failed<", ">error<")
                } else {
                    pill(Status::Warnings).replace(">warnings<", ">warning<")
                },
                esc(&x.code),
                x.instance
                    .map_or(String::new(), |i| format!("#{i} {}", esc(&x.entity))),
                esc(&x.scenario),
                esc(&x.step),
                esc(x.expected.as_deref().unwrap_or("")),
                esc(x.observed.as_deref().unwrap_or(""))
            );
        }
        o.push_str("</tbody></table>");
    }
    o.push_str("<div class=\"tools\"><input id=\"bsrules-q\" placeholder=\"Filter rules\" oninput=\"filt('bsrules')\"><button id=\"bsrules-f\" aria-pressed=\"false\" onclick=\"tog('bsrules')\">Only problems</button></div>");
    o.push_str("<table id=\"bsrules\"><thead><tr><th>Status</th><th>Rule</th><th>Name</th><th>Kind</th><th class=\"n\">Errors</th><th class=\"n\">Warnings</th><th>Note</th></tr></thead><tbody>");
    for x in &bs.rules {
        let _ = write!(
            o,
            "<tr data-s=\"{}\"><td>{}</td><td><code>{}</code></td><td>{}</td><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td>{}</td></tr>",
            x.status.label(),
            pill(x.status),
            esc(&x.code),
            esc(&x.name),
            esc(&x.kind),
            num(x.errors),
            num(x.warnings),
            esc(&x.note)
        );
    }
    o.push_str("</tbody></table>");
}

/// The geometry section: totals per kind of finding, then the findings,
/// filterable.
fn geometry(o: &mut String, g: &GeometryReport) {
    let sum = |sev: &str| {
        g.totals
            .iter()
            .filter(|t| t.severity == sev)
            .map(|t| t.count)
            .sum::<u64>()
    };
    let _ = write!(
        o,
        "<h2>Geometry ({} not converted, {} warnings, {} repairs)</h2><p class=\"muted\">The body of every product meshed by the geometry engine. {}.</p>",
        num(sum("error")),
        num(sum("warning")),
        num(sum("repair")),
        esc(&g.note)
    );
    let sev = |s: &str| match s {
        "error" => pill(Status::Failed).replace(">failed<", ">error<"),
        "warning" => pill(Status::Warnings).replace(">warnings<", ">warning<"),
        _ => pill(Status::Passed).replace(">passed<", ">repair<"),
    };
    if !g.totals.is_empty() {
        o.push_str("<table><thead><tr><th>Severity</th><th>Finding</th><th>Description</th><th class=\"n\">Products</th><th class=\"n\">Count</th></tr></thead><tbody>");
        for t in &g.totals {
            let _ = write!(
                o,
                "<tr><td>{}</td><td><code>{}</code></td><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td></tr>",
                sev(&t.severity),
                esc(&t.kind),
                esc(&t.description),
                num(t.products),
                num(t.count)
            );
        }
        o.push_str("</tbody></table>");
    }
    if g.issues.is_empty() {
        return;
    }
    if g.findings > g.issues.len() as u64 {
        let _ = write!(
            o,
            "<p class=\"muted\">The first {} of {} findings are listed; the table above counts them all.</p>",
            num(g.issues.len() as u64),
            num(g.findings)
        );
    }
    o.push_str("<div class=\"tools\"><input id=\"geometry-q\" placeholder=\"Filter findings\" oninput=\"filt('geometry')\"><button id=\"geometry-f\" aria-pressed=\"false\" onclick=\"tog('geometry')\">Only problems</button></div>");
    o.push_str("<table id=\"geometry\"><thead><tr><th>Severity</th><th>Product</th><th>Finding</th><th class=\"n\">Item</th><th class=\"n\">Count</th><th>Detail</th></tr></thead><tbody>");
    for x in &g.issues {
        let state = match x.severity.as_str() {
            "error" => "failed",
            "warning" => "warnings",
            _ => "passed",
        };
        let _ = write!(
            o,
            "<tr data-s=\"{}\"><td>{}</td><td>#{} {}<div class=\"desc\">{} {}</div></td><td><code>{}</code></td><td class=\"n\">{}</td><td class=\"n\">{}</td><td>{}</td></tr>",
            state,
            sev(&x.severity),
            x.product,
            esc(&x.entity),
            esc(&x.global_id),
            esc(&x.name),
            esc(&x.kind),
            x.instance.map_or(String::new(), |i| format!("#{i}")),
            num(x.count),
            esc(&x.detail)
        );
    }
    o.push_str("</tbody></table>");
}

fn row_check(o: &mut String, c: &Check) {
    let _ = write!(
        o,
        "<tr data-s=\"{}\"><td>{}</td><td><b>{}</b><div class=\"desc\">{}</div></td><td class=\"n\">{} <span class=\"muted\">{}</span></td><td class=\"n\">{}</td><td class=\"n\">{}</td><td>{}</td></tr>",
        c.status.label(),
        pill(c.status),
        esc(&c.name),
        esc(&c.description),
        num(c.checked),
        esc(&c.unit),
        num(c.errors),
        num(c.warnings),
        esc(&c.note)
    );
}

fn dl(o: &mut String, items: &[(&str, String)]) {
    o.push_str("<dl>");
    for (k, v) in items {
        if !v.is_empty() {
            let _ = write!(o, "<dt>{}</dt><dd>{}</dd>", esc(k), esc(v));
        }
    }
    o.push_str("</dl>");
}

/// The report as a complete HTML document.
pub fn to_html(r: &Report) -> String {
    let mut o = String::with_capacity(64 * 1024);
    let title = format!("ifcforge report - {}", r.input.name);
    let _ = write!(
        o,
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>{STYLE}</style><script>{SCRIPT}</script></head><body><main>",
        esc(&title)
    );
    let _ = write!(
        o,
        "<h1>Reading and validation report</h1><p class=\"sub\">{} &middot; {}</p>",
        esc(&r.input.name),
        esc(&r.input.format)
    );
    let (word, class) = match r.result.outcome {
        Outcome::Valid => ("VALID", "valid"),
        Outcome::Invalid => ("INVALID", "invalid"),
        Outcome::ReadOnly => ("READ, NOT VALIDATED", "read_only"),
        Outcome::Unreadable => ("UNREADABLE", "unreadable"),
    };
    let _ = write!(
        o,
        "<div class=\"verdict {class}\"><b>{word}</b><div>{}</div></div>",
        esc(&r.result.summary)
    );
    if let Some(c) = &r.input.converted {
        let _ = write!(
            o,
            "<p class=\"sub\"><b>Converted to be checked:</b> {}</p>",
            esc(c)
        );
    }
    // Summary cards.
    let total_ms: f64 = r.timings.iter().map(|t| t.ms).sum();
    let mut cards: Vec<(&str, String)> = vec![
        ("File size", bytes(r.input.size)),
        ("Format", r.input.format.clone()),
    ];
    if let Some(s) = &r.schema {
        cards.push(("Schema", format!("{} ({})", s.id, s.matching)));
    }
    if let Some(c) = &r.content {
        cards.push(("Instances", num(c.instances)));
        cards.push(("Entity types", num(c.types.len() as u64)));
    }
    cards.push(("Errors", num(r.result.errors)));
    cards.push(("Warnings", num(r.result.warnings)));
    cards.push(("Time", format!("{:.2} s", total_ms / 1000.0)));
    o.push_str("<div class=\"cards\">");
    for (k, v) in cards {
        let _ = write!(
            o,
            "<div class=\"card\"><div class=\"k\">{}</div><div class=\"v\">{}</div></div>",
            esc(k),
            esc(&v)
        );
    }
    o.push_str("</div>");
    // Checks.
    o.push_str("<h2>Checks</h2><p class=\"muted\">Every check, in the order performed: what it verifies, what it covered, and its outcome. A check that does not concern this file is marked not applicable, with the reason.</p>");
    o.push_str("<table><thead><tr><th>Status</th><th>Check</th><th class=\"n\">Checked</th><th class=\"n\">Errors</th><th class=\"n\">Warnings</th><th>Note</th></tr></thead><tbody>");
    for c in &r.checks {
        row_check(&mut o, c);
    }
    o.push_str("</tbody></table>");
    // Diagnostics.
    if !r.diagnostics.is_empty() {
        let _ = write!(
            o,
            "<h2>Problems found while reading ({} errors, {} warnings)</h2>",
            num(r.diagnostics_total.errors),
            num(r.diagnostics_total.warnings)
        );
        let shown = r.diagnostics.len() as u64;
        let total = r.diagnostics_total.errors + r.diagnostics_total.warnings;
        if total > shown {
            let _ = write!(
                o,
                "<p class=\"muted\">The first {} are listed.</p>",
                num(shown)
            );
        }
        o.push_str("<table><thead><tr><th>Severity</th><th>Step</th><th class=\"n\">Line</th><th class=\"n\">Instance</th><th>Message</th></tr></thead><tbody>");
        for d in &r.diagnostics {
            let _ = write!(
                o,
                "<tr><td>{}</td><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td>{}</td></tr>",
                if d.severity == "error" {
                    pill(Status::Failed)
                } else {
                    pill(Status::Warnings)
                },
                esc(&d.stage),
                d.line.map_or(String::new(), num),
                d.instance.map_or(String::new(), |i| format!("#{i}")),
                esc(&d.message)
            );
        }
        o.push_str("</tbody></table>");
    }
    if !r.rule_failures.is_empty() {
        let _ = write!(
            o,
            "<h2>Rule failures ({})</h2>",
            num(r.rule_failures_total.errors)
        );
        if r.rule_failures_total.errors > r.rule_failures.len() as u64 {
            let _ = write!(
                o,
                "<p class=\"muted\">The first {} are listed; the table of rules below counts them all.</p>",
                num(r.rule_failures.len() as u64)
            );
        }
        if r.xml.is_some() {
            o.push_str("<p class=\"muted\">Instance numbers refer to the equivalent STEP data, in document order; the line is where the instance starts in the ifcXML document.</p>");
        }
        o.push_str("<table><thead><tr><th class=\"n\">Line</th><th class=\"n\">Instance</th><th>Kind</th><th>Rule</th><th>Outcome</th><th>Detail</th></tr></thead><tbody>");
        for f in &r.rule_failures {
            let rule = match &f.attribute {
                Some(a) => format!("{}.{} (attribute {a})", f.declared_in, f.rule),
                None => format!("{}.{}", f.declared_in, f.rule),
            };
            let _ = write!(
                o,
                "<tr><td class=\"n\">{}</td><td class=\"n\">{}</td><td>{}</td><td><code>{}</code></td><td>{}</td><td>{}</td></tr>",
                f.line.map_or(String::new(), num),
                f.instance.map_or(String::new(), |i| format!("#{i}")),
                esc(&f.kind),
                esc(&rule),
                if f.outcome == "violated" {
                    pill(Status::Failed)
                } else {
                    pill(Status::Warnings)
                }
                .replace(">failed<", ">violated<")
                .replace(">warnings<", ">not evaluable<"),
                esc(&f.detail)
            );
        }
        o.push_str("</tbody></table>");
    }
    if let Some(bs) = &r.buildingsmart {
        buildingsmart(&mut o, bs);
    }
    if let Some(g) = &r.geometry {
        geometry(&mut o, g);
    }
    // What was read.
    o.push_str("<h2>What was read</h2>");
    o.push_str("<h3>Input</h3>");
    dl(
        &mut o,
        &[
            ("Name", r.input.name.clone()),
            (
                "Size",
                format!("{} ({} bytes)", bytes(r.input.size), num(r.input.size)),
            ),
            ("Format", r.input.format.clone()),
            ("Converted", r.input.converted.clone().unwrap_or_default()),
            (
                "STEP data read",
                if r.input.step_bytes > 0 {
                    bytes(r.input.step_bytes)
                } else {
                    String::new()
                },
            ),
        ],
    );
    if let Some(c) = &r.container {
        o.push_str("<h3>ZIP container</h3><table><thead><tr><th>Entry</th><th>Method</th><th class=\"n\">Compressed</th><th class=\"n\">Size</th><th>CRC-32</th><th>Read</th></tr></thead><tbody>");
        for e in &c.entries {
            let chosen = c.chosen.as_deref() == Some(e.name.as_str());
            let _ = write!(
                o,
                "<tr><td><code>{}</code></td><td>{}{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td><code>{}</code></td><td>{}</td></tr>",
                esc(&e.name),
                esc(&e.method),
                if e.encrypted { " (encrypted)" } else { "" },
                bytes(e.compressed_size),
                bytes(e.size),
                esc(&e.crc32),
                if chosen {
                    match c.integrity {
                        Some(true) => {
                            pill(Status::Passed).replace(">passed<", ">read, CRC verified<")
                        }
                        Some(false) => pill(Status::Failed).replace(">failed<", ">damaged<"),
                        None => "chosen".into(),
                    }
                } else {
                    String::new()
                }
            );
        }
        o.push_str("</tbody></table>");
    }
    if let Some(x) = &r.xml {
        o.push_str("<h3>ifcXML document</h3>");
        let mut items: Vec<(&str, String)> = vec![
            ("Root element", x.root.clone()),
            ("Namespace", x.namespace.clone()),
            ("Elements", num(x.elements)),
            ("Entity instances", num(x.instances)),
        ];
        for (k, v) in &x.header {
            items.push((k.as_str(), v.clone()));
        }
        dl(&mut o, &items);
    }
    if let Some(h) = &r.header {
        o.push_str("<h3>Header (ISO 10303-21)</h3>");
        dl(
            &mut o,
            &[
                ("FILE_SCHEMA", h.file_schema.join(", ")),
                (
                    "Edition",
                    h.edition.map_or(String::new(), |e| e.to_string()),
                ),
                (
                    "Implementation level",
                    h.implementation_level.clone().unwrap_or_default(),
                ),
                ("Description", h.description.join(" | ")),
                ("Name", h.name.clone().unwrap_or_default()),
                ("Time stamp", h.time_stamp.clone().unwrap_or_default()),
                ("Author", h.author.join(", ")),
                ("Organization", h.organization.join(", ")),
                (
                    "Preprocessor",
                    h.preprocessor_version.clone().unwrap_or_default(),
                ),
                (
                    "Originating system",
                    h.originating_system.clone().unwrap_or_default(),
                ),
                ("Authorization", h.authorization.clone().unwrap_or_default()),
            ],
        );
    }
    if let Some(s) = &r.schema {
        o.push_str("<h3>Schema</h3>");
        dl(
            &mut o,
            &[
                (
                    "Declared by the file",
                    s.declared.clone().unwrap_or_default(),
                ),
                ("Schema used", s.id.clone()),
                ("Release", s.release.clone()),
                ("Status", s.status.clone()),
                ("Match", s.matching.clone()),
                ("EXPRESS source", s.source.clone()),
                ("SHA-256", s.sha256.clone()),
                ("Entities", num(s.entities)),
                ("Defined types", num(s.types)),
                ("Functions", num(s.functions)),
                ("Global rules", num(s.global_rules)),
                ("Compilation warnings", num(s.compile_warnings)),
            ],
        );
    }
    if let Some(c) = &r.content {
        o.push_str("<h3>Content</h3>");
        dl(
            &mut o,
            &[
                ("Instances", num(c.instances)),
                ("Complex instances", num(c.complex_instances)),
                ("DATA sections", num(c.data_sections)),
                ("ANCHOR entries", num(c.anchors)),
                ("REFERENCE entries", num(c.references)),
                ("SIGNATURE sections", num(c.signatures)),
            ],
        );
        let _ = write!(
            o,
            "<details><summary>Instances by type ({} types)</summary><table><thead><tr><th>Type</th><th class=\"n\">Instances</th><th>In the schema</th></tr></thead><tbody>",
            c.types.len()
        );
        for t in &c.types {
            let _ = write!(
                o,
                "<tr><td><code>{}</code></td><td class=\"n\">{}</td><td>{}</td></tr>",
                esc(&t.name),
                num(t.count),
                if t.known || r.schema.is_none() {
                    ""
                } else {
                    "<span class=\"pill bad\">unknown</span>"
                }
            );
        }
        o.push_str("</tbody></table></details>");
    }
    // Rules.
    if !r.rules.is_empty() {
        let applied = r
            .rules
            .iter()
            .filter(|x| x.status != Status::NotApplicable)
            .count();
        let _ = write!(
            o,
            "<h2>Rules of the schema ({} rules, {} applied to this file)</h2><p class=\"muted\">Every rule declared by the schema: the instances or values it was checked on and its failures, or why it does not apply.</p>",
            num(r.rules.len() as u64),
            num(applied as u64)
        );
        o.push_str("<div class=\"tools\"><input id=\"rules-q\" placeholder=\"Filter rules\" oninput=\"filt('rules')\"><button id=\"rules-f\" aria-pressed=\"false\" onclick=\"tog('rules')\">Only problems</button></div>");
        o.push_str("<table id=\"rules\"><thead><tr><th>Status</th><th>Kind</th><th>Declared in</th><th>Rule</th><th class=\"n\">Checked on</th><th class=\"n\">Violated</th><th class=\"n\">Not evaluable</th><th>Note</th></tr></thead><tbody>");
        for x in &r.rules {
            let _ = write!(
                o,
                "<tr data-s=\"{}\"><td>{}</td><td>{}</td><td><code>{}</code></td><td><code>{}</code></td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td>{}</td></tr>",
                x.status.label(),
                pill(x.status),
                esc(&x.kind),
                esc(&x.declared_in),
                esc(&x.rule),
                num(x.checked),
                num(x.violations),
                num(x.errors),
                esc(&x.note)
            );
        }
        o.push_str("</tbody></table>");
    }
    // Run.
    o.push_str(
        "<h2>Run</h2><table><thead><tr><th>Step</th><th class=\"n\">Time</th></tr></thead><tbody>",
    );
    for t in &r.timings {
        let _ = write!(
            o,
            "<tr><td>{}</td><td class=\"n\">{:.1} ms</td></tr>",
            esc(&t.stage),
            t.ms
        );
    }
    o.push_str("</tbody></table><h3>Memory and options</h3>");
    dl(
        &mut o,
        &[
            (
                "Memory budget",
                r.memory.budget.map_or("none".into(), bytes),
            ),
            ("Index in memory", bytes(r.memory.index_bytes)),
            ("Spilled to storage", bytes(r.memory.spilled_bytes)),
            ("Strict mode", r.options.strict.to_string()),
            ("Rules evaluated", r.options.rules.to_string()),
            ("Items listed at most", num(r.options.max_items as u64)),
            (
                "Schema override",
                r.options.schema_override.clone().unwrap_or_default(),
            ),
        ],
    );
    let _ = write!(
        o,
        "<footer>{} {} &middot; {} &middot; started {} &middot; report format {}</footer></main></body></html>",
        esc(&r.tool.name),
        esc(&r.tool.version),
        esc(&r.tool.platform),
        esc(&r.tool.started_at),
        r.report_format
    );
    o
}
