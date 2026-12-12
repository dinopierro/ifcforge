// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! `ifcforge` command-line tool.

mod check;
mod convert;
mod crs;
mod federate;
mod geometry;
mod live;
mod step;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use ifcforge_schema::registry::{self, Match, SchemaEntry};
use ifcforge_schema::{ParseOptions, SchemaIr, Underlying};

const USAGE_REST: &str = "\
ifcforge - openBIM toolkit

USAGE:
{CHECK}
    ifcforge schema list
        List every known IFC schema version and whether it is downloaded.

    ifcforge schema resolve <FILE_SCHEMA>
        Show which schema reads files declaring FILE_SCHEMA(('<name>')).

    ifcforge schema compile <SCHEMA> [-o <OUT.json>] [--pretty] [--lenient] [--schema NAME]
        Compile a schema into the ifcforge Schema IR (JSON, standard output
        without -o).

    ifcforge schema compile-all [-o <DIR>]
        Compile every downloaded schema into <DIR> (default: schemas/ir).

    ifcforge schema info <SCHEMA> [--lenient] [--schema NAME]
        Compile a schema and print statistics and timings.

    ifcforge schema diff <FROM> <TO> [--no-tables]
        What migrating a model from schema FROM to schema TO changes, by
        entity and attribute: renamed, generalized, removed, new mandatory
        attributes, changed types. Consecutive IFC generations (IFC2X2,
        IFC2X3, IFC4, IFC4X3, IFC4X4) use the built-in migration table
        between them.

    <SCHEMA> is a registry id (e.g. IFC4X3_ADD2, see `schema list`) or the path
    of an .exp file. Registry schemas are read from ./schemas, or from the
    directory in the IFCFORGE_SCHEMAS environment variable; download them with
    scripts/fetch-schemas.sh. --lenient accepts known deviations from
    ISO 10303-11 and errors inside rules and functions, reporting them as
    warnings (it is automatic for registry schemas that need it). For a file
    declaring several schemas, --schema picks the one to compile (default:
    the one no other schema interfaces); USE FROM / REFERENCE FROM are
    resolved against the others.

    ifcforge step info <FILE.ifc> [--strict] [--memory MiB] [--max N]
        Scan a Part 21 file: header, sections, instance counts, index size
        and speed, and any syntax problem found.

    ifcforge step check <FILE.ifc> [--strict] [--schema SCHEMA] [--rules] [--memory MiB]
        [--max N]
        Check every instance against the file's schema (FILE_SCHEMA, or
        --schema): types, attribute counts, values, references. --rules also
        checks the rules of the schema: WHERE rules of entities and types,
        UNIQUE rules, inverse cardinalities, unique aggregate elements,
        global rules, derived attribute values and bounds that depend on
        other values.

    ifcforge step get <FILE.ifc> #<ID> [--schema SCHEMA]
        Decode one instance, with attribute names when the schema is known.

    --strict rejects any deviation from ISO 10303-21 instead of reporting it
    and reading what is possible. --max limits the diagnostics printed.
    --memory keeps the indexes (instances, and references for --rules)
    within about MiB of memory, spilling the rest to a temporary file.

    ifcforge --help | --version
";

