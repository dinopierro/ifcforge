// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Migration tables: the changes between two generations of a schema that
//! cannot be deduced from the schemas themselves (renamed entities and
//! attributes, enumeration items that moved, values to give to new
//! mandatory attributes, entities to fall back to). One rule per line:
//!
//! ```text
//! entity    IfcOld IfcNew                    instances of IfcOld become IfcNew
//! attribute IfcEntity.Old New                Old (in IfcEntity and its subtypes) becomes New
//! type      IfcOld IfcNew                    a defined type renamed (typed values in SELECTs)
//! enum      IfcTypeEnum.OLD NEW              an item replaced (IfcTypeEnum: the source type, or *)
//! default   IfcEntity.Attr VALUE             a value for an attribute left unset: a Part 21
//!                                            literal ($ .ITEM. 'text' 1 1.5 .T.) or
//!                                            first:IfcEntity (the first instance of it)
//! string    IfcEntity.Attr OLD NEW           a string value replaced
//! fallback  IfcAncestor IfcTarget            entities below IfcAncestor with no counterpart
//!                                            become IfcTarget
//! name-into IfcEntity Attr                   when an entity falls back or is generalized, its
//!                                            name goes into Attr (if unset)
//! inline    IfcEntity Attr                   references to IfcEntity are replaced by the
//!                                            elements of its Attr
//! wrap      IfcEntity.Attr IfcWrapper Attr2  elements of IfcEntity.Attr that do not fit are
//!                                            put in a new IfcWrapper (in its Attr2)
//! transform IfcEntity NAME                   a built-in conversion (see transforms.rs)
//! absorbed  IfcEntity                        removed, its data being written into the
//!                                            values that reference it (by a conversion)
//! specialize IfcAncestor                     instances below IfcAncestor typed by an IfcXType
//!                                            (IfcRelDefinesByType) become IfcX when the target
//!                                            has it below the entity they would become
//! wider     IfcType IfcWider                 a string too long for IfcType (a width the target
//!                                            adds) becomes IfcWider where a SELECT allows it
//! adjust    IfcEntity NAME                   a built-in correction of the converted
//!                                            instances of IfcEntity and its subtypes (see
//!                                            transforms.rs); several may apply
//! attribute-into IfcEntity.Attr Pset.Prop IfcType  a deprecated attribute whose value goes
//!                                            into a property of a property set of the
//!                                            instance (with `adjust` attribute-moves on
//!                                            IfcEntity and IfcPropertySet)
//! unset     IfcEntity.Attr                   a deprecated attribute (of IfcEntity and its
//!                                            subtypes) left unset
//! property  Pset_Old.Prop Pset_New           a property of a standard property set that moved
//!                                            to another one (with `adjust IfcPropertySet
//!                                            property-moves`)
//! property-type Pset.Prop IfcOld IfcNew     a property of a standard property set whose
//!                                            value type changed: an IfcOld value becomes
//!                                            IfcNew when it meets the type's rules
//! property-name Pset.Prop NewName            a property of a standard property set that was
//!                                            renamed (unless the set has NewName already)
//!                                            (both with `adjust` standard-properties on the
//!                                            IfcProperty entities)
//! ```
//!
//! Names are case-insensitive; `#` starts a comment.

use std::collections::HashMap;

use ifcforge_step::Value;

/// A parsed table (rules keyed by upper-case names).
#[derive(Debug, Clone, Default)]
pub struct Table {
    /// The file it was read from, for the report.
    pub name: String,
    pub entities: HashMap<String, String>,
    /// (entity, old attribute) → new attribute.
    pub attributes: Vec<(String, String, String)>,
    pub types: HashMap<String, String>,
    /// (source type or `*`, item) → new item.
    pub items: HashMap<(String, String), String>,
    pub defaults: Vec<(String, String, Default)>,
    pub strings: Vec<(String, String, String, String)>,
    pub fallbacks: Vec<(String, String)>,
    pub name_into: Vec<(String, String)>,
    pub inline: HashMap<String, String>,
    pub wraps: Vec<(String, String, String, String)>,
    pub transforms: HashMap<String, String>,
    pub absorbed: Vec<String>,
    pub specialize: Vec<String>,
    /// Defined type → the wider one for strings that do not fit.
    pub wider: HashMap<String, String>,
    /// Entity → built-in corrections, in order.
    pub adjust: HashMap<String, Vec<String>>,
    /// (property set, property, property set it moved to), names as
    /// written.
    pub moves: Vec<(String, String, String)>,
    /// (property set, property, old value type, new value type):
    /// standard properties whose value type changed.
    pub retypes: Vec<(String, String, String, String)>,
    /// (property set, property, new name): standard properties renamed.
    pub prop_renames: Vec<(String, String, String)>,
    /// (entity, attribute) left unset.
    pub unsets: Vec<(String, String)>,
    /// (entity, attribute, property set, property, value type): values of
    /// deprecated attributes that become properties.
    pub into_psets: Vec<(String, String, String, String, String)>,
}

/// A default value.
#[derive(Debug, Clone, PartialEq)]
pub enum Default {
    Value(Value),
    /// The first instance of an entity (or `$` if none).
    First(String),
}

