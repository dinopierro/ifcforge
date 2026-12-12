// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! `ifcforge convert`: reads a file in any format and writes it in another
//! (STEP, ifcXML, ifcZIP), within a memory budget, showing the progress.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Instant;

use ifcforge_check::Stage;
use ifcforge_model::migrate::MigrateOptions;
use ifcforge_model::xml::{XmlEncoding, write_ifcxml_with};
use ifcforge_model::zipped::{Inner, write_ifczip};
use ifcforge_model::{Model, OpenOptions, SchemaLibrary};
use ifcforge_step::FileSource;

use crate::Failure;
use crate::check::{cache_dir, provide};
use crate::live::Live;

pub(crate) const USAGE: &str = "\
    ifcforge convert <IN> <OUT> [--format step|ifcxml|ifcxml-2x3|ifczip|ifczip-xml]
        [--schema VERSION] [--no-tables] [--report DIR] [--no-report]
        [--memory MiB] [--strict] [--validate] [--schemas DIR] [--offline] [--quiet]
        Read IN in any format (STEP, ifcXML, ifcZIP) and write it to OUT in
        the format given by --format or by the extension of OUT (.ifc .stp
        .step: STEP; .ifcXML .xml: ifcXML; .ifcZIP .zip: ifcZIP holding
        STEP), showing the progress. ifcXML uses the encoding of the schema
        (IFC2x3 or IFC4); ifcxml-2x3 forces the IFC2x3 one. --validate also
        checks the instances and the rules before writing (written anyway).
        --schema migrates the model to another IFC version (IFC2X3, IFC4,
        IFC4X3, IFC2X2, IFC4X4 or any registry id, from IFC 1.5.1 to the
        IFC4.4 previews): every instance is converted using the
        two schemas and the built-in migration tables between generations
        (--no-tables: the schemas only), and a report of every change,
        saying what was lost, is written to <OUT name>.migration.html and
        .json in DIR (default: next to OUT).
        The schema is found as for `check`. --memory bounds the memory of
        the structures that grow with the file. Exit status: 0 written (and
        valid with --validate), 1 written but invalid, 2 not written, 3
        usage error.
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Step,
    Xml(Option<XmlEncoding>),
    Zip(Inner),
}

struct Args {
    input: String,
    output: PathBuf,
    format: Option<Format>,
    memory: Option<usize>,
    strict: bool,
    validate: bool,
    schemas: Option<PathBuf>,
    offline: bool,
    quiet: bool,
    target: Option<String>,
    tables: bool,
    report: Option<PathBuf>,
    no_report: bool,
}

fn format_named(name: &str) -> Option<Format> {
    Some(match name.to_ascii_lowercase().as_str() {
        "step" | "ifc" | "p21" => Format::Step,
        "ifcxml" | "xml" => Format::Xml(None),
        "ifcxml-2x3" => Format::Xml(Some(XmlEncoding::Ifc2x3)),
        "ifcxml-4" => Format::Xml(Some(XmlEncoding::Ifc4)),
        "ifczip" | "zip" => Format::Zip(Inner::Step),
        "ifczip-xml" => Format::Zip(Inner::Xml),
        _ => return None,
    })
}

pub(crate) fn format_of(path: &Path) -> Option<Format> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "ifc" | "stp" | "step" | "p21" => Some(Format::Step),
        "ifcxml" | "xml" => Some(Format::Xml(None)),
        "ifczip" | "zip" => Some(Format::Zip(Inner::Step)),
        _ => None,
    }
}

fn args(raw: &[&str]) -> Result<Args, Failure> {
    let mut a = Args {
        input: String::new(),
        output: PathBuf::new(),
        format: None,
        memory: None,
        strict: false,
        validate: false,
        schemas: None,
        offline: false,
        quiet: false,
        target: None,
        tables: true,
        report: None,
        no_report: false,
    };
    let mut files = Vec::new();
    let mut it = raw.iter();
    while let Some(&x) = it.next() {
        let mut value = || it.next().copied().ok_or(Failure::Usage);
        match x {
            "--format" => a.format = Some(format_named(value()?).ok_or(Failure::Usage)?),
            "--memory" => {
                let mib: usize = value()?.parse().map_err(|_| Failure::Usage)?;
                a.memory = Some(mib.saturating_mul(1 << 20));
            }
            "--strict" => a.strict = true,
            "--validate" => a.validate = true,
            "--schemas" => a.schemas = Some(PathBuf::from(value()?)),
            "--offline" => a.offline = true,
            "--quiet" | "-q" => a.quiet = true,
            "--schema" => a.target = Some(value()?.to_string()),
            "--no-tables" => a.tables = false,
            "--report" => a.report = Some(PathBuf::from(value()?)),
            "--no-report" => a.no_report = true,
            _ if x.starts_with('-') => return Err(Failure::Usage),
            _ => files.push(x),
        }
    }
    let [input, output] = files.as_slice() else {
        return Err(Failure::Usage);
    };
    a.input = input.to_string();
    a.output = PathBuf::from(output);
    Ok(a)
}

