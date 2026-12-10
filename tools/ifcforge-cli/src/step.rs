// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! `ifcforge step ...`: reading Part 21 files.

use std::time::Instant;

use ifcforge_schema::SchemaIr;
use ifcforge_schema::registry::{self, Match};
use ifcforge_step::{
    COMPLEX, Diagnostics, FileSource, InstanceBody, ReadOptions, Severity, StepFile, Value,
    validate,
};

use crate::{Failure, compile, locate};

struct StepArgs<'a> {
    file: &'a str,
    strict: bool,
    schema: Option<&'a str>,
    max: usize,
    rules: bool,
    /// Memory budget of the indexes, in bytes.
    memory: Option<usize>,
}

fn step_args<'a>(args: &[&'a str]) -> Result<StepArgs<'a>, Failure> {
    let mut out = StepArgs {
        file: "",
        strict: false,
        schema: None,
        max: 50,
        rules: false,
        memory: None,
    };
    let mut it = args.iter();
    while let Some(&a) = it.next() {
        match a {
            "--strict" => out.strict = true,
            "--rules" => out.rules = true,
            "--schema" => out.schema = Some(it.next().ok_or(Failure::Usage)?),
            "--memory" => {
                let mib: usize = it
                    .next()
                    .and_then(|n| n.parse().ok())
                    .ok_or(Failure::Usage)?;
                out.memory = Some(mib.saturating_mul(1 << 20));
            }
            "--max" => {
                out.max = it
                    .next()
                    .and_then(|n| n.parse().ok())
                    .ok_or(Failure::Usage)?
            }
            _ if a.starts_with('-') => return Err(Failure::Usage),
            _ if out.file.is_empty() => out.file = a,
            _ => return Err(Failure::Usage),
        }
    }
    if out.file.is_empty() {
        return Err(Failure::Usage);
    }
    Ok(out)
}

