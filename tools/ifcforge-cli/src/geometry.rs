// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! `ifcforge geometry`: the geometry of a model as GLB or OBJ, in map or
//! project coordinates, and where the model is (`--info`).

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Instant;

use ifcforge_check::Stage;
use ifcforge_geometry::{Coordinates, Engine, Options, export::obj_materials};
use ifcforge_model::{Model, OpenOptions, SchemaLibrary};
use ifcforge_step::FileSource;

use crate::Failure;
use crate::check::{cache_dir, provide};
use crate::live::Live;

pub(crate) const USAGE: &str = "\
    ifcforge geometry <IN> [<OUT.glb|OUT.obj>] [--info] [--coordinates map|project]
        [--tolerance MM] [--no-openings] [--spaces] [--no-drawings]
        [--memory MiB]
        [--schemas DIR] [--offline] [--quiet]
        Compute the geometry of every product of IN (any format) and write
        it to OUT: glTF binary (.glb, a node per product, y up) or Wavefront
        OBJ (.obj, with its .mtl, z up). Openings are cut from the elements
        that host them (--no-openings: not). Annotations, grids, texts,
        hatching and light sources are written too (--no-drawings: not):
        lines as line primitives, texts and lights as nodes (GLB), lines as
        OBJ lines. Coordinates are map
        coordinates when the file is georeferenced (IfcMapConversion,
        IfcMapConversionScaled, IfcRigidOperation or the IFC2x3 property
        sets: scale, rotation and offsets applied), else project
        coordinates; --coordinates project keeps the project ones.
        --tolerance is the largest distance between a curve and its
        segments (default 1 mm). --info prints the units, the
        georeferencing and the site. Exit status: 0 written, 1 written with
        problems in some items, 2 not written, 3 usage error.
";

struct Args {
    input: String,
    output: Option<PathBuf>,
    info: bool,
    options: Options,
    memory: Option<usize>,
    schemas: Option<PathBuf>,
    offline: bool,
    quiet: bool,
}

fn args(raw: &[&str]) -> Result<Args, Failure> {
    let mut a = Args {
        input: String::new(),
        output: None,
        info: false,
        options: Options::default(),
        memory: None,
        schemas: None,
        offline: false,
        quiet: false,
    };
    let mut files = Vec::new();
    let mut it = raw.iter();
    while let Some(&x) = it.next() {
        let mut value = || it.next().copied().ok_or(Failure::Usage);
        match x {
            "--info" => a.info = true,
            "--coordinates" => {
                a.options.coordinates = match value()? {
                    "map" => Coordinates::Map,
                    "project" => Coordinates::Project,
                    _ => return Err(Failure::Usage),
                }
            }
            "--tolerance" => {
                let mm: f64 = value()?.parse().map_err(|_| Failure::Usage)?;
                if !(mm > 0.0 && mm.is_finite()) {
                    return Err(Failure::Usage);
                }
                a.options.chord_tolerance = mm / 1000.0;
            }
            "--no-openings" => a.options.openings = false,
            "--spaces" => a.options.spaces = true,
            "--no-drawings" => a.options.drawings = false,
            "--memory" => {
                let mib: usize = value()?.parse().map_err(|_| Failure::Usage)?;
                a.memory = Some(mib.saturating_mul(1 << 20));
            }
            "--schemas" => a.schemas = Some(PathBuf::from(value()?)),
            "--offline" => a.offline = true,
            "--quiet" | "-q" => a.quiet = true,
            _ if x.starts_with('-') => return Err(Failure::Usage),
            _ => files.push(x),
        }
    }
    match files.as_slice() {
        [input] if a.info => a.input = input.to_string(),
        [input, output] => {
            a.input = input.to_string();
            a.output = Some(PathBuf::from(output));
        }
        _ => return Err(Failure::Usage),
    }
    Ok(a)
}

fn format_of(path: &std::path::Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "glb" => Some("glb"),
        "obj" => Some("obj"),
        _ => None,
    }
}

/// The location of a model in words.
fn info(engine: &Engine) {
    let u = &engine.units;
    println!(
        "units     length {} ({} m), angle {} ({} rad)",
        u.length_name, u.length, u.angle_name, u.angle
    );
    let loc = &engine.location;
    match &loc.georeference {
        Some(g) => {
            println!("georef    {:?} (#{})", g.method, g.source);
            if let Some(c) = &g.crs {
                println!(
                    "crs       {}{}",
                    c.name,
                    c.description
                        .as_ref()
                        .map_or(String::new(), |d| format!(" ({d})"))
                );
                if let Some(d) = &c.geodetic_datum {
                    println!(
                        "datum     {d}{}",
                        c.vertical_datum
                            .as_ref()
                            .map_or(String::new(), |v| format!(", vertical {v}"))
                    );
                }
            }
            println!(
                "offsets   eastings {} m, northings {} m, height {} m",
                g.eastings, g.northings, g.orthogonal_height
            );
            println!(
                "rotation  {:.9}° anticlockwise from grid east, scale {}{}",
                g.rotation.to_degrees(),
                g.scale,
                if g.factors
                    != (ifcforge_geometry::Vec3 {
                        x: 1.0,
                        y: 1.0,
                        z: 1.0
                    })
                {
                    format!(", factors {} {} {}", g.factors.x, g.factors.y, g.factors.z)
                } else {
                    String::new()
                }
            );
            for n in &g.notes {
                println!("note      {n}");
            }
        }
        None => println!("georef    none (results in project coordinates)"),
    }
    if let Some(s) = &loc.site {
        let deg = |v: Option<f64>| v.map_or("-".to_string(), |v| format!("{v:.8}°"));
        println!(
            "site      #{}: latitude {}, longitude {}, elevation {}",
            s.site,
            deg(s.latitude),
            deg(s.longitude),
            s.elevation.map_or("-".to_string(), |e| format!("{e} m"))
        );
    }
    if let Some(n) = loc.true_north {
        println!("north     ({}, {}) in the project plane", n.x, n.y);
    }
}

