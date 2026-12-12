// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! `ifcforge convert`: reads a file in any format and writes it in another
//! (STEP, ifcXML, ifcZIP, IFCX), within a memory budget, showing the
//! progress.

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
    ifcforge convert <IN> <OUT> [--format step|ifcxml|ifcxml-2x3|ifczip|ifczip-xml|ifcx]
        [--schema VERSION] [--no-tables] [--report DIR] [--no-report]
        [--memory MiB] [--strict] [--validate] [--schemas DIR] [--offline] [--quiet]
        [--layer FILE.ifcx]...
        Read IN in any format (STEP, ifcXML, ifcZIP, IFCX) and write it to OUT in
        the format given by --format or by the extension of OUT (.ifc .stp
        .step: STEP; .ifcXML .xml: ifcXML; .ifcZIP .zip: ifcZIP holding
        STEP; .ifcx: IFC5, the JSON format of the IFC5 development), showing
        the progress. ifcXML uses the encoding of the schema (IFC2x3 or
        IFC4); ifcxml-2x3 forces the IFC2x3 one. IFCX follows IFC4.3: models
        of earlier versions are migrated to IFC4.3 first (with the report);
        geometry becomes meshes, openings cut. An IFCX input is read into
        an IFC4.3 model: its objects, structure, placements, meshes,
        colours, properties, materials and classifications; --layer adds
        IFCX layers over it, in order, a later one winning. --validate also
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
    /// IFC5 (IFCX).
    Ifcx,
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
    layers: Vec<String>,
}

fn format_named(name: &str) -> Option<Format> {
    Some(match name.to_ascii_lowercase().as_str() {
        "step" | "ifc" | "p21" => Format::Step,
        "ifcxml" | "xml" => Format::Xml(None),
        "ifcxml-2x3" => Format::Xml(Some(XmlEncoding::Ifc2x3)),
        "ifcxml-4" => Format::Xml(Some(XmlEncoding::Ifc4)),
        "ifczip" | "zip" => Format::Zip(Inner::Step),
        "ifczip-xml" => Format::Zip(Inner::Xml),
        "ifcx" | "ifc5" => Format::Ifcx,
        _ => return None,
    })
}