fn open(a: &StepArgs<'_>) -> Result<(StepFile<FileSource>, f64), Failure> {
    let t0 = Instant::now();
    let source = FileSource::open(a.file).map_err(|e| format!("{}: {e}", a.file))?;
    let f = StepFile::open(
        source,
        ReadOptions {
            strict: a.strict,
            // Half for the instance index, half for the reverse index of
            // the rules.
            memory_budget: a.memory.map(|m| m / 2),
            ..ReadOptions::default()
        },
    )
    .map_err(|e| format!("{}: {e}", a.file))?;
    Ok((f, t0.elapsed().as_secs_f64()))
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn print_diagnostics(d: &Diagnostics, max: usize) {
    for x in d.list.iter().take(max) {
        println!("  {x}");
    }
    let hidden = d.errors + d.warnings - d.list.len().min(max) as u64;
    if hidden > 0 {
        println!("  ... and {hidden} more");
    }
}

pub(crate) fn info(args: &[&str]) -> Result<(), Failure> {
    let a = step_args(args)?;
    let (f, secs) = open(&a)?;
    let size = ifcforge_step::ByteSource::len(f.source());
    let h = &f.header;
    println!("file          {} ({:.1} MiB)", a.file, mib(size));
    println!(
        "edition       {} (implementation level {})",
        h.edition().map_or("?".into(), |e| e.to_string()),
        h.implementation_level().unwrap_or("?")
    );
    if let Some(n) = h.name() {
        println!("name          {n}");
    }
    if let Some(t) = h.time_stamp() {
        println!("time stamp    {t}");
    }
    if let Some(s) = h.originating_system().filter(|s| !s.is_empty()) {
        println!("system        {s}");
    }
    if let Some(p) = h.preprocessor_version().filter(|s| !s.is_empty()) {
        println!("preprocessor  {p}");
    }
    for d in h.description() {
        println!("description   {d}");
    }
    for s in h.schemas() {
        let resolved = match registry::resolve_file_schema(s) {
            Some((e, Match::Exact)) => e.id.to_string(),
            Some((e, Match::Approximate)) => format!("{} (approximate)", e.id),
            None => "unknown schema".into(),
        };
        println!("schema        {s} -> {resolved}");
    }
    println!(
        "sections      {} DATA, {} ANCHOR entries, {} REFERENCE entries, {} SIGNATURE",
        f.sections.len(),
        f.anchors.len(),
        f.references.len(),
        f.signatures.len()
    );
    let counts = f.counts();
    let complex = counts.last().copied().unwrap_or(0);
    println!(
        "instances     {} ({} types, {} complex)",
        f.len(),
        f.type_names().len(),
        complex
    );
    println!(
        "index         {:.1} MiB in memory, {:.1} MiB spilled",
        mib(f.index_bytes() as u64),
        mib(f.spilled_bytes())
    );
    println!(
        "scan          {:.0} ms, {:.0} MiB/s",
        secs * 1000.0,
        mib(size) / secs.max(1e-9)
    );
    let mut by_type: Vec<(u64, &str)> = counts
        .iter()
        .zip(f.type_names())
        .map(|(&c, n)| (c, n.as_str()))
        .collect();
    by_type.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    println!("most frequent types:");
    for (c, n) in by_type.iter().take(15) {
        println!("  {c:>10}  {n}");
    }
    if f.diagnostics.errors + f.diagnostics.warnings > 0 {
        println!(
            "diagnostics   {} errors, {} warnings",
            f.diagnostics.errors, f.diagnostics.warnings
        );
        print_diagnostics(&f.diagnostics, a.max);
    }
    Ok(())
}

/// The schema of a file: `--schema`, or its FILE_SCHEMA in the registry.
fn schema_for(a: &StepArgs<'_>, f: &StepFile<FileSource>) -> Result<(SchemaIr, String), Failure> {
    let id = match a.schema {
        Some(s) => s.to_owned(),
        None => {
            let names = f.header.schemas();
            let name = names
                .first()
                .ok_or_else(|| "the file declares no schema; use --schema".to_owned())?;
            match registry::resolve_file_schema(name) {
                Some((e, _)) => e.id.to_owned(),
                None => {
                    return Err(format!("unknown schema '{name}'; use --schema").into());
                }
            }
        }
    };
    let source = locate(&id)?;
    let compiled = compile(&source, false, None)?;
    Ok((compiled.ir, id))
}

pub(crate) fn check(args: &[&str]) -> Result<(), Failure> {
    let a = step_args(args)?;
    let (f, scan) = open(&a)?;
    let t0 = Instant::now();
    let (ir, id) = schema_for(&a, &f)?;
    let schema_secs = t0.elapsed().as_secs_f64();
    let t1 = Instant::now();
    let v = validate(&f, &ir).map_err(|e| format!("{}: {e}", a.file))?;
    let check_secs = t1.elapsed().as_secs_f64();
    let size = ifcforge_step::ByteSource::len(f.source());
    println!(
        "file          {} ({:.1} MiB, {} instances)",
        a.file,
        mib(size),
        f.len()
    );
    println!("schema        {id}");
    println!(
        "timings       scan {:.0} ms, schema {:.0} ms, check {:.0} ms ({:.0} MiB/s)",
        scan * 1000.0,
        schema_secs * 1000.0,
        check_secs * 1000.0,
        mib(size) / check_secs.max(1e-9)
    );
    let errors = f.diagnostics.errors + v.diagnostics.errors;
    let warnings = f.diagnostics.warnings + v.diagnostics.warnings;
    for (t, n) in &v.unknown_types {
        println!("  error: {n} instances of {t}, which {id} does not define");
    }
    print_diagnostics(&f.diagnostics, a.max);
    print_diagnostics(&v.diagnostics, a.max);
    let unknown: u64 = v.unknown_types.iter().map(|(_, n)| n).sum();
    let mut failed_rules = 0;
    if a.rules {
        let t2 = Instant::now();
        let options = ifcforge_eval::RuleOptions {
            max_failures: a.max,
            memory_budget: a.memory.map(|m| m / 2),
            ..Default::default()
        };
        let r = ifcforge_eval::check_rules(&f, &ir, &options)
            .map_err(|e| format!("{}: {e}", a.file))?;
        let secs = t2.elapsed().as_secs_f64();
        println!(
            "rules         {} evaluations on {} instances in {:.0} ms",
            r.evaluations,
            r.instances,
            secs * 1000.0
        );
        for x in &r.failures {
            println!("  error: {x}");
        }
        let hidden = r.violations + r.errors - r.failures.len() as u64;
        if hidden > 0 {
            println!("  ... and {hidden} more");
        }
        println!(
            "              {} unknown (satisfied), {} violated, {} not evaluable",
            r.unknown, r.violations, r.errors
        );
        failed_rules = r.violations + r.errors;
    }
    println!(
        "result        {} errors, {} warnings, {} instances of unknown types{}",
        errors,
        warnings,
        unknown,
        if a.rules {
            format!(", {failed_rules} rule failures")
        } else {
            String::new()
        }
    );
    if errors + unknown + failed_rules > 0 {
        return Err(Failure::Message("the file is not valid".into()));
    }
    Ok(())
}

fn write_value(out: &mut String, v: &Value) {
    use std::fmt::Write;
    match v {
        Value::Null => out.push('$'),
        Value::Derived => out.push('*'),
        Value::Integer(i) => {
            let _ = write!(out, "{i}");
        }
        Value::Real(r) => {
            let _ = write!(out, "{r:?}");
        }
        Value::String(s) => {
            let _ = write!(out, "{s:?}");
        }
        Value::Binary(b) => {
            let _ = write!(out, "<{} bits>", b.bits);
        }
        Value::Enumeration(e) => {
            let _ = write!(out, ".{e}.");
        }
        Value::Ref(n) => {
            let _ = write!(out, "#{n}");
        }
        Value::ConstantRef(n) => {
            let _ = write!(out, "#{n}");
        }
        Value::ValueRef(n) => {
            let _ = write!(out, "@{n}");
        }
        Value::ConstantValueRef(n) => {
            let _ = write!(out, "@{n}");
        }
        Value::Typed(t, inner) => {
            out.push_str(t);
            out.push('(');
            write_value(out, inner);
            out.push(')');
        }
        Value::List(items) => {
            out.push('(');
            for (i, x) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_value(out, x);
            }
            out.push(')');
        }
    }
}