fn up(s: &str) -> String {
    s.to_ascii_uppercase()
}

fn split_dot(s: &str, line: usize) -> Result<(String, String), String> {
    s.split_once('.')
        .map(|(a, b)| (up(a), up(b)))
        .ok_or_else(|| format!("line {line}: expected Entity.Attribute, got '{s}'"))
}

/// A Part 21 literal: `$`, `.ITEM.`, `'text'`, integers, reals.
pub fn literal(s: &str) -> Option<Value> {
    let s = s.trim();
    if s == "$" {
        return Some(Value::Null);
    }
    if s.len() >= 2 && s.starts_with('.') && s.ends_with('.') {
        return Some(Value::Enumeration(up(&s[1..s.len() - 1])));
    }
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        return Some(Value::String(s[1..s.len() - 1].replace("''", "'")));
    }
    if let Ok(i) = s.parse::<i64>() {
        return Some(Value::Integer(i));
    }
    s.parse::<f64>().ok().map(Value::Real)
}

impl Table {
    /// Parses a table; errors name the line.
    pub fn parse(name: &str, text: &str) -> Result<Table, String> {
        let mut t = Table {
            name: name.to_string(),
            ..Table::default()
        };
        for (k, raw) in text.lines().enumerate() {
            let n = k + 1;
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            // A quoted string may hold spaces: split on whitespace outside quotes.
            let mut words = Vec::new();
            let mut cur = String::new();
            let mut quoted = false;
            for c in line.chars() {
                if c == '\'' {
                    quoted = !quoted;
                    cur.push(c);
                } else if c.is_whitespace() && !quoted {
                    if !cur.is_empty() {
                        words.push(std::mem::take(&mut cur));
                    }
                } else {
                    cur.push(c);
                }
            }
            if !cur.is_empty() {
                words.push(cur);
            }
            let w: Vec<&str> = words.iter().map(String::as_str).collect();
            let bad = || format!("{name} line {n}: cannot read '{line}'");
            match w.as_slice() {
                ["entity", a, b] => {
                    t.entities.insert(up(a), up(b));
                }
                ["attribute", ea, b] => {
                    let (e, a) = split_dot(ea, n)?;
                    t.attributes.push((e, a, up(b)));
                }
                ["type", a, b] => {
                    t.types.insert(up(a), up(b));
                }
                ["enum", ti, b] => {
                    let (ty, item) = split_dot(ti, n)?;
                    t.items.insert((ty, item), up(b));
                }
                ["default", ea, v] => {
                    let (e, a) = split_dot(ea, n)?;
                    let d = match v.strip_prefix("first:") {
                        Some(ent) => Default::First(up(ent)),
                        None => Default::Value(literal(v).ok_or_else(bad)?),
                    };
                    t.defaults.push((e, a, d));
                }
                ["string", ea, old, new] => {
                    let (e, a) = split_dot(ea, n)?;
                    t.strings.push((e, a, old.to_string(), new.to_string()));
                }
                ["fallback", a, b] => t.fallbacks.push((up(a), up(b))),
                ["name-into", e, a] => t.name_into.push((up(e), up(a))),
                ["inline", e, a] => {
                    t.inline.insert(up(e), up(a));
                }
                ["wrap", ea, wrapper, inner] => {
                    let (e, a) = split_dot(ea, n)?;
                    t.wraps.push((e, a, up(wrapper), up(inner)));
                }
                ["absorbed", e] => t.absorbed.push(up(e)),
                ["transform", e, what] => {
                    t.transforms.insert(up(e), what.to_ascii_lowercase());
                }
                ["specialize", e] => t.specialize.push(up(e)),
                ["wider", a, b] => {
                    t.wider.insert(up(a), up(b));
                }
                ["attribute-into", from, to, ty] => {
                    let (Some((e, a)), Some((pset, prop))) =
                        (from.split_once('.'), to.split_once('.'))
                    else {
                        return Err(format!(
                            "{name}:{n}: expected IfcEntity.Attr Pset.Prop IfcType"
                        ));
                    };
                    t.into_psets.push((
                        up(e),
                        a.to_string(),
                        pset.to_string(),
                        prop.to_string(),
                        up(ty),
                    ));
                }
                ["unset", from] => {
                    let Some((e, a)) = from.split_once('.') else {
                        return Err(format!("{name}:{n}: expected IfcEntity.Attr"));
                    };
                    t.unsets.push((e.to_string(), a.to_string()));
                }
                ["property", from, to] => {
                    let Some((pset, prop)) = from.split_once('.') else {
                        return Err(format!("{name}:{n}: expected Pset.Property"));
                    };
                    t.moves
                        .push((pset.to_string(), prop.to_string(), to.to_string()));
                }
                ["property-type", from, old, new] => {
                    let Some((pset, prop)) = from.split_once('.') else {
                        return Err(format!("{name}:{n}: expected Pset.Property"));
                    };
                    t.retypes
                        .push((pset.to_string(), prop.to_string(), up(old), up(new)));
                }
                ["property-name", from, to] => {
                    let Some((pset, prop)) = from.split_once('.') else {
                        return Err(format!("{name}:{n}: expected Pset.Property"));
                    };
                    t.prop_renames
                        .push((pset.to_string(), prop.to_string(), to.to_string()));
                }
                ["adjust", e, what] => {
                    t.adjust
                        .entry(up(e))
                        .or_default()
                        .push(what.to_ascii_lowercase());
                }
                _ => return Err(bad()),
            }
        }
        Ok(t)
    }
}

