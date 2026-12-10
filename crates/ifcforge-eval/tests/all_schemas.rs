// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Runs every rule, function and derived attribute of every registered
//! schema on generated populations: one instance of each instantiable
//! entity per variant, with values of the declared types (different numbers,
//! items, select leaves and unset optional attributes in each variant).
//!
//! The values are arbitrary, so rules may be violated; what must never
//! happen is an evaluation that fails because the evaluator does not
//! support something the schema uses. Failures that only data can cause
//! (division by zero, an index out of range, a type mismatch in a function
//! given meaningless values) are counted and printed, not rejected.
//!
//! IFCFORGE_PRINT_ERRORS=1 prints those failures per rule;
//! IFCFORGE_DUMP_POPULATIONS=<dir> writes the generated files.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;

use ifcforge_eval::{Outcome, RuleOptions, check_rules};
use ifcforge_schema::registry::registry;
use ifcforge_schema::{Bound, EntityId, SchemaIr, TypeRef, Underlying, compile_source_with};
use ifcforge_step::{ReadOptions, StepFile};

const VARIANTS: usize = 3;

/// Messages of evaluation errors that data alone can cause.
const DATA_ERRORS: &[&str] = &[
    "division by zero",
    "out of range",
    "steps",
    "nested too deeply",
    "stack",
    "expected a",
    "applied to",
    "needs",
    "is not an",
    "not a number",
    "has no value for",
    "does not exist",
    "only attributes of local instances",
    "indexed assignment",
    "ends without RETURN",
];

struct Generator<'a> {
    ir: &'a SchemaIr,
    /// The partial entities of each generated instance kind: one entity
    /// for a simple instance, a valid combination for a complex one.
    kinds: Vec<Vec<EntityId>>,
    /// Whether each kind is a simple instance (of `kinds[k][0]`).
    simple: Vec<bool>,
    /// Kinds whose instances are of each entity.
    concrete: Vec<Vec<usize>>,
}