fn usage() -> String {
    let commands = format!(
        "{}\n\n{}\n\n{}\n\n{}\n\n{}",
        check::USAGE.trim_end_matches('\n'),
        convert::USAGE.trim_end_matches('\n'),
        federate::USAGE.trim_end_matches('\n'),
        geometry::USAGE.trim_end_matches('\n'),
        crs::USAGE.trim_end_matches('\n')
    );
    USAGE_REST.replace("{CHECK}", &commands)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        [] | ["-h" | "--help" | "help"] => {
            print!("{}", usage());
            return ExitCode::SUCCESS;
        }
        ["-V" | "--version"] => {
            println!("ifcforge {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        ["check", rest @ ..] => {
            return match check::run(rest) {
                Ok(code) => code,
                Err(Failure::Usage) => {
                    eprint!("invalid arguments\n\n{}", usage());
                    ExitCode::from(3)
                }
                Err(Failure::Message(m)) => {
                    eprintln!("error: {m}");
                    ExitCode::from(2)
                }
            };
        }
        ["convert", rest @ ..] => {
            return match convert::run(rest) {
                Ok(code) => code,
                Err(Failure::Usage) => {
                    eprint!("invalid arguments\n\n{}", usage());
                    ExitCode::from(3)
                }
                Err(Failure::Message(m)) => {
                    eprintln!("error: {m}");
                    ExitCode::from(2)
                }
            };
        }
        ["federate", rest @ ..] => {
            return match federate::run(rest) {
                Ok(code) => code,
                Err(Failure::Usage) => {
                    eprint!("invalid arguments\n\n{}", usage());
                    ExitCode::from(3)
                }
                Err(Failure::Message(m)) => {
                    eprintln!("error: {m}");
                    ExitCode::from(2)
                }
            };
        }
        ["geometry", rest @ ..] => {
            return match geometry::run(rest) {
                Ok(code) => code,
                Err(Failure::Usage) => {
                    eprint!("invalid arguments\n\n{}", usage());
                    ExitCode::from(3)
                }
                Err(Failure::Message(m)) => {
                    eprintln!("error: {m}");
                    ExitCode::from(2)
                }
            };
        }
        ["crs", rest @ ..] => crs::run(rest),
        ["schema", "list"] => schema_list(),
        ["schema", "resolve", name] => schema_resolve(name),
        ["schema", "compile", rest @ ..] => schema_compile(rest),
        ["schema", "compile-all", rest @ ..] => schema_compile_all(rest),
        ["schema", "info", rest @ ..] => schema_info(rest),
        ["schema", "diff", from, to, rest @ ..] => schema_diff(from, to, rest),
        ["step", "info", rest @ ..] => step::info(rest),
        ["step", "check", rest @ ..] => step::check(rest),
        ["step", "get", rest @ ..] => step::get(rest),
        _ => Err(Failure::Usage),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Usage) => {
            eprint!("invalid arguments\n\n{}", usage());
            ExitCode::from(2)
        }
        Err(Failure::Message(m)) => {
            eprintln!("error: {m}");
            ExitCode::from(1)
        }
    }
}

enum Failure {
    Usage,
    Message(String),
}

impl From<String> for Failure {
    fn from(m: String) -> Self {
        Failure::Message(m)
    }
}

fn schemas_dir() -> PathBuf {
    std::env::var_os("IFCFORGE_SCHEMAS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("schemas"))
}

/// A schema to compile: a registry entry or a plain file.
struct Source {
    path: PathBuf,
    entry: Option<&'static SchemaEntry>,
}

fn locate(arg: &str) -> Result<Source, Failure> {
    let as_path = Path::new(arg);
    if as_path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exp"))
        || as_path.is_file()
    {
        return Ok(Source {
            path: as_path.to_path_buf(),
            entry: None,
        });
    }
    let entry = registry::by_id(arg).ok_or_else(|| {
        format!("'{arg}' is neither a file nor a registry id (see `ifcforge schema list`)")
    })?;
    let path = schemas_dir().join(entry.file_name());
    if !path.is_file() {
        return Err(format!(
            "{} not found: run scripts/fetch-schemas.sh {}",
            path.display(),
            entry.id
        )
        .into());
    }
    Ok(Source {
        path,
        entry: Some(entry),
    })
}

/// Splits `--lenient`, `--pretty`, `-o X` and one positional argument.
struct Args<'a> {
    positional: Option<&'a str>,
    output: Option<PathBuf>,
    pretty: bool,
    lenient: bool,
    schema: Option<&'a str>,
}

fn parse_args<'a>(args: &[&'a str]) -> Result<Args<'a>, Failure> {
    let mut out = Args {
        positional: None,
        output: None,
        pretty: false,
        lenient: false,
        schema: None,
    };
    let mut it = args.iter();
    while let Some(&a) = it.next() {
        match a {
            "-o" | "--output" => out.output = Some(PathBuf::from(it.next().ok_or(Failure::Usage)?)),
            "--pretty" => out.pretty = true,
            "--lenient" => out.lenient = true,
            "--schema" => out.schema = Some(*it.next().ok_or(Failure::Usage)?),
            _ if out.positional.is_none() && !a.starts_with('-') => out.positional = Some(a),
            _ => return Err(Failure::Usage),
        }
    }
    Ok(out)
}

struct Compiled {
    ir: SchemaIr,
    warnings: Vec<String>,
    read_ms: f64,
    parse_ms: f64,
    compile_ms: f64,
    bytes: usize,
}