/// A generation of IFC schemas, between which the tables convert.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Generation {
    /// IFC2x2 and the versions before it (IFC1.5.1, IFC2.0, IFC2x).
    Ifc2x2,
    Ifc2x3,
    /// IFC4, with IFC4.1 and IFC4.2.
    Ifc4,
    Ifc4x3,
    Ifc4x4,
}

impl Generation {
    /// Every generation, oldest first.
    pub const ALL: [Generation; 5] = [
        Generation::Ifc2x2,
        Generation::Ifc2x3,
        Generation::Ifc4,
        Generation::Ifc4x3,
        Generation::Ifc4x4,
    ];

    /// The generation of a schema, from its name (`IFC2X3`, `IFC4X3_ADD2`).
    pub fn of(schema: &str) -> Option<Generation> {
        let s = up(schema);
        if s.starts_with("IFC4X4") {
            Some(Generation::Ifc4x4)
        } else if s.starts_with("IFC4X3") {
            Some(Generation::Ifc4x3)
        } else if s.starts_with("IFC4") || s.starts_with("IFC2X4") {
            Some(Generation::Ifc4)
        } else if s.starts_with("IFC2X3") {
            Some(Generation::Ifc2x3)
        } else if s.starts_with("IFC2X") || s.starts_with("IFC1") || s.starts_with("IFC20") {
            Some(Generation::Ifc2x2)
        } else {
            None
        }
    }

    /// The registry id of the schema used between generations.
    pub fn canonical(self) -> &'static str {
        match self {
            Generation::Ifc2x2 => "IFC2X2_ADD1",
            Generation::Ifc2x3 => "IFC2X3_TC1",
            Generation::Ifc4 => "IFC4_ADD2_TC1",
            Generation::Ifc4x3 => "IFC4X3_ADD2",
            Generation::Ifc4x4 => "IFC4X4_PREVIEW",
        }
    }

    /// The short name of the generation (`IFC4X3`).
    pub fn label(self) -> &'static str {
        match self {
            Generation::Ifc2x2 => "IFC2X2",
            Generation::Ifc2x3 => "IFC2X3",
            Generation::Ifc4 => "IFC4",
            Generation::Ifc4x3 => "IFC4X3",
            Generation::Ifc4x4 => "IFC4X4",
        }
    }
}

/// Tables from the canonical schema of a generation down to an earlier
/// version of it that differs from it otherwise than by what the schemas
/// say: (generation, registry ids, table name).
pub(crate) const BELOW: &[(Generation, &[&str], &str)] =
    &[(Generation::Ifc2x2, &["IFC2X", "IFC2X_ADD1"], "IFC2X2-IFC2X")];

/// The built-in table named `name` (`IFC2X2-IFC2X`).
pub fn builtin_named(name: &str) -> Option<Table> {
    let (name, text) = TABLES.iter().find(|(n, _)| *n == name)?;
    Table::parse(name, text).ok()
}

const TABLES: &[(&str, &str)] = &[
    (
        "IFC2X2-IFC2X",
        include_str!("../../migrations/IFC2X2-IFC2X.txt"),
    ),
    (
        "IFC2X2-IFC2X3",
        include_str!("../../migrations/IFC2X2-IFC2X3.txt"),
    ),
    (
        "IFC2X3-IFC2X2",
        include_str!("../../migrations/IFC2X3-IFC2X2.txt"),
    ),
    (
        "IFC2X3-IFC4",
        include_str!("../../migrations/IFC2X3-IFC4.txt"),
    ),
    (
        "IFC4-IFC2X3",
        include_str!("../../migrations/IFC4-IFC2X3.txt"),
    ),
    (
        "IFC4-IFC4X3",
        include_str!("../../migrations/IFC4-IFC4X3.txt"),
    ),
    (
        "IFC4X3-IFC4",
        include_str!("../../migrations/IFC4X3-IFC4.txt"),
    ),
    (
        "IFC4X4-IFC4X3",
        include_str!("../../migrations/IFC4X4-IFC4X3.txt"),
    ),
];

/// The built-in table from one generation to the next one.
pub fn builtin(from: Generation, to: Generation) -> Option<Table> {
    let key = format!("{}-{}", from.label(), to.label());
    let (name, text) = TABLES.iter().find(|(n, _)| *n == key)?;
    // The built-in tables are checked by the tests: a parse error is a bug.
    Table::parse(name, text).ok()
}

/// Every built-in table, parsed, with its name (for the tests).
pub fn builtin_tables() -> Vec<Result<Table, String>> {
    TABLES.iter().map(|(n, t)| Table::parse(n, t)).collect()
}