pub(crate) fn format_of(path: &Path) -> Option<Format> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "ifc" | "stp" | "step" | "p21" => Some(Format::Step),
        "ifcxml" | "xml" => Some(Format::Xml(None)),
        "ifczip" | "zip" => Some(Format::Zip(Inner::Step)),
        "ifcx" => Some(Format::Ifcx),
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
        layers: Vec::new(),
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
            "--layer" => a.layers.push(value()?.to_string()),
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
                "{}: give --format, or an extension (.ifc, .ifcXML, .ifcZIP, .ifcx)",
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
    let mut head = vec![0u8; ifcforge_step::ByteSource::len(&source).min(4096) as usize];
    let ifcx = ifcforge_step::ByteSource::read_exact_at(&source, 0, &mut head).is_ok()
        && ifcforge_ifcx::is_ifcx(&head);
    if !ifcx && !a.layers.is_empty() {
        return Err(Failure::Message(
            "--layer adds IFCX layers to an IFCX input".into(),
        ));
    }
    let (model, source_format) = if ifcx {
        live.set("reading", "", 0, 0, "IFCX", false);
        let mut texts =
            vec![ifcforge_ifcx::read_all(&source).map_err(|e| format!("{}: {e}", a.input))?];
        drop(source);
        for l in &a.layers {
            texts.push(std::fs::read(l).map_err(|e| format!("{l}: {e}"))?);
        }
        let entry = ifcforge_schema::registry::by_id(ifcforge_ifcx::SCHEMA)
            .ok_or_else(|| "the IFC4.3 schema is not registered".to_string())?;
        let text = provide(&dir, a.offline, entry, &live)?;
        live.set("compiling the schema", "", 0, 0, entry.id, false);
        lib.add_text(entry.id, text.text)
            .map_err(|e| e.to_string())?;
        let ir = lib.by_id(entry.id).map_err(|e| e.to_string())?;
        live.set("building the model", "", 0, 0, "", false);
        let refs: Vec<&[u8]> = texts.iter().map(Vec::as_slice).collect();
        let (model, s) = ifcforge_ifcx::read_ifcx(&refs, ir, options.clone()).map_err(|e| {
            live.finish();
            Failure::Message(format!("{}: {e}", a.input))
        })?;
        let mut info = format!(
            "IFCX, {} layer{}, {} nodes: {} objects ({} as proxies), {} meshes, {} properties, {} materials, {} classifications",
            s.layers,
            if s.layers == 1 { "" } else { "s" },
            s.nodes,
            s.objects,
            s.proxies,
            s.meshes,
            s.properties,
            s.materials,
            s.classifications
        );
        if s.skipped > 0 {
            info.push_str(&format!(", {} values not carried over", s.skipped));
        }
        for w in s.warnings.iter().take(5) {
            info.push_str(&format!("\n  {w}"));
        }
        (model, info)
    } else {
        let model =
            Model::open_with(Box::new(source), options.clone(), &mut resolve).map_err(|e| {
                live.finish();
                Failure::Message(format!("{}: {e}", a.input))
            })?;
        let f = model.format().to_string();
        (model, f)
    };
    let source_count = model.len();
    // Migration to another schema; IFCX follows IFC4.3.
    let mut migration = None;
    let target = a.target.clone().or_else(|| {
        use ifcforge_model::migrate::Generation;
        (format == Format::Ifcx
            && Generation::of(&model.schema().name).is_none_or(|g| g < Generation::Ifc4x3))
        .then(|| "IFC4X3".to_string())
    });
    let model = match &target {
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
    let live_x = Rc::clone(&live);
    let mut ifcx_progress = |done: usize, total: usize| {
        live_x.set("writing", "objects", done as u64, total as u64, "", false);
    };
    let written = write_model(
        &model,
        &a.output,
        format,
        (!a.quiet).then_some(&mut ifcx_progress as &mut dyn FnMut(usize, usize)),
    );
    model.set_write_progress(None);
    live.finish();
    let ifcx = match written {
        Ok(s) => s,
        Err(e) => {
            return Err(Failure::Message(format!(
                "writing {}: {e}",
                a.output.display()
            )));
        }
    };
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
        if let Some(s) = &ifcx {
            print_ifcx(s);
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

/// What an IFCX file holds, for the console.
pub(crate) fn print_ifcx(s: &ifcforge_ifcx::WriteSummary) {
    println!(
        "ifcx      {} objects, {} types, {} materials, {} meshes ({} triangles), {} property values",
        s.objects, s.types, s.materials, s.meshes, s.triangles, s.properties
    );
    if s.geometry_errors > 0 {
        println!(
            "geometry  {} products could not be meshed in full",
            s.geometry_errors
        );
        for w in s.warnings.iter().take(5) {
            println!("  {w}");
        }
    }
}

/// Writes `model` to `output` in `format`, through a `.part` file renamed
/// when complete; for IFCX, what was written.
pub(crate) fn write_model(
    model: &Model,
    output: &Path,
    format: Format,
    progress: Option<&mut dyn FnMut(usize, usize)>,
) -> std::io::Result<Option<ifcforge_ifcx::WriteSummary>> {
    let mut summary = None;
    let part = {
        let mut name = output.as_os_str().to_owned();
        name.push(".part");
        PathBuf::from(name)
    };
    let written = (|| -> std::io::Result<()> {
        let progress = progress;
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
            Format::Ifcx => {
                let id = output
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("model.ifcx")
                    .to_string();
                let options = ifcforge_ifcx::WriteOptions {
                    id,
                    ..ifcforge_ifcx::WriteOptions::default()
                };
                let (out, s) = ifcforge_ifcx::write_ifcx(model, out, &options, progress)?;
                summary = Some(s);
                out
            }
        };
        out.flush()?;
        out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&part, output)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    written.map(|()| summary)
}