pub(crate) fn run(raw: &[&str]) -> Result<ExitCode, Failure> {
    let a = args(raw)?;
    let format = match &a.output {
        Some(o) => Some(format_of(o).ok_or_else(|| {
            Failure::Message(format!(
                "{}: the extension must be .glb or .obj",
                o.display()
            ))
        })?),
        None => None,
    };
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
        memory_budget: a.memory,
        progress,
        read_only: true,
        ..OpenOptions::default()
    };
    let model = Model::open_with(Box::new(source), options, &mut resolve).map_err(|e| {
        live.finish();
        Failure::Message(format!("{}: {e}", a.input))
    })?;
    // Image textures are read from the model's folder.
    let mut engine_options = a.options.clone();
    engine_options.texture_dir = std::path::Path::new(&a.input).parent().map(|d| {
        if d.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            d.to_path_buf()
        }
    });
    let engine = Engine::new(&model, engine_options);
    let (Some(output), Some(format)) = (&a.output, format) else {
        live.finish();
        info(&engine);
        return Ok(ExitCode::SUCCESS);
    };
    let part = {
        let mut name = output.as_os_str().to_owned();
        name.push(".part");
        PathBuf::from(name)
    };
    let live_g = Rc::clone(&live);
    let mut progress = move |done: usize, total: usize| {
        live_g.set("geometry", "products", done as u64, total as u64, "", false);
    };
    let progress: Option<&mut dyn FnMut(usize, usize)> =
        if a.quiet { None } else { Some(&mut progress) };
    let written = (|| -> std::io::Result<ifcforge_geometry::ExportSummary> {
        let file = std::fs::File::create(&part)?;
        let mut out = std::io::BufWriter::with_capacity(1 << 16, file);
        let summary = if format == "glb" {
            // The binary chunk waits in a temporary file, not in memory.
            let scratch_path = {
                let mut name = output.as_os_str().to_owned();
                name.push(".bin.part");
                PathBuf::from(name)
            };
            let scratch = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .open(&scratch_path)?;
            let r = engine.write_glb(&mut out, scratch, progress);
            let _ = std::fs::remove_file(&scratch_path);
            r?
        } else {
            let mtl = output.with_extension("mtl");
            let name = mtl
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("model.mtl")
                .to_string();
            let s = engine.write_obj(&mut out, Some(&name), progress)?;
            // Texture images next to the material library.
            let stem = output
                .file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or("model")
                .to_string();
            let mut files = std::collections::HashMap::new();
            for (_, t) in &s.textured {
                if files.contains_key(t) {
                    continue;
                }
                let file = match engine.texture(*t) {
                    Some(img) => {
                        let file = format!("{stem}_texture_{t}.{}", img.extension());
                        std::fs::write(mtl.with_file_name(&file), &img.data)?;
                        Some(file)
                    }
                    None => None,
                };
                files.insert(*t, file);
            }
            std::fs::write(
                &mtl,
                obj_materials(&s.colors, &s.textured, |t| files.get(&t).cloned().flatten()),
            )?;
            s
        };
        out.flush()?;
        out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&part, output)?;
        Ok(summary)
    })();
    live.finish();
    let summary = match written {
        Ok(s) => s,
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            return Err(Failure::Message(format!(
                "writing {}: {e}",
                output.display()
            )));
        }
    };
    if !a.quiet {
        println!("read      {} ({})", a.input, model.schema().name);
        println!(
            "coords    {}",
            if engine.in_map_coordinates() {
                "map (georeferencing applied)"
            } else {
                "project"
            }
        );
        println!(
            "products  {} with a body or a drawing, {} triangles",
            summary.products, summary.triangles
        );
        if summary.lines + summary.texts + summary.lights > 0 {
            println!(
                "drawing   {} lines, {} texts, {} lights",
                summary.lines, summary.texts, summary.lights
            );
        }
        if !summary.errors.is_empty() {
            println!(
                "problems  {} items could not be meshed:",
                summary.errors.len()
            );
            for e in summary.errors.iter().take(10) {
                println!("  {e}");
            }
        }
        let size = std::fs::metadata(output).map_or(0, |m| m.len());
        println!(
            "written   {} ({})",
            output.display(),
            crate::live::human(size)
        );
        println!("time      {:.2} s", t0.elapsed().as_secs_f64());
    }
    Ok(ExitCode::from(if summary.errors.is_empty() {
        0
    } else {
        1
    }))
}
