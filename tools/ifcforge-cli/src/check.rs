// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! `ifcforge check`: reads and validates any supported file (STEP, ifcXML,
//! ifcZIP), showing progress, and writes the detailed report (JSON and
//! HTML).

use std::cell::RefCell;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Instant;

use ifcforge_check::{CheckOptions, Outcome, SchemaText, Stage, check, html};
use ifcforge_schema::registry::SchemaEntry;
use ifcforge_step::FileSource;

use crate::live::Live;
use crate::{Failure, schemas_dir};

pub(crate) const USAGE: &str = "\
    ifcforge check <FILE> [--memory MiB] [--strict] [--no-rules] [--no-buildingsmart] [--no-geometry]
        [--schema SCHEMA]
        [--schemas DIR] [--offline] [--out DIR] [--json PATH] [--html PATH]
        [--no-report] [--max N] [--quiet]
        Read and validate a STEP (.ifc, .stp), ifcXML (.ifcXML) or ifcZIP
        (.ifcZIP) file, showing the progress, and write the detailed report:
        <FILE name>.report.json and <FILE name>.report.html in DIR (default:
        the current directory). The schema the file declares is downloaded
        once from its pinned buildingSMART URL (checked by SHA-256) into
        DIR given by --schemas (default: ./schemas when present, else the
        user cache); --offline never downloads. --schema validates against
        another registered schema or an .exp file. --memory bounds the
        memory of the structures that grow with the file, spilling the rest
        to temporary files. The normative rules of the buildingSMART
        Validation Service run on IFC files too (--no-buildingsmart skips
        them), and the body of every product is meshed to report what could
        not be converted, doubtful results and repairs (--no-geometry skips
        it; it does not change the verdict). Exit status: 0 valid, 1 invalid, 2 not read or not
        validated, 3 usage error.
";

struct Args {
    file: String,
    memory: Option<usize>,
    strict: bool,
    rules: bool,
    buildingsmart: bool,
    geometry: bool,
    schema: Option<String>,
    schemas: Option<PathBuf>,
    offline: bool,
    out: PathBuf,
    json: Option<PathBuf>,
    html: Option<PathBuf>,
    report: bool,
    max: usize,
    quiet: bool,
}

fn args(raw: &[&str]) -> Result<Args, Failure> {
    let mut a = Args {
        file: String::new(),
        memory: None,
        strict: false,
        rules: true,
        buildingsmart: true,
        geometry: true,
        schema: None,
        schemas: None,
        offline: false,
        out: PathBuf::from("."),
        json: None,
        html: None,
        report: true,
        max: 1000,
        quiet: false,
    };
    let mut it = raw.iter();
    while let Some(&x) = it.next() {
        let mut value = || it.next().copied().ok_or(Failure::Usage);
        match x {
            "--memory" => {
                let mib: usize = value()?.parse().map_err(|_| Failure::Usage)?;
                a.memory = Some(mib.saturating_mul(1 << 20));
            }
            "--strict" => a.strict = true,
            "--no-rules" => a.rules = false,
            "--no-buildingsmart" => a.buildingsmart = false,
            "--no-geometry" => a.geometry = false,
            "--schema" => a.schema = Some(value()?.to_string()),
            "--schemas" => a.schemas = Some(PathBuf::from(value()?)),
            "--offline" => a.offline = true,
            "--out" => a.out = PathBuf::from(value()?),
            "--json" => a.json = Some(PathBuf::from(value()?)),
            "--html" => a.html = Some(PathBuf::from(value()?)),
            "--no-report" => a.report = false,
            "--max" => a.max = value()?.parse().map_err(|_| Failure::Usage)?,
            "--quiet" | "-q" => a.quiet = true,
            _ if x.starts_with('-') => return Err(Failure::Usage),
            _ if a.file.is_empty() => a.file = x.to_string(),
            _ => return Err(Failure::Usage),
        }
    }
    if a.file.is_empty() {
        return Err(Failure::Usage);
    }
    Ok(a)
}