impl<'a> Generator<'a> {
    fn new(ir: &'a SchemaIr) -> Self {
        let n = ir.entities.len();
        let usable = |e: &ifcforge_schema::Entity| !e.is_abstract && !e.referenced_only;
        let mut kinds: Vec<Vec<EntityId>> = Vec::new();
        let mut simple = Vec::new();
        for e in ir.entities.iter().filter(|e| usable(e)) {
            if ir.is_instantiable(e.id) {
                kinds.push(vec![e.id]);
                simple.push(true);
            }
        }
        // Complex instances: entities that exist only in combination, and a
        // few combinations of the subtypes under each AND/ANDOR constraint.
        let union = |a: EntityId, b: EntityId| {
            let mut set = ir.supertype_closure(a);
            set.extend(ir.supertype_closure(b));
            set.sort_unstable();
            set.dedup();
            set
        };
        let mut combos: Vec<Vec<EntityId>> = Vec::new();
        for e in ir
            .entities
            .iter()
            .filter(|e| usable(e) && !ir.is_instantiable(e.id))
        {
            let partner = ir
                .entities
                .iter()
                .filter(|f| usable(f) && f.id != e.id)
                .map(|f| union(e.id, f.id))
                .find(|set| ir.check_combination(set).is_ok());
            combos.extend(partner);
        }
        for s in ir
            .entities
            .iter()
            .filter(|s| s.supertype_constraint.is_some())
        {
            let subs: Vec<EntityId> = s
                .subtypes
                .iter()
                .map(|r| r.id)
                .filter(|&x| usable(ir.entity(x)))
                .collect();
            let mut added = 0;
            'pairs: for (i, &a) in subs.iter().enumerate() {
                for &b in &subs[i + 1..] {
                    let set = union(a, b);
                    if ir.check_combination(&set).is_ok() {
                        combos.push(set);
                        added += 1;
                        if added == 3 {
                            break 'pairs;
                        }
                    }
                }
            }
        }
        combos.sort();
        combos.dedup();
        for c in combos {
            kinds.push(c);
            simple.push(false);
        }
        let mut concrete = vec![Vec::new(); n];
        for (k, kind) in kinds.iter().enumerate() {
            let all: Vec<EntityId> = if simple[k] {
                ir.supertype_closure(kind[0])
            } else {
                kind.clone()
            };
            for e in all {
                concrete[e as usize].push(k);
            }
        }
        Self {
            ir,
            kinds,
            simple,
            concrete,
        }
    }

    fn complex_count(&self) -> usize {
        self.simple.iter().filter(|s| !**s).count()
    }

    fn id(k: usize, variant: usize) -> u64 {
        (k * VARIANTS + variant) as u64 + 1
    }

    fn reference(&self, e: EntityId, variant: usize, pick: usize) -> Option<String> {
        let list = &self.concrete[e as usize];
        if list.is_empty() {
            return None;
        }
        let k = list[(pick + variant) % list.len()];
        Some(format!("#{}", Self::id(k, (variant + pick) % VARIANTS)))
    }

    /// A value of `ty`, or `None` when none can be written.
    fn value(&self, ty: &TypeRef, variant: usize, pick: usize, depth: u32) -> Option<String> {
        if depth > 8 {
            return None;
        }
        Some(match ty {
            TypeRef::Integer => ["1", "0", "3"][variant].to_string(),
            TypeRef::Real { .. } | TypeRef::Number => ["1.", "0.", "2.5"][variant].to_string(),
            TypeRef::Boolean => [".T.", ".F.", ".T."][variant].to_string(),
            TypeRef::Logical => [".T.", ".F.", ".U."][variant].to_string(),
            TypeRef::String { width } => {
                let n = match width {
                    Some(w) => match w.width {
                        Bound::Fixed(n) if w.fixed => n.max(0) as usize,
                        Bound::Fixed(n) => (n.max(0) as usize).min(1 + variant),
                        _ => 1 + variant,
                    },
                    None => 1 + variant,
                };
                format!("'{}'", "AB12".chars().cycle().take(n).collect::<String>())
            }
            TypeRef::Binary { .. } => "\"0\"".to_string(),
            TypeRef::Entity { id, .. } => self.reference(*id, variant, pick)?,
            TypeRef::Defined { id, .. } => match &self.ir.defined_type(*id).underlying {
                Underlying::Alias { ty, .. } => self.value(ty, variant, pick, depth + 1)?,
                Underlying::Enumeration { all_items, .. } => {
                    if all_items.is_empty() {
                        return None;
                    }
                    format!(".{}.", all_items[(variant + pick) % all_items.len()])
                }
                Underlying::Select { leaves, .. } => {
                    if leaves.is_empty() {
                        return None;
                    }
                    for k in 0..leaves.len() {
                        let leaf = &leaves[(variant + pick + k) % leaves.len()];
                        let v = match leaf {
                            TypeRef::Defined { name, .. } => self
                                .value(leaf, variant, pick, depth + 1)
                                .map(|v| format!("{}({v})", name.to_ascii_uppercase())),
                            _ => self.value(leaf, variant, pick, depth + 1),
                        };
                        if v.is_some() {
                            return v;
                        }
                    }
                    return None;
                }
            },
            TypeRef::Aggregation(a) => {
                let lo = match a.lower {
                    Bound::Fixed(n) => n,
                    _ => 1,
                };
                let hi = match a.upper {
                    Bound::Fixed(n) => Some(n),
                    _ => None,
                };
                let n = if a.aggregation == ifcforge_express::ast::AggregationKind::Array {
                    hi.map_or(1, |h| h - lo + 1)
                } else {
                    let want = lo.max(1) + variant as i64;
                    hi.map_or(want, |h| want.min(h))
                };
                let n = n.clamp(0, 8) as usize;
                let mut items = Vec::with_capacity(n);
                for k in 0..n {
                    items.push(self.value(&a.element, variant, pick + k, depth + 1)?);
                }
                format!("({})", items.join(","))
            }
            _ => return None,
        })
    }

    fn population(&self) -> String {
        let mut out = String::new();
        for (k, kind) in self.kinds.iter().enumerate() {
            for variant in 0..VARIANTS {
                let id = Self::id(k, variant);
                if self.simple[k] {
                    let e = self.ir.entity(kind[0]);
                    let mut params = Vec::with_capacity(e.layout.len());
                    for (i, slot) in e.layout.iter().enumerate() {
                        params.push(if slot.derived {
                            "*".to_string()
                        } else if slot.optional && variant == 2 {
                            "$".to_string()
                        } else {
                            self.value(&slot.ty, variant, i, 0)
                                .unwrap_or_else(|| "$".to_string())
                        });
                    }
                    let _ = writeln!(
                        out,
                        "#{id}={}({});",
                        e.name.to_ascii_uppercase(),
                        params.join(",")
                    );
                    continue;
                }
                // Partial entities in alphabetical order, each with its own
                // attributes; `*` where an entity of the combination
                // redeclares one as derived.
                let mut parts: Vec<&ifcforge_schema::Entity> =
                    kind.iter().map(|&e| self.ir.entity(e)).collect();
                parts.sort_by_key(|e| e.name.to_ascii_uppercase());
                let mut records = String::new();
                for e in parts {
                    let mut params = Vec::new();
                    for (i, a) in e
                        .explicit
                        .iter()
                        .filter(|a| a.redeclares.is_none())
                        .enumerate()
                    {
                        let derived = kind.iter().any(|&x| {
                            self.ir.entity(x).derived.iter().any(|d| {
                                d.redeclares.as_ref().is_some_and(|o| {
                                    o.entity == e.id && o.attribute.eq_ignore_ascii_case(&a.name)
                                })
                            })
                        });
                        params.push(if derived {
                            "*".to_string()
                        } else if a.optional && variant == 2 {
                            "$".to_string()
                        } else {
                            self.value(&a.ty, variant, i, 0)
                                .unwrap_or_else(|| "$".to_string())
                        });
                    }
                    let _ = write!(
                        records,
                        "{}({})",
                        e.name.to_ascii_uppercase(),
                        params.join(",")
                    );
                }
                let _ = writeln!(out, "#{id}=({records});");
            }
        }
        out
    }
}