pub(crate) fn run(raw: &[&str]) -> Result<ExitCode, Failure> {
    let a = args(raw)?;
    let format = match a.format.or_else(|| format_of(&a.output)) {
        Some(f) => f,
        None => {
            return Err(Failure::Message(format!(
                "{}: give --format, or an extension (.ifc, .ifcXML, .ifcZIP)",
                a.output.display()
            )));
        }
    };
    let same = match (
        std::fs::canonicalize(&a.input),
        std::fs::canonicalize(&a.output),
    ) {
        (Ok(i), Ok(o)) => i == o,
        _ => false,
    };
    if same {
        return Err(Failure::Message(
            "the output would overwrite the input while it is read".into(),
        ));
    }
    let t0 = Instant::now();
    let tty = std::io::stderr().is_terminal();
    let live = Rc::new(Live::start(tty, !a.quiet));
    let source = FileSource::open(&a.input).map_err(|e| format!("{}: {e}", a.input))?;
    let progress: Option<ifcforge_check::ProgressFn> = (!a.quiet).then(|| {
        let live = Rc::clone(&live);
        Rc::new(move |stage: Stage, done: u64, total: u64, detail: &str| {
            live.set(
                stage.name(),
                stage.unit(),
                done,
                total,
                detail,
                stage == Stage::ReverseIndex,
            );
        }) as ifcforge_check::ProgressFn
    });
    let dir = a.schemas.clone().unwrap_or_else(cache_dir);
    let mut lib = SchemaLibrary::empty();
    let mut resolve = |declared: Option<&str>| {
        let declared = declared.ok_or("the file declares no schema")?;
        let entry = SchemaLibrary::entry_for(declared).map_err(|e| e.to_string())?;
        let text = provide(&dir, a.offline, entry, &live)?;
        live.set("compiling the schema", "", 0, 0, entry.id, false);
        lib.add_text(entry.id, text.text)
            .map_err(|e| e.to_string())?;
        lib.for_file_schema(declared).map_err(|e| e.to_string())
    };
    let options = OpenOptions {
        strict: a.strict,
        memory_budget: a.memory,
        progress: progress.clone(),
        read_only: true,
        ..OpenOptions::default()
    };
    let model = Model::open_with(Box::new(source), options.clone(), &mut resolve).map_err(|e| {
        live.finish();
        Failure::Message(format!("{}: {e}", a.input))
    })?;
    let source_format = model.format().to_string();
    let source_count = model.len();
    // Migration to another schema.
    let mut migration = None;
    let model = match &a.target {
        None => model,
        Some(t) => {
            let entry = ifcforge_model::migrate::target_entry(t).ok_or_else(|| {
                Failure::Message(format!(
                    "'{t}' is not a known IFC schema (see `ifcforge schema list`)"
                ))
            })?;
            let mut provider =
                |id: &str| -> Result<Rc<ifcforge_model::SchemaIr>, ifcforge_model::ModelError> {
                    let entry = ifcforge_schema::registry::by_id(id).ok_or_else(|| {
                        ifcforge_model::ModelError::Schema(format!("unknown schema {id}"))
                    })?;
                    let text = provide(&dir, a.offline, entry, &live)
                        .map_err(ifcforge_model::ModelError::Schema)?;
                    live.set("compiling the schema", "", 0, 0, entry.id, false);
                    lib.add_text(entry.id, text.text)?;
                    lib.by_id(entry.id)
                };
            let live_m = Rc::clone(&live);
            let mut mo = MigrateOptions::new();
            mo.tables = a.tables;
            mo.open = OpenOptions {
                memory_budget: a.memory,
                progress: progress.clone(),
                ..OpenOptions::default()
            };
            if !a.quiet {
                mo.progress = Some(Rc::new(move |stage: &str, done, total, detail: &str| {
                    live_m.set(stage, "instances", done, total, detail, false);
                }));
            }
            let (migrated, report) =
                ifcforge_model::migrate::migrate(&model, entry.id, &mut provider, &mo).map_err(
                    |e| {
                        live.finish();
                        Failure::Message(format!("migrating to {}: {e}", entry.id))
                    },
                )?;
            migration = Some(report);
            migrated
        }
    };
    let mut valid = true;
    let mut summary = Vec::new();
    if a.validate {
        let v = model
            .validate_with(true, progress.clone())
            .map_err(|e| format!("validating: {e}"))?;
        valid = v.is_valid();
        if let Some(r) = migration.as_mut() {
            r.set_validation(&v, 20);
        }
        let d = &v.instances.diagnostics;
        let rules = v.rules.as_ref();
        summary.push(format!(
            "validation {}: {} errors, {} warnings in the instances, {} rules violated, {} not evaluable",
            if valid { "passed" } else { "failed" },
            d.errors,
            d.warnings,
            rules.map_or(0, |r| r.violations),
            rules.map_or(0, |r| r.errors),
        ));
        for x in d.list.iter().take(10) {
            summary.push(format!("  {x}"));
        }
        for f in rules.iter().flat_map(|r| r.failures.iter()).take(10) {
            summary.push(format!("  rule: {f}"));
        }
    }
    let live_w = Rc::clone(&live);
    if !a.quiet {
        model.set_write_progress(Some(Rc::new(move |done, total| {
            live_w.set("writing", "instances", done, total, "", false);
        })));
    }
    let written = write_model(&model, &a.output, format);
    model.set_write_progress(None);
    live.finish();
    if let Err(e) = written {
        return Err(Failure::Message(format!(
            "writing {}: {e}",
            a.output.display()
        )));
    }
    let mut report_paths = None;
    if let Some(r) = migration.as_mut() {
        r.context = vec![
            (
                "Input".into(),
                format!("{} ({source_format}, {source_count} instances)", a.input),
            ),
            (
                "Output".into(),
                format!("{} ({} instances)", a.output.display(), model.len()),
            ),
            ("Date".into(), crate::check::now_iso()),
        ];
        if !a.no_report {
            let stem = a
                .output
                .file_name()
                .map_or("model".into(), |n| n.to_string_lossy().into_owned());
            let dir = a.report.clone().unwrap_or_else(|| {
                a.output
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
            });
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let json = dir.join(format!("{stem}.migration.json"));
            let html = dir.join(format!("{stem}.migration.html"));
            std::fs::write(&json, r.to_json()).map_err(|e| format!("{}: {e}", json.display()))?;
            std::fs::write(&html, r.to_html()).map_err(|e| format!("{}: {e}", html.display()))?;
            report_paths = Some((json, html));
        }
    }
    if !a.quiet {
        let (reading, transcoding) = model.reading_diagnostics();
        println!("read      {} ({source_format})", a.input);
        if let Some(r) = &migration {
            print!("{}", r.summary_text());
        }
        println!("schema    {}", model.schema().name);
        println!("instances {}", model.len());
        let issues = reading.map_or(0, |d| d.errors + d.warnings)
            + transcoding.map_or(0, |d| d.errors + d.warnings);
        if issues > 0 {
            println!("reading   {issues} problems reported (run `ifcforge check` for the list)");
        }
        for l in &summary {
            println!("{l}");
        }
        let size = std::fs::metadata(&a.output).map_or(0, |m| m.len());
        println!(
            "written   {} ({})",
            a.output.display(),
            crate::live::human(size)
        );
        if let Some((j, h)) = &report_paths {
            println!("report    {} and {}", j.display(), h.display());
        }
        println!("time      {:.2} s", t0.elapsed().as_secs_f64());
    }
    Ok(ExitCode::from(if valid { 0 } else { 1 }))
}

/// Writes `model` to `output` in `format`, through a `.part` file renamed
/// when complete.
pub(crate) fn write_model(model: &Model, output: &Path, format: Format) -> std::io::Result<()> {
    let part = {
        let mut name = output.as_os_str().to_owned();
        name.push(".part");
        PathBuf::from(name)
    };
    let written = (|| -> std::io::Result<()> {
        let file = std::fs::File::create(&part)?;
        let out = std::io::BufWriter::with_capacity(1 << 16, file);
        let mut out = match format {
            Format::Step => model.write_step(out)?,
            Format::Xml(enc) => {
                let enc = enc.unwrap_or_else(|| XmlEncoding::for_schema(&model.schema().name));
                write_ifcxml_with(model, out, enc)?
            }
            Format::Zip(inner) => {
                let stem = output
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("model");
                let entry = match inner {
                    Inner::Step => format!("{stem}.ifc"),
                    Inner::Xml => format!("{stem}.ifcXML"),
                };
                write_ifczip(model, out, &entry, inner)?
            }
        };
        out.flush()?;
        out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&part, output)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    written
}