/// Where downloaded schemas are kept.
pub(crate) fn cache_dir() -> PathBuf {
    if std::env::var_os("IFCFORGE_SCHEMAS").is_some() || Path::new("schemas").is_dir() {
        return schemas_dir();
    }
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Caches"))
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
    };
    base.unwrap_or_else(std::env::temp_dir)
        .join("ifcforge")
        .join("schemas")
}

/// The size announced by the server for `url`, if any (a HEAD request).
fn remote_size(url: &str) -> Option<u64> {
    let out = std::process::Command::new("curl")
        .args(["-sSIL", "--max-time", "15", url])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // The last response, after redirects.
    text.lines()
        .rev()
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse().ok())?
        })
        .next()
}

/// The EXPRESS text of a registered schema: from the directory, or
/// downloaded with `curl` (present on macOS, Windows 10+ and Linux),
/// showing the bytes received.
pub(crate) fn provide(
    dir: &Path,
    offline: bool,
    entry: &'static SchemaEntry,
    live: &Live,
) -> Result<SchemaText, String> {
    let path = dir.join(entry.file_name());
    if !path.is_file() {
        if offline {
            return Err(format!("{} not found (--offline)", path.display()));
        }
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let label = "downloading the schema";
        live.set(label, "bytes", 0, 0, "asking the size", false);
        live.say(&format!("    {} from {}", entry.id, entry.url));
        let total = remote_size(entry.url).unwrap_or(0);
        let part = path.with_extension("exp.part");
        let mut child = std::process::Command::new("curl")
            .args(["-fsSL", "--retry", "2", "-o"])
            .arg(&part)
            .arg(entry.url)
            .spawn()
            .map_err(|e| format!("cannot run curl to download {}: {e}", entry.url))?;
        let status = loop {
            let got = std::fs::metadata(&part).map_or(0, |m| m.len());
            live.set(label, "bytes", got, total, entry.id, false);
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
                Err(e) => return Err(format!("curl: {e}")),
            }
        };
        if !status.success() {
            let _ = std::fs::remove_file(&part);
            return Err(format!("downloading {} failed ({status})", entry.url));
        }
        let bytes = std::fs::read(&part).map_err(|e| e.to_string())?;
        live.set(
            label,
            "bytes",
            bytes.len() as u64,
            bytes.len() as u64,
            "checking the SHA-256",
            false,
        );
        let sum = ifcforge_check::sha256::sha256_hex(&bytes);
        if sum != entry.sha256 {
            let _ = std::fs::remove_file(&part);
            return Err(format!(
                "{} has SHA-256 {sum}, expected {}",
                entry.url, entry.sha256
            ));
        }
        std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
    }
    live.set(
        "loading the schema",
        "",
        0,
        0,
        &path.display().to_string(),
        false,
    );
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(SchemaText {
        text,
        source: path.display().to_string(),
    })
}

