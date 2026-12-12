// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Property sets, quantities and units (`steps/propertysets_qtys_units.py`,
//! `steps/representation.py`).
//!
//! Two of the property set steps check what the text of the other says
//! ("must be named" checks the entities a set applies to, "must be related
//! to a valid entity type" checks the names of the properties): they are
//! kept as the validation service runs them, so that the outcomes are the
//! same.

use std::collections::HashMap;
use std::rc::Rc;

use serde_json::Value as Json;

use super::{Defs, StepResult, fail, need, none, one, pass};
use crate::pattern::Args;
use crate::runner::Ctx;
use crate::val::Val;

pub(super) fn representation(d: &mut Defs) {
    d.each(
        &["The {representation_id} shape representation has RepresentationType \"{representation_type}\""],
        |ctx, inst, a| {
            let inst = need(inst)?;
            let id = a.text("representation_id");
            let types: Vec<String> = a
                .text("representation_type")
                .split(',')
                .map(|s| s.trim_matches(' ').trim_matches('"').to_string())
                .collect();
            let reps: Vec<Val> = {
                let def = ctx.ifc.attr(inst, "Representation");
                ctx.ifc.attr(&def, "Representations").as_list().unwrap_or(&[]).to_vec()
            };
            let text = |v: Val| v.as_str().map(str::to_string);
            // `condition`: a representation whose identifier is in the
            // given text (a substring test in Python) and whose type is
            // listed; then one whose identifier is exactly the given one.
            let mut valid = false;
            for r in &reps {
                let (rid, rty) = (text(ctx.ifc.attr(r, "RepresentationIdentifier")), text(ctx.ifc.attr(r, "RepresentationType")));
                match &rid {
                    Some(s) => {
                        if id.contains(s.as_str()) && rty.as_ref().is_some_and(|t| types.contains(t)) {
                            valid = true;
                        }
                    }
                    None => return Err("'in <string>' requires string as left operand, not NoneType".into()),
                }
            }
            let condition = valid
                && reps.iter().any(|r| {
                    text(ctx.ifc.attr(r, "RepresentationIdentifier")).as_deref() == Some(id)
                        && text(ctx.ifc.attr(r, "RepresentationType")).is_some_and(|t| types.contains(&t))
                });
            if ctx.step.kind == crate::gherkin::StepKind::Given {
                if condition { one(pass(inst.clone())) } else { none() }
            } else if !condition {
                one(fail(inst.clone(), Some(a.text("representation_type").to_string()), None))
            } else {
                none()
            }
        },
    );
}

pub(super) fn psets(d: &mut Defs) {
    d.each(
        &["The .{inst_type:property_set_or_element_quantity}. attribute .Name. must use standard values [according to the table] '{table}'"],
        standard_name,
    );
    d.each(
        &["Each associated .{inst_type:property_or_physical_quantity}. must be named [according to the table] '{table}'"],
        applicable_entities,
    );
    d.each(
        &["The .{inst_type:property_set_or_element_quantity}. must be related to a valid entity type [according to the table] '{table}'"],
        property_names,
    );
    d.each(
        &["Each associated .{inst_type:property_or_physical_quantity}. must be of valid entity type [according to the table] '{table}'"],
        property_types,
    );
    d.each(
        &["Each associated .{inst_type:property_or_physical_quantity}. value must be of valid data type [according to the table] '{table}'"],
        data_types,
    );
    d.each(
        &["Its attribute .{attr_name}. must be defined [according to the table] 'valid_ConversionBasedUnits'"],
        conversion_unit,
    );
}

type Table = HashMap<String, HashMap<String, String>>;
/// Accepted values by schema, table and set name.
type AcceptedCache = HashMap<(String, String, String), Rc<Option<Accepted>>>;

thread_local! {
    /// Tables already read, by schema, name and case.
    static TABLES: std::cell::RefCell<HashMap<(String, String, bool), Rc<Table>>> = Default::default();
    /// Accepted values already worked out, by schema, table and set name.
    static ACCEPTED: std::cell::RefCell<AcceptedCache> = Default::default();
}