pub(crate) fn get(args: &[&str]) -> Result<(), Failure> {
    let (target, rest): (Vec<&str>, Vec<&str>) = args.iter().partition(|a| a.starts_with('#'));
    let [target] = target.as_slice() else {
        return Err(Failure::Usage);
    };
    let id: u64 = target[1..].parse().map_err(|_| Failure::Usage)?;
    let a = step_args(&rest)?;
    let (f, _) = open(&a)?;
    let inst = f
        .get(id)
        .ok_or_else(|| format!("#{id} is not in the file"))?
        .map_err(|e| format!("#{id}: {}", e.message))?;
    // Attribute names when the schema is at hand.
    let ir = schema_for(&a, &f).ok().map(|(ir, _)| ir);
    let pos = f.position(id).unwrap_or(0);
    let kind = if f.type_index(pos) == COMPLEX {
        "complex instance"
    } else {
        "instance"
    };
    println!("#{id} ({kind})");
    for r in inst.body.records() {
        println!("{}", r.name);
        let names: Vec<String> = match (&ir, &inst.body) {
            (Some(ir), InstanceBody::Simple(_)) => ir
                .entity_by_name(&r.name)
                .map(|e| e.layout.iter().map(|s| s.name.clone()).collect())
                .unwrap_or_default(),
            (Some(ir), InstanceBody::Complex(_)) => ir
                .entity_by_name(&r.name)
                .map(|e| {
                    e.explicit
                        .iter()
                        .filter(|x| x.redeclares.is_none())
                        .map(|x| x.name.clone())
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        for (i, v) in r.params.iter().enumerate() {
            let mut s = String::new();
            write_value(&mut s, v);
            let name = names.get(i).map_or(format!("[{i}]"), Clone::clone);
            println!("  {name:<28} {s}");
        }
    }
    for w in &inst.warnings {
        println!("  {:?}: {}", Severity::Warning, w.message);
    }
    Ok(())
}