fn compile(
    source: &Source,
    force_lenient: bool,
    schema: Option<&str>,
) -> Result<Compiled, Failure> {
    let path = &source.path;
    let options = ParseOptions {
        lenient: force_lenient || source.entry.is_some_and(|e| e.lenient),
    };
    let t0 = Instant::now();
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let t1 = Instant::now();
    let parsed = ifcforge_express::parse_with(&text, options)
        .map_err(|e| format!("{}:{}", path.display(), e.display_with(&text)))?;
    let t2 = Instant::now();
    let name = match schema {
        Some(n) => n.to_owned(),
        None => ifcforge_schema::top_level_schema(&parsed.syntax)
            .map_err(|e| format!("{}: {}", path.display(), e.display_with(&text)))?,
    };
    let at = |span: ifcforge_express::Span, message: &str| {
        let pos = ifcforge_express::LineIndex::new(&text).line_col(span.start);
        format!("{}:{pos}: {message}", path.display())
    };
    let (ir, semantic) = ifcforge_schema::compile_in(&parsed.syntax, &name, options.lenient)
        .map_err(|diags| {
            diags
                .iter()
                .map(|d| at(d.span, &d.message))
                .collect::<Vec<_>>()
                .join("\n")
        })?;
    let t3 = Instant::now();
    let mut all: Vec<_> = parsed
        .warnings
        .iter()
        .map(|w| (w.span, w.message.as_str()))
        .chain(semantic.iter().map(|d| (d.span, d.message.as_str())))
        .collect();
    all.sort_by_key(|(span, _)| span.start);
    let warnings = all.into_iter().map(|(span, m)| at(span, m)).collect();
    let ms = |a: Instant, b: Instant| (b - a).as_secs_f64() * 1000.0;
    Ok(Compiled {
        ir,
        warnings,
        read_ms: ms(t0, t1),
        parse_ms: ms(t1, t2),
        compile_ms: ms(t2, t3),
        bytes: text.len(),
    })
}

fn write_json(ir: &SchemaIr, path: &Path, pretty: bool) -> Result<(), Failure> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let json = if pretty {
        ir.to_json_pretty()
    } else {
        ir.to_json()
    };
    std::fs::write(path, json).map_err(|e| format!("{}: {e}", path.display()).into())
}

fn schema_list() -> Result<(), Failure> {
    let dir = schemas_dir();
    println!(
        "{:<24} {:<12} {:<5} {:<9} RELEASE",
        "ID", "STATUS", "LOCAL", "NOTE"
    );
    for e in registry::registry() {
        let local = if dir.join(e.file_name()).is_file() {
            "yes"
        } else {
            "no"
        };
        let note = if e.lenient { "lenient" } else { "" };
        println!(
            "{:<24} {:<12} {:<4}  {:<9} {}",
            e.id,
            e.status.as_str(),
            local,
            note,
            e.release
        );
    }
    Ok(())
}

fn schema_resolve(name: &str) -> Result<(), Failure> {
    match registry::resolve_file_schema(name) {
        Some((e, Match::Exact)) => {
            println!("{name} -> {} ({}, {})", e.id, e.release, e.status.as_str())
        }
        Some((e, Match::Approximate)) => println!(
            "{name} -> {} ({}) [approximate: the EXPRESS schema of {name} was never published]",
            e.id, e.release
        ),
        None => return Err(format!("no known schema for FILE_SCHEMA '{name}'").into()),
    }
    Ok(())
}

fn schema_compile(args: &[&str]) -> Result<(), Failure> {
    let a = parse_args(args)?;
    let source = locate(a.positional.ok_or(Failure::Usage)?)?;
    let c = compile(&source, a.lenient, a.schema)?;
    for w in &c.warnings {
        eprintln!("warning: {w}");
    }
    match a.output {
        Some(path) => {
            write_json(&c.ir, &path, a.pretty)?;
            eprintln!(
                "{}: {} entities, {} types -> {}",
                c.ir.name,
                c.ir.entities.len(),
                c.ir.types.len(),
                path.display()
            );
        }
        None => println!(
            "{}",
            if a.pretty {
                c.ir.to_json_pretty()
            } else {
                c.ir.to_json()
            }
        ),
    }
    Ok(())
}

