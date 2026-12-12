// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! `ifcforge federate`: merges several models of one project into one file.

use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Instant;

use ifcforge_check::Stage;
use ifcforge_model::federate::{ElementMerge, FederateOptions, SpatialMerge, federate};
use ifcforge_model::{Model, ModelError, OpenOptions, SchemaIr, SchemaLibrary};
use ifcforge_step::FileSource;

use crate::Failure;
use crate::check::{cache_dir, provide};
use crate::convert::{format_of, write_model};
use crate::live::Live;

pub(crate) const USAGE: &str = "\
    ifcforge federate <IN>... -o <OUT> [--spatial separate|globalid|name]
        [--elements keep|globalid|position|shape] [--tolerance M] [--report FILE.json]
        [--memory MiB] [--validate] [--schemas DIR] [--offline] [--quiet]
        Merge several models of one project (architecture, structure,
        services...) into one file, the first being the base: its project,
        units and contexts are kept, the other models are migrated to its
        schema and their lengths converted to its units. --spatial says
        when sites, buildings, storeys and spaces are the same: never
        (separate: each model keeps its own under the one project), with
        the same GlobalId (globalid, the default), or also with the same
        class and name under the same parent, storeys at the same elevation
        (name). --elements says the same of elements: keep them all, the
        same GlobalId (globalid, the default), or also the same class and
        name at the same place (position, within --tolerance metres,
        default 0.01), or also the same class and geometry, whatever the
        name and GlobalId: the same bounds within the tolerance and the
        same volume within 2 % (shape). What is the same is written once and gets the data
        of each model: property sets, properties missing from a set,
        classifications and other relationships. A GlobalId written twice
        otherwise gets a new value. OUT is STEP, ifcXML or ifcZIP by its
        extension. --report writes what was merged as JSON. Exit status: 0
        written (and valid with --validate), 1 written but invalid, 2 not
        written, 3 usage error.
";