/// `get_table_definition`: the rows of a table by name, from the schema's
/// folder if it has the table, else from the shared one (read once).
fn table(schema: &str, name: &str, lower: bool) -> Result<Rc<Table>, String> {
    let key = (schema.to_string(), name.to_string(), lower);
    if let Some(t) = TABLES.with(|c| c.borrow().get(&key).cloned()) {
        return Ok(t);
    }
    let text = crate::tables::text(&format!("{schema}/{name}.csv"))
        .or_else(|| crate::tables::text(&format!("{name}.csv")))
        .ok_or_else(|| format!("no table {name}"))?;
    let t: Rc<Table> = Rc::new(
        crate::tables::dicts(text)
            .into_iter()
            .map(|d| {
                let n = d.get("Name").cloned().unwrap_or_default();
                (if lower { n.to_lowercase() } else { n }, d)
            })
            .collect(),
    );
    TABLES.with(|c| c.borrow_mut().insert(key, t.clone()));
    Ok(t)
}

/// The accepted values of a property or quantity set (worked out once).
fn accepted_for(schema: &str, table_name: &str, set: &str) -> Result<Rc<Option<Accepted>>, String> {
    let key = (schema.to_string(), table_name.to_string(), set.to_string());
    if let Some(a) = ACCEPTED.with(|c| c.borrow().get(&key).cloned()) {
        // Read repaired for an earlier file: noted again for this one.
        if a.as_ref().as_ref().is_some_and(|a| a.repaired) {
            REPAIRED.with(|r| r.borrow_mut().insert(set.to_string()));
        }
        return Ok(a);
    }
    let defs = table(schema, table_name, false)?;
    let a = Rc::new(accepted(&defs, set)?);
    ACCEPTED.with(|c| c.borrow_mut().insert(key, a.clone()));
    Ok(a)
}

/// `normalize_pset`.
fn normalize_pset(name: &str) -> String {
    let mut n = name.to_string();
    if n.len() >= 4 && n.is_char_boundary(4) && n[..4].eq_ignore_ascii_case("pset") {
        n = format!("Pset{}", &n[4..]);
    }
    if n.starts_with("Pset_") {
        return n;
    }
    if let Some(rest) = n.strip_prefix("Pset") {
        // `^Pset[\W]?` -> `Pset_`
        let mut chars = rest.chars();
        let rest = match chars.clone().next() {
            Some(c) if !(c.is_alphanumeric() || c == '_') => {
                chars.next();
                chars.as_str()
            }
            _ => rest,
        };
        return format!("Pset_{rest}");
    }
    n
}

#[derive(Default)]
struct Accepted {
    template_type: String,
    property_names: Vec<String>,
    property_types: Vec<String>,
    data_types: Vec<Json>,
    applicable_entities: Vec<String>,
    with_types: Vec<(String, Option<String>)>,
    /// Its row could be read only once repaired.
    repaired: bool,
}

thread_local! {
    /// Table rows read only once repaired, since the last `take_repaired`.
    static REPAIRED: std::cell::RefCell<std::collections::BTreeSet<String>> = Default::default();
}

/// The table rows read only once repaired since the last call (the
/// reference implementation cannot read them).
pub(crate) fn take_repaired() -> Vec<String> {
    REPAIRED.with(|r| std::mem::take(&mut *r.borrow_mut()).into_iter().collect())
}

/// `make_obj`: a cell of a table written as a Python literal, read as
/// JSON once its quotes are made double. Some rows of the published tables
/// are not JSON then (`None`, a missing opening quote); the reference
/// implementation fails on them, here they are repaired and noted under
/// the name `row`.
fn make_obj(s: &str, row: &str) -> Result<Json, String> {
    if s.is_empty() {
        return Ok(Json::String(String::new()));
    }
    let text = s.replace('\'', "\"");
    match serde_json::from_str(&text) {
        Ok(v) => Ok(v),
        Err(e) => match serde_json::from_str(&repair(&text)) {
            Ok(v) => {
                REPAIRED.with(|r| r.borrow_mut().insert(row.to_string()));
                Ok(v)
            }
            Err(_) => Err(e.to_string()),
        },
    }
}