/// The message of an evaluation error, without instance names and numbers.
fn shape(message: &str) -> String {
    let mut s = String::new();
    let mut last_digit = false;
    for c in message.chars() {
        if c.is_ascii_digit() {
            if !last_digit {
                s.push('N');
            }
            last_digit = true;
        } else {
            s.push(c);
            last_digit = false;
        }
    }
    s
}

#[test]
fn every_schema_evaluates_its_rules() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let require = std::env::var_os("IFCFORGE_REQUIRE_SCHEMAS").is_some();
    let mut unsupported = Vec::new();
    let mut checked = 0;
    for entry in registry() {
        let Ok(src) = std::fs::read_to_string(dir.join(entry.file_name())) else {
            assert!(
                !require,
                "{} missing: run scripts/fetch-schemas.sh",
                entry.id
            );
            continue;
        };
        let (ir, _) = compile_source_with(&src, entry.parse_options()).unwrap();
        let generator = Generator::new(&ir);
        let data = generator.population();
        let file = format!(
            "ISO-10303-21;HEADER;FILE_DESCRIPTION((''),'2;1');FILE_NAME('','',(''),(''),'','','');\
             FILE_SCHEMA(('{}'));ENDSEC;DATA;\n{data}ENDSEC;END-ISO-10303-21;\n",
            ir.name
        );
        if let Some(out) = std::env::var_os("IFCFORGE_DUMP_POPULATIONS") {
            let _ = std::fs::write(PathBuf::from(out).join(format!("{}.ifc", entry.id)), &file);
        }
        let f = StepFile::open(file.into_bytes(), ReadOptions::default()).unwrap();
        let options = RuleOptions {
            max_failures: usize::MAX,
            ..RuleOptions::default()
        };
        let report = check_rules(&f, &ir, &options).unwrap();
        let mut data_errors: BTreeMap<String, usize> = BTreeMap::new();
        for failure in &report.failures {
            let Outcome::Error(message) = &failure.outcome else {
                continue;
            };
            let key = shape(message);
            if DATA_ERRORS.iter().any(|d| message.contains(d)) {
                *data_errors
                    .entry(format!("{}.{}: {key}", failure.declared_in, failure.rule))
                    .or_default() += 1;
            } else {
                unsupported.push(format!("{}: {failure}", entry.id));
            }
        }
        eprintln!(
            "{:<24} {:>6} instances ({:>3} complex kinds) {:>8} evaluations {:>5} violated {:>4} data errors",
            entry.id,
            report.instances,
            generator.complex_count(),
            report.evaluations,
            report.violations,
            data_errors.values().sum::<usize>()
        );
        if std::env::var_os("IFCFORGE_PRINT_ERRORS").is_some() {
            for (k, n) in &data_errors {
                eprintln!("    {n:>5} {k}");
            }
        }
        checked += 1;
    }
    eprintln!("{checked} of {} schemas", registry().len());
    unsupported.sort();
    unsupported.dedup();
    assert!(
        unsupported.is_empty(),
        "{} evaluations failed:\n{}",
        unsupported.len(),
        unsupported.join("\n")
    );
}