pub(crate) fn run(raw: &[&str]) -> Result<ExitCode, Failure> {
    let mut inputs: Vec<String> = Vec::new();
    let mut output = None;
    let mut options = FederateOptions::default();
    let mut memory = None;
    let mut validate = false;
    let mut schemas = None;
    let mut offline = false;
    let mut quiet = false;
    let mut report = None;
    let mut it = raw.iter();
    while let Some(&x) = it.next() {
        let mut value = || it.next().copied().ok_or(Failure::Usage);
        match x {
            "-o" | "--output" => output = Some(PathBuf::from(value()?)),
            "--spatial" => {
                options.spatial = SpatialMerge::parse(value()?).ok_or(Failure::Usage)?;
            }
            "--elements" => {
                options.elements = ElementMerge::parse(value()?).ok_or(Failure::Usage)?;
            }
            "--tolerance" => {
                let t: f64 = value()?.parse().map_err(|_| Failure::Usage)?;
                if !(t.is_finite() && t >= 0.0) {
                    return Err(Failure::Usage);
                }
                options.tolerance = t;
            }
            "--report" => report = Some(PathBuf::from(value()?)),
            "--memory" => {
                let mib: usize = value()?.parse().map_err(|_| Failure::Usage)?;
                memory = Some(mib.saturating_mul(1 << 20));
            }
            "--validate" => validate = true,
            "--schemas" => schemas = Some(PathBuf::from(value()?)),
            "--offline" => offline = true,
            "--quiet" | "-q" => quiet = true,
            _ if x.starts_with('-') => return Err(Failure::Usage),
            _ => inputs.push(x.to_string()),
        }
    }
    let Some(output) = output else {
        return Err(Failure::Usage);
    };
    if inputs.len() < 2 {
        return Err(Failure::Message(
            "give two models or more to federate".into(),
        ));
    }
    let format = format_of(&output).ok_or_else(|| {
        Failure::Message(format!(
            "{}: give an extension (.ifc, .ifcXML, .ifcZIP, .ifcx)",
            output.display()
        ))
    })?;
    for i in &inputs {
        if let (Ok(a), Ok(b)) = (std::fs::canonicalize(i), std::fs::canonicalize(&output))
            && a == b
        {
            return Err(Failure::Message(
                "the output would overwrite an input while it is read".into(),
            ));
        }
    }
    let t0 = Instant::now();
    let live = Rc::new(Live::start(std::io::stderr().is_terminal(), !quiet));
    let progress: Option<ifcforge_check::ProgressFn> = (!quiet).then(|| {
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
    let dir = schemas.unwrap_or_else(cache_dir);
    let mut lib = SchemaLibrary::empty();
    let open = OpenOptions {
        memory_budget: memory,
        progress: progress.clone(),
        read_only: true,
        ..OpenOptions::default()
    };
    let mut models = Vec::new();
    for i in &inputs {
        let source = FileSource::open(i).map_err(|e| format!("{i}: {e}"))?;
        let mut resolve = |declared: Option<&str>| {
            let declared = declared.ok_or("the file declares no schema")?;
            let entry = SchemaLibrary::entry_for(declared).map_err(|e| e.to_string())?;
            let text = provide(&dir, offline, entry, &live)?;
            live.set("compiling the schema", "", 0, 0, entry.id, false);
            lib.add_text(entry.id, text.text)
                .map_err(|e| e.to_string())?;
            lib.for_file_schema(declared).map_err(|e| e.to_string())
        };
        let m = Model::open_with(Box::new(source), open.clone(), &mut resolve).map_err(|e| {
            live.finish();
            Failure::Message(format!("{i}: {e}"))
        })?;
        models.push(m);
    }
    options.open = OpenOptions {
        memory_budget: memory,
        progress: progress.clone(),
        ..OpenOptions::default()
    };
    options.names = inputs
        .iter()
        .map(|i| {
            std::path::Path::new(i)
                .file_name()
                .map_or(i.clone(), |n| n.to_string_lossy().into_owned())
        })
        .collect();
    options.shapes = Some(ifcforge_geometry::federation_shapes());
    if !quiet {
        let live_f = Rc::clone(&live);
        options.progress = Some(Rc::new(move |stage: &str, done, total, detail: &str| {
            live_f.set(stage, "", done, total, detail, false);
        }));
    }
    let mut provider = |id: &str| -> Result<Rc<SchemaIr>, ModelError> {
        let entry = ifcforge_schema::registry::by_id(id)
            .ok_or_else(|| ModelError::Schema(format!("unknown schema {id}")))?;
        let text = provide(&dir, offline, entry, &live).map_err(ModelError::Schema)?;
        lib.add_text(entry.id, text.text)?;
        lib.by_id(entry.id)
    };
    let refs: Vec<&Model> = models.iter().collect();
    let (model, rep) = federate(&refs, &mut provider, &options).map_err(|e| {
        live.finish();
        Failure::Message(format!("federating: {e}"))
    })?;
    let mut valid = true;
    let mut summary = Vec::new();
    if validate {
        let v = model
            .validate_with(true, progress.clone())
            .map_err(|e| format!("validating: {e}"))?;
        valid = v.is_valid();
        let d = &v.instances.diagnostics;
        summary.push(format!(
            "validation {}: {} errors, {} warnings in the instances, {} rules violated",
            if valid { "passed" } else { "failed" },
            d.errors,
            d.warnings,
            v.rules.as_ref().map_or(0, |r| r.violations),
        ));
        for f in v.rules.iter().flat_map(|r| r.failures.iter()).take(10) {
            summary.push(format!("  rule: {f}"));
        }
    }
    if !quiet {
        let live_w = Rc::clone(&live);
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
        &output,
        format,
        (!quiet).then_some(&mut ifcx_progress as &mut dyn FnMut(usize, usize)),
    );
    model.set_write_progress(None);
    live.finish();
    let ifcx =
        written.map_err(|e| Failure::Message(format!("writing {}: {e}", output.display())))?;
    if let (Some(s), false) = (&ifcx, quiet) {
        crate::convert::print_ifcx(s);
    }
    if let Some(path) = &report {
        std::fs::write(path, rep.to_json()).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    if !quiet {
        println!(
            "federated {} models ({}, spatial {}, elements {})",
            rep.files.len(),
            rep.schema,
            rep.spatial,
            rep.elements
        );
        for f in &rep.files {
            let mut notes = Vec::new();
            if let Some(s) = &f.migrated_from {
                notes.push(format!("migrated from {s}"));
            }
            if f.converted {
                notes.push(format!("lengths converted from {} m", f.length_unit));
            }
            println!(
                "  {}: {} instances, merged {} spatial, {} elements, {} types; {} properties and {} sets added; {} GlobalIds renewed{}",
                f.name,
                f.instances,
                f.spatial_merged,
                f.elements_merged,
                f.types_merged,
                f.properties_added,
                f.sets_added,
                f.global_ids_renewed,
                if notes.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", notes.join(", "))
                }
            );
        }
        for w in &rep.warnings {
            println!("  note: {w}");
        }
        for l in &summary {
            println!("{l}");
        }
        let size = std::fs::metadata(&output).map_or(0, |m| m.len());
        println!(
            "written   {} ({} instances, {})",
            output.display(),
            model.len(),
            crate::live::human(size)
        );
        if let Some(p) = &report {
            println!("report    {}", p.display());
        }
        println!("time      {:.2} s", t0.elapsed().as_secs_f64());
    }
    Ok(ExitCode::from(if valid { 0 } else { 1 }))
}