fn schema_compile_all(args: &[&str]) -> Result<(), Failure> {
    let a = parse_args(args)?;
    if a.positional.is_some() {
        return Err(Failure::Usage);
    }
    let out_dir = a.output.unwrap_or_else(|| schemas_dir().join("ir"));
    let (mut ok, mut failed, mut missing) = (0, 0, 0);
    for e in registry::registry() {
        let path = schemas_dir().join(e.file_name());
        if !path.is_file() {
            missing += 1;
            continue;
        }
        let source = Source {
            path,
            entry: Some(e),
        };
        match compile(&source, false, None) {
            Ok(c) => {
                write_json(&c.ir, &out_dir.join(format!("{}.json", e.id)), a.pretty)?;
                println!(
                    "{:<24} {:>4} entities {:>4} types {:>7.2} ms{}",
                    e.id,
                    c.ir.entities.len(),
                    c.ir.types.len(),
                    c.read_ms + c.parse_ms + c.compile_ms,
                    if c.warnings.is_empty() {
                        String::new()
                    } else {
                        format!("  ({} warnings)", c.warnings.len())
                    }
                );
                ok += 1;
            }
            Err(Failure::Message(m)) => {
                println!("{:<24} FAILED", e.id);
                eprintln!("{m}");
                failed += 1;
            }
            Err(Failure::Usage) => unreachable!(),
        }
    }
    println!(
        "{ok} compiled, {failed} failed, {missing} not downloaded -> {}",
        out_dir.display()
    );
    if failed > 0 {
        return Err(format!("{failed} schemas failed").into());
    }
    Ok(())
}

fn schema_info(args: &[&str]) -> Result<(), Failure> {
    let a = parse_args(args)?;
    if a.output.is_some() || a.pretty {
        return Err(Failure::Usage);
    }
    let source = locate(a.positional.ok_or(Failure::Usage)?)?;
    let c = compile(&source, a.lenient, a.schema)?;
    let ir = &c.ir;
    let attrs: usize = ir.entities.iter().map(|e| e.explicit.len()).sum();
    let abstract_count = ir.entities.iter().filter(|e| e.is_abstract).count();
    let max_layout = ir
        .entities
        .iter()
        .map(|e| e.layout.len())
        .max()
        .unwrap_or(0);
    let (mut enums, mut selects, mut aliases) = (0, 0, 0);
    for ty in &ir.types {
        match ty.underlying {
            Underlying::Enumeration { .. } => enums += 1,
            Underlying::Select { .. } => selects += 1,
            Underlying::Alias { .. } => aliases += 1,
        }
    }
    println!("schema        {}", ir.name);
    if let Some(e) = source.entry {
        println!("release       {} ({})", e.release, e.status.as_str());
    }
    println!(
        "source        {} ({:.0} KiB)",
        source.path.display(),
        c.bytes as f64 / 1024.0
    );
    println!(
        "entities      {} ({abstract_count} abstract)",
        ir.entities.len()
    );
    println!("  explicit attributes declared  {attrs}");
    println!("  longest Part 21 layout        {max_layout}");
    println!(
        "types         {} ({aliases} defined, {enums} enumerations, {selects} selects)",
        ir.types.len()
    );
    println!("functions     {}", ir.functions.len());
    println!("rules         {}", ir.rules.len());
    println!(
        "IR (JSON)     {:.0} KiB",
        ir.to_json().len() as f64 / 1024.0
    );
    println!(
        "timings       read {:.2} ms, parse {:.2} ms, resolve {:.2} ms",
        c.read_ms, c.parse_ms, c.compile_ms
    );
    if !c.warnings.is_empty() {
        println!("warnings      {} (lenient mode)", c.warnings.len());
        for w in &c.warnings {
            println!("  {w}");
        }
    }
    Ok(())
}

fn schema_diff(from: &str, to: &str, rest: &[&str]) -> Result<(), Failure> {
    let tables = match rest {
        [] => true,
        ["--no-tables"] => false,
        _ => return Err(Failure::Usage),
    };
    let a = compile(&locate(from)?, false, None)?.ir;
    let b = compile(&locate(to)?, false, None)?.ir;
    let table = if tables {
        match (
            ifcforge_model::migrate::Generation::of(&a.name),
            ifcforge_model::migrate::Generation::of(&b.name),
        ) {
            (Some(x), Some(y)) => ifcforge_model::migrate::table::builtin(x, y),
            _ => None,
        }
    } else {
        None
    };
    let table = table.unwrap_or_default();
    let changes = ifcforge_model::migrate::compare(&a, &b, &table);
    println!(
        "{} -> {}{}: {} changes",
        a.name,
        b.name,
        if table.name.is_empty() {
            String::new()
        } else {
            format!(" (table {})", table.name)
        },
        changes.len()
    );
    for c in &changes {
        let mut line = c.line();
        if let Some(i) = line.rfind(" (0x") {
            line.truncate(i);
        }
        println!("{}{line}", if c.loss { "  LOSS " } else { "       " });
    }
    Ok(())
}