/// Now as ISO 8601 (UTC).
pub(crate) fn now_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil from days (H. Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

pub(crate) fn run(raw: &[&str]) -> Result<ExitCode, Failure> {
    let a = args(raw)?;
    let t0 = Instant::now();
    let tty = std::io::stderr().is_terminal();
    let live = Rc::new(Live::start(tty, !a.quiet));
    let source = FileSource::open(&a.file).map_err(|e| format!("{}: {e}", a.file))?;
    let name = Path::new(&a.file)
        .file_name()
        .map_or(a.file.clone(), |n| n.to_string_lossy().into_owned());
    // The schema forced by --schema.
    let mut schema_override = None;
    let mut forced_entry = None;
    if let Some(s) = &a.schema {
        if Path::new(s).is_file() {
            let text = std::fs::read_to_string(s).map_err(|e| format!("{s}: {e}"))?;
            schema_override = Some((
                s.clone(),
                SchemaText {
                    text,
                    source: s.clone(),
                },
            ));
        } else {
            forced_entry = Some(
                ifcforge_schema::registry::by_id(s)
                    .ok_or_else(|| format!("'{s}' is neither a file nor a registry id"))?,
            );
        }
    }
    // Progress on standard error, animated (see `live`).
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
    let offline = a.offline;
    let downloads = RefCell::new(Vec::new());
    let mut provider = |entry: &'static SchemaEntry| {
        let entry = forced_entry.unwrap_or(entry);
        let r = provide(&dir, offline, entry, &live);
        downloads.borrow_mut().push(entry.id);
        r
    };
    let options = CheckOptions {
        file_name: name.clone(),
        strict: a.strict,
        memory_budget: a.memory,
        rules: a.rules,
        max_items: a.max,
        platform: format!(
            "console ({} {})",
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
        started_at: now_iso(),
        schema_override,
        progress,
        ..CheckOptions::default()
    };
    // IFC5 (IFCX) is not based on EXPRESS: converted to IFC4.3, which is
    // checked, the report saying so.
    // The IFC4.3 file an IFCX file became, opened again for the
    // buildingSMART rules and the geometry (the model built is dropped
    // first: the two would take the budget twice).
    let mut built: Option<ifcforge_model::migrate::SpillBytes> = None;
    let mut report = if ifcforge_ifcx::is_ifcx_source(&source) {
        if a.schema.is_some() {
            return Err(Failure::Message(
                "--schema does not apply to IFC5 (IFCX): it is checked as IFC4.3".into(),
            ));
        }
        let entry = ifcforge_schema::registry::by_id(ifcforge_ifcx::SCHEMA)
            .ok_or_else(|| "the IFC4.3 schema is not registered".to_string())?;
        let text = provide(&dir, offline, entry, &live)?;
        live.set("compiling the schema", "", 0, 0, entry.id, false);
        let ir = Rc::new(ifcforge_check::compile_schema(&text.text, entry.lenient)?.0);
        live.set("converting IFCX to IFC4.3", "", 0, 0, "", false);
        let open = ifcforge_model::OpenOptions {
            memory_budget: a.memory,
            ..ifcforge_model::OpenOptions::default()
        };
        let (bytes, model, summary) =
            ifcforge_ifcx::to_step(&[&source as &dyn ifcforge_step::ByteSource], ir, open)
                .map_err(|e| {
                    live.finish();
                    Failure::Message(format!("{}: {e}", a.file))
                })?;
        drop(model);
        let mut r = check(&bytes, &options, &mut provider);
        r.input.size = ifcforge_step::ByteSource::len(&source);
        r.input.format = match &summary.version {
            Some(v) => format!("IFC5 (IFCX {v})"),
            None => "IFC5 (IFCX)".into(),
        };
        r.input.converted = Some(ifcforge_ifcx::check_note(&summary));
        built = Some(bytes);
        r
    } else {
        check(source, &options, &mut provider)
    };
    if let Some(e) = forced_entry {
        if let Some(s) = report.schema.as_mut() {
            s.matching = format!("forced by --schema ({})", e.id);
        }
    }
    if (a.buildingsmart || a.geometry) && ifcforge_rules::report::applies(&report) {
        let t0 = Instant::now();
        let first = if a.buildingsmart {
            Stage::BuildingSmart
        } else {
            Stage::Geometry
        };
        live.set(first.name(), "", 0, 0, "opening the model", false);
        let id = report
            .schema
            .as_ref()
            .map(|s| s.id.clone())
            .unwrap_or_default();
        let user = options.schema_override.as_ref().map(|(_, t)| t.clone());
        let mut resolve = |_: Option<&str>| -> Result<Rc<ifcforge_schema::SchemaIr>, String> {
            let (text, lenient) = match &user {
                Some(t) => (t.clone(), false),
                None => {
                    let entry = forced_entry
                        .or_else(|| ifcforge_schema::registry::by_id(&id))
                        .ok_or_else(|| format!("unknown schema {id}"))?;
                    (provide(&dir, offline, entry, &live)?, entry.lenient)
                }
            };
            Ok(Rc::new(
                ifcforge_check::compile_schema(&text.text, lenient)?.0,
            ))
        };
        let options = ifcforge_model::OpenOptions {
            memory_budget: a.memory,
            read_only: true,
            ..ifcforge_model::OpenOptions::default()
        };
        let opened = match built.take() {
            Some(bytes) => ifcforge_model::Model::open_with(Box::new(bytes), options, &mut resolve)
                .map_err(|e| e.to_string()),
            None => FileSource::open(&a.file)
                .map_err(|e| e.to_string())
                .and_then(|f| {
                    ifcforge_model::Model::open_with(Box::new(f), options, &mut resolve)
                        .map_err(|e| e.to_string())
                }),
        };
        match opened {
            Ok(model) => {
                if a.buildingsmart {
                    let stage = Stage::BuildingSmart;
                    let mut progress = |done, total, code: &str| {
                        live.set(stage.name(), stage.unit(), done, total, code, false);
                    };
                    let section = ifcforge_rules::report::section(
                        &ifcforge_rules::Rules::builtin(),
                        &model,
                        a.max,
                        &mut progress,
                    );
                    report.add_buildingsmart(section);
                    report.timings.push(ifcforge_check::Timing {
                        stage: "buildingSMART rules".into(),
                        ms: (t0.elapsed().as_secs_f64() * 10_000.0).round() / 10.0,
                    });
                }
                if a.geometry {
                    let t1 = Instant::now();
                    let stage = Stage::Geometry;
                    let mut progress = |done, total| {
                        live.set(stage.name(), stage.unit(), done, total, "", false);
                    };
                    let engine = ifcforge_geometry::Engine::new(
                        &model,
                        ifcforge_geometry::Options::default(),
                    );
                    report.add_geometry(engine.quality(a.max, &mut progress));
                    report.timings.push(ifcforge_check::Timing {
                        stage: "geometry".into(),
                        ms: (t1.elapsed().as_secs_f64() * 10_000.0).round() / 10.0,
                    });
                }
            }
            Err(e) => {
                if a.buildingsmart {
                    report.add_buildingsmart(ifcforge_rules::report::not_performed(&format!(
                        "the model could not be opened: {e}"
                    )));
                }
            }
        }
    }
    if a.report {
        live.set("writing the report", "", 0, 2, "HTML and JSON", false);
    } else {
        live.finish();
    }
    let pages = a.report.then(|| {
        let json = report.to_json();
        live.set("writing the report", "", 1, 2, "HTML page", false);
        (json, html::to_html(&report))
    });
    live.finish();
    if !a.quiet {
        print!("{}", report.summary_text());
        let shown = report.diagnostics.iter().take(20);
        for d in shown {
            match d.line {
                Some(l) => println!("  {} line {l}: {}", d.severity, d.message),
                None => println!("  {}: {}", d.severity, d.message),
            }
        }
        for f in report.rule_failures.iter().take(20) {
            println!("  rule: {}", f.text);
        }
        let more = (report.diagnostics_total.errors + report.diagnostics_total.warnings)
            .saturating_sub(report.diagnostics.len().min(20) as u64)
            + report
                .rule_failures_total
                .errors
                .saturating_sub(report.rule_failures.len().min(20) as u64);
        if more > 0 {
            println!("  ... {more} more in the report");
        }
    }
    if a.report {
        let stem = name.clone();
        let json = a
            .json
            .clone()
            .unwrap_or_else(|| a.out.join(format!("{stem}.report.json")));
        let page = a
            .html
            .clone()
            .unwrap_or_else(|| a.out.join(format!("{stem}.report.html")));
        let (json_text, html_text) = pages.unwrap_or_default();
        for (path, body) in [(&json, json_text), (&page, html_text)] {
            if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
            }
            std::fs::write(path, body).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        if !a.quiet {
            println!("report    {} and {}", json.display(), page.display());
        }
    }
    if !a.quiet {
        println!("time      {:.2} s", t0.elapsed().as_secs_f64());
    }
    Ok(ExitCode::from(match report.result.outcome {
        Outcome::Valid => 0,
        Outcome::Invalid => 1,
        Outcome::ReadOnly | Outcome::Unreadable => 2,
    }))
}