/// Python literals outside strings made JSON: `None`, `True`, `False`, and
/// a name that lost its quotes (`[IfcX]`) or its opening one (`: IfcX"`).
fn repair(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => {
                    if let Some(n) = chars.next() {
                        out.push(n);
                    }
                }
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        if c == '"' {
            in_string = true;
            out.push(c);
        } else if c.is_ascii_alphabetic() || c == '_' {
            let mut word = String::from(c);
            while let Some(&n) = chars.peek() {
                if n.is_ascii_alphanumeric() || n == '_' {
                    word.push(n);
                    chars.next();
                } else {
                    break;
                }
            }
            match word.as_str() {
                "None" | "null" => out.push_str("null"),
                "True" | "true" => out.push_str("true"),
                "False" | "false" => out.push_str("false"),
                // A name that lost its quotes, or its opening one.
                _ => {
                    out.push('"');
                    out.push_str(&word);
                    out.push('"');
                    if chars.peek() == Some(&'"') {
                        chars.next();
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn accepted(defs: &Table, name: &str) -> Result<Option<Accepted>, String> {
    let Some(row) = defs.get(name) else {
        return Ok(None);
    };
    let get = |k: &str| row.get(k).cloned().unwrap_or_default();
    let mut a = Accepted {
        template_type: get("template_type"),
        ..Accepted::default()
    };
    if let Json::Array(props) = make_obj(&get("property_definitions"), name)? {
        for p in props {
            a.property_names
                .push(p["property_name"].as_str().unwrap_or("").to_string());
            a.property_types
                .push(p["property_type"].as_str().unwrap_or("").to_string());
            if name.starts_with("Pset_") {
                a.data_types.push(p["data_type"].clone());
            }
        }
    }
    let entities: Vec<String> = match make_obj(&get("applicable_entities"), name)? {
        Json::Array(v) => v
            .iter()
            .filter_map(|e| e.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    };
    a.applicable_entities = entities
        .iter()
        .map(|s| s.split('/').next().unwrap_or("").to_string())
        .collect();
    let tv = get("applicable_type_value");
    if let Some((_, ptype)) = tv.split_once(".PredefinedType=") {
        let p = ptype.to_uppercase();
        a.with_types = a
            .applicable_entities
            .iter()
            .map(|e| (e.clone(), Some(p.clone())))
            .collect();
    } else {
        a.with_types = entities
            .iter()
            .map(|s| {
                let parts: Vec<&str> = s.split('/').collect();
                if parts.len() == 2 {
                    (parts[0].to_string(), Some(parts[1].to_uppercase()))
                } else {
                    (parts[0].to_string(), None)
                }
            })
            .collect();
    }
    a.repaired = REPAIRED.with(|r| r.borrow().contains(name));
    Ok(Some(a))
}

fn set_name(ctx: &Ctx<'_, '_>, inst: &Val) -> String {
    match ctx.ifc.get(inst, "Name") {
        Some(Val::Str(s)) => normalize_pset(&s),
        Some(_) => String::new(),
        None => normalize_pset("Attribute not found"),
    }
}

fn standard_name(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let defs = table(&ctx.ifc.schema(), a.text("table"), false)?;
    let name = set_name(ctx, inst);
    if defs.contains_key(&name) {
        none()
    } else {
        one(fail(inst.clone(), None, Some(name)))
    }
}

fn list(v: Val) -> Vec<Val> {
    match v {
        Val::List(items) => items.to_vec(),
        Val::None => Vec::new(),
        other => vec![other],
    }
}

/// `ifcopenshell.util.element.get_type`.
fn type_of_object(ctx: &Ctx<'_, '_>, obj: &Val) -> Val {
    if ctx.ifc.is_a(obj, "IfcTypeObject") {
        return obj.clone();
    }
    if ctx.ifc.has_attr(obj, "IsTypedBy") {
        return match list(ctx.ifc.attr(obj, "IsTypedBy")).first() {
            Some(rel) => ctx.ifc.attr(rel, "RelatingType"),
            None => Val::None,
        };
    }
    for rel in list(ctx.ifc.attr(obj, "IsDefinedBy")) {
        if ctx.ifc.is_a(&rel, "IfcRelDefinesByType") {
            return ctx.ifc.attr(&rel, "RelatingType");
        }
    }
    Val::None
}

/// `get_predefined_type`.
fn predefined_type(ctx: &Ctx<'_, '_>, obj: &Val) -> Result<Val, String> {
    let ty = if ctx.ifc.is_a(obj, "IfcTypeObject") {
        obj.clone()
    } else {
        let p = ctx.ifc.get(obj, "PredefinedType").ok_or_else(|| {
            format!(
                "entity instance of type '{}' has no attribute 'PredefinedType'",
                ctx.ifc.type_of(obj).unwrap_or_default()
            )
        })?;
        if p.truthy() {
            return Ok(if p.as_str() == Some("USERDEFINED") {
                ctx.ifc.attr(obj, "ObjectType")
            } else {
                p
            });
        }
        type_of_object(ctx, obj)
    };
    if ty.truthy() {
        let p = ctx.ifc.get(&ty, "PredefinedType").ok_or_else(|| {
            format!(
                "entity instance of type '{}' has no attribute 'PredefinedType'",
                ctx.ifc.type_of(&ty).unwrap_or_default()
            )
        })?;
        if p.truthy() {
            return Ok(if p.as_str() == Some("USERDEFINED") {
                ctx.ifc.attr(&ty, "ElementType")
            } else {
                p
            });
        }
    }
    Ok(Val::None)
}

fn template_entity(t: &str) -> &'static str {
    match t {
        "PSET_TYPEDRIVENONLY" | "QTO_TYPEDRIVENONLY" => "IfcTypeObject",
        "PSET_PERFORMANCEDRIVEN" => "IfcPerformanceHistory",
        _ => "IfcObject",
    }
}

fn check_types(
    ctx: &Ctx<'_, '_>,
    inst: &Val,
    acc: &Accepted,
    obj: &Val,
    correct: &[String],
    out: &mut Vec<super::Res>,
) -> Result<(), String> {
    if correct.is_empty() {
        out.push(fail(
            inst.clone(),
            Some(format!("{:?}", acc.applicable_entities)),
            Some(ctx.ifc.display(obj)),
        ));
        return Ok(());
    }
    let allowed: Vec<Option<String>> = acc
        .with_types
        .iter()
        .filter(|(e, _)| correct.contains(&e.to_lowercase()))
        .map(|(_, p)| p.as_ref().map(|p| p.to_uppercase()))
        .collect();
    if !allowed.contains(&None) {
        let observed = predefined_type(ctx, obj)?;
        let observed = match observed {
            Val::Str(s) => Some(s.to_uppercase()),
            _ => None,
        };
        if !allowed.contains(&observed) {
            let mut exp: Vec<String> = allowed.into_iter().flatten().collect();
            exp.sort();
            exp.dedup();
            out.push(fail(
                inst.clone(),
                Some(exp.join(", ")),
                Some(observed.unwrap_or_else(|| "None".into())),
            ));
        }
    }
    Ok(())
}

fn applicable_entities(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let name = set_name(ctx, inst);
    let acc = accepted_for(&ctx.ifc.schema(), a.text("table"), &name)?;
    let Some(acc) = acc.as_ref() else {
        return none();
    };
    let relations = match ctx.ifc.get(inst, "PropertyDefinitionOf") {
        Some(v) => list(v),
        None => list(ctx.ifc.attr(inst, "DefinesOccurrence")),
    };
    let related: Vec<Val> = relations
        .iter()
        .flat_map(|r| list(ctx.ifc.attr(r, "RelatedObjects")))
        .collect();
    let mut out = Vec::new();
    for obj in related.iter().filter(|o| !ctx.ifc.is_a(o, "IfcTypeObject")) {
        if acc.template_type == "PSET_TYPEDRIVENONLY" {
            out.push(fail(
                inst.clone(),
                Some(template_entity(&acc.template_type).into()),
                Some(ctx.ifc.display(obj)),
            ));
        }
        let correct: Vec<String> = acc
            .applicable_entities
            .iter()
            .filter(|e| ctx.ifc.is_a(obj, e))
            .map(|e| e.to_lowercase())
            .collect();
        check_types(ctx, inst, acc, obj, &correct, &mut out)?;
    }
    let mut types: Vec<Val> = related
        .into_iter()
        .filter(|o| ctx.ifc.is_a(o, "IfcTypeObject"))
        .collect();
    types.extend(list(ctx.ifc.attr(inst, "DefinesType")));
    let aliases = |e: &str| -> Vec<String> {
        let mut v = vec![format!("{e}Type")];
        match e {
            "IfcProduct" => v.push("IfcTypeProduct".into()),
            "IfcObject" => v.push("IfcTypeObject".into()),
            "IfcElement" | "IfcBuildingElement" => {
                v.push("IfcDoorStyle".into());
                v.push("IfcWindowStyle".into());
            }
            _ => {}
        }
        v
    };
    for obj in &types {
        if matches!(
            acc.template_type.as_str(),
            "PSET_OCCURRENCEDRIVEN" | "PSET_PERFORMANCEDRIVEN" | "QTO_OCCURRENCEDRIVEN"
        ) {
            out.push(fail(
                inst.clone(),
                Some(template_entity(&acc.template_type).into()),
                Some(ctx.ifc.display(obj)),
            ));
        }
        let mut correct: Vec<String> = acc
            .applicable_entities
            .iter()
            .filter(|e| ctx.ifc.is_a(obj, e))
            .map(|e| e.to_lowercase())
            .collect();
        for e in &acc.applicable_entities {
            for t in aliases(e) {
                if ctx.ifc.has_declaration(&t) && ctx.ifc.is_a(obj, &t) {
                    correct.push(e.to_lowercase());
                }
            }
        }
        for e in &acc.applicable_entities {
            let style = format!("{e}Style");
            if ctx.ifc.has_declaration(&style) && ctx.ifc.is_a(obj, &style) {
                correct.push(e.to_lowercase());
            }
        }
        check_types(ctx, inst, acc, obj, &correct, &mut out)?;
    }
    Ok(out)
}

fn properties(ctx: &Ctx<'_, '_>, inst: &Val) -> Vec<Val> {
    match ctx
        .ifc
        .type_of(inst)
        .unwrap_or_default()
        .to_uppercase()
        .as_str()
    {
        "IFCPROPERTYSET" => list(ctx.ifc.attr(inst, "HasProperties")),
        "IFCELEMENTQUANTITY" => list(ctx.ifc.attr(inst, "Quantities")),
        _ => Vec::new(),
    }
}

fn property_name(ctx: &Ctx<'_, '_>, p: &Val) -> String {
    ctx.ifc.attr(p, "Name").as_str().unwrap_or("").to_string()
}

fn property_names(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let acc = accepted_for(&ctx.ifc.schema(), a.text("table"), &set_name(ctx, inst))?;
    let Some(acc) = acc.as_ref() else {
        return none();
    };
    Ok(properties(ctx, inst)
        .iter()
        .filter(|p| !acc.property_names.contains(&property_name(ctx, p)))
        .map(|p| {
            fail(
                inst.clone(),
                Some(format!("{:?}", acc.property_names)),
                Some(property_name(ctx, p)),
            )
        })
        .collect())
}

fn property_types(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let acc = accepted_for(&ctx.ifc.schema(), a.text("table"), &set_name(ctx, inst))?;
    let Some(acc) = acc.as_ref() else {
        return none();
    };
    let map: HashMap<&String, &String> =
        acc.property_names.iter().zip(&acc.property_types).collect();
    let mut out = Vec::new();
    for p in properties(ctx, inst) {
        let Some(t) = map.get(&property_name(ctx, &p)) else {
            continue;
        };
        if !ctx.ifc.is_a(&p, t) {
            out.push(fail(
                inst.clone(),
                Some((*t).clone()),
                Some(ctx.ifc.display(&p)),
            ));
        }
    }
    Ok(out)
}

fn data_types(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let acc = accepted_for(&ctx.ifc.schema(), a.text("table"), &set_name(ctx, inst))?;
    let Some(acc) = acc.as_ref() else {
        return none();
    };
    let map: HashMap<&String, &Json> = acc.property_names.iter().zip(&acc.data_types).collect();
    let mut out = Vec::new();
    for p in properties(ctx, inst) {
        let Some(dt) = map.get(&property_name(ctx, &p)) else {
            continue;
        };
        if ctx.ifc.is_a(&p, "IfcPropertySingleValue") {
            let v = ctx.ifc.attr(&p, "NominalValue");
            let want = dt["instance"]
                .as_str()
                .ok_or("string indices must be integers")?
                .trim();
            if v.truthy() && !ctx.ifc.is_a(&v, want) {
                out.push(fail(
                    inst.clone(),
                    Some(want.to_string()),
                    ctx.ifc.type_of(&v),
                ));
            }
        } else if ctx.ifc.is_a(&p, "IfcPropertyEnumeratedValue") {
            let allowed: Vec<String> = dt["values"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            for v in list(ctx.ifc.attr(&p, "EnumerationValues")) {
                let w = match &v {
                    Val::Typed(_, inner) => (**inner).clone(),
                    _ => return Err("the value has no attribute 'wrappedValue'".into()),
                };
                let ok = w.as_str().is_some_and(|s| allowed.iter().any(|a| a == s));
                if !ok {
                    out.push(fail(
                        inst.clone(),
                        Some(format!("{allowed:?}")),
                        Some(ctx.ifc.display(&w)),
                    ));
                }
            }
        }
    }
    Ok(out)
}

fn prefix_multiplier(p: Option<&str>) -> f64 {
    match p.unwrap_or("") {
        "EXA" => 1e18,
        "PETA" => 1e15,
        "TERA" => 1e12,
        "GIGA" => 1e9,
        "MEGA" => 1e6,
        "KILO" => 1e3,
        "HECTO" => 1e2,
        "DECA" => 1e1,
        "DECI" => 1e-1,
        "CENTI" => 1e-2,
        "MILLI" => 1e-3,
        "MICRO" => 1e-6,
        "NANO" => 1e-9,
        "PICO" => 1e-12,
        "FEMTO" => 1e-15,
        "ATTO" => 1e-18,
        _ => 1.0,
    }
}

/// `ifcopenshell.util.unit.convert` between prefixes of an SI unit (the
/// prefix applies squared to areas and cubed to volumes).
fn convert(
    value: f64,
    from_unit: &str,
    from_prefix: Option<&str>,
    to_unit: &str,
    to_prefix: Option<&str>,
) -> f64 {
    let power = |u: &str| {
        if u.contains("SQUARE") {
            2
        } else if u.contains("CUBIC") {
            3
        } else {
            1
        }
    };
    value * prefix_multiplier(from_prefix).powi(power(from_unit))
        / prefix_multiplier(to_prefix).powi(power(to_unit))
}

fn conversion_unit(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let defs = table("none", "valid_ConversionBasedUnits", true)?;
    let unit_type = ctx.ifc.attr(inst, "UnitType");
    let accepted: Vec<String> = match unit_type.as_str() {
        Some(t) if !t.is_empty() => defs
            .iter()
            .filter(|(_, v)| v.get("UnitType").map(String::as_str) == Some(t))
            .map(|(k, _)| k.clone())
            .collect(),
        _ => defs.keys().cloned().collect(),
    };
    let name = match ctx.ifc.get(inst, "Name") {
        Some(Val::Str(s)) => s.to_lowercase(),
        Some(_) => return Err("'NoneType' object has no attribute 'lower'".into()),
        None => return Err("the instance has no attribute 'Name'".into()),
    };
    match a.text("attr_name").to_uppercase().as_str() {
        "NAME" => {
            if accepted.contains(&name) {
                none()
            } else {
                let mut exp = accepted.clone();
                exp.sort();
                one(fail(inst.clone(), Some(format!("{exp:?}")), Some(name)))
            }
        }
        "CONVERSIONFACTOR" => {
            if !accepted.contains(&name) {
                return none();
            }
            let factor = ctx.ifc.attr(inst, "ConversionFactor");
            let value = match ctx.ifc.attr(&factor, "ValueComponent") {
                Val::Typed(_, v) => v.as_f64().ok_or("the value is not a number")?,
                _ => return Err("the value has no attribute 'wrappedValue'".into()),
            };
            let si = ctx.ifc.attr(&factor, "UnitComponent");
            let row = &defs[&name];
            let table_factor: f64 = row
                .get("ConversionFactor")
                .and_then(|f| f.parse().ok())
                .ok_or("bad conversion factor")?;
            let prefix = row
                .get("SIUnitPrefix")
                .filter(|p| !p.is_empty() && p.as_str() != "None")
                .map(String::as_str);
            let si_name = ctx.ifc.attr(&si, "Name");
            let si_prefix = ctx.ifc.attr(&si, "Prefix");
            let expected = convert(
                table_factor,
                row.get("SIUnitName").map_or("", String::as_str),
                prefix,
                si_name.as_str().unwrap_or(""),
                si_prefix.as_str(),
            );
            if (value - expected).abs() <= 1e-6 * value.abs().max(expected.abs()) {
                none()
            } else {
                one(fail(
                    inst.clone(),
                    Some(format!("Conversion factor {expected}")),
                    Some(format!(
                        "Incorrect conversion factor {value} in {}",
                        ctx.ifc.display(&factor)
                    )),
                ))
            }
        }
        _ => none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_literals_are_repaired() {
        let text = r#"[{"a": None, "b": True, "c": "None", "d": {"instance": IfcX", "e": False, "f": [IfcY]}}]"#;
        let v: Json = serde_json::from_str(&repair(text)).unwrap();
        assert_eq!(v[0]["a"], Json::Null);
        assert_eq!(v[0]["b"], Json::Bool(true));
        assert_eq!(v[0]["c"], "None");
        assert_eq!(v[0]["d"]["instance"], "IfcX");
        assert_eq!(v[0]["d"]["e"], Json::Bool(false));
        assert_eq!(v[0]["d"]["f"][0], "IfcY");
    }

    /// Every row of the property and quantity set tables is read, repaired
    /// where the published text is not JSON.
    #[test]
    fn every_definition_is_read() {
        let mut repaired = 0;
        for schema in ["IFC2X3", "IFC4", "IFC4X3"] {
            for table in ["pset_definitions", "qto_definitions"] {
                let Some(text) = crate::tables::text(&format!("{schema}/{table}.csv")) else {
                    continue;
                };
                for row in crate::tables::dicts(text) {
                    let name = row.get("Name").cloned().unwrap_or_default();
                    for col in ["property_definitions", "applicable_entities"] {
                        let cell = row.get(col).cloned().unwrap_or_default();
                        assert!(
                            make_obj(&cell, &name).is_ok(),
                            "{schema}/{table} {name} {col}"
                        );
                    }
                }
                repaired += take_repaired().len();
            }
        }
        // The rows of IFC2X3 and IFC4 the reference implementation cannot
        // read (34 and 29 in ifc-gherkin-rules 669bc4a).
        assert_eq!(repaired, 63);
    }
}
