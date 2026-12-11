// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Attributes and their values (`givens/attributes.py`,
//! `thens/attributes.py`, `steps/attribute_selection.py`,
//! `steps/attribute_value.py`).

use super::{
    Defs, StepResult, fail, literal, need, none, one, pass, stmt_to_op, strip_split, unpack,
};
use crate::pattern::Args;
use crate::regex::Regex;
use crate::runner::Ctx;
use crate::val::Val;

pub(super) fn givens(d: &mut Defs) {
    d.each(
        &["{attr} forms {closed_or_open} curve"],
        super::topology::forms_curve,
    );
    d.state(&["A {file_or_model} with {field} '{values}'"], file_with);
    d.each(
        &["Its value {regex_condition:regex_condition} to the expression /{regex_pattern}/"],
        value_conforms,
    );
    d.each(
        &["Its .{attribute}. attribute ^{prefix_condition:prefix_condition}^ with '{prefix}'"],
        attribute_starts,
    );
    d.each(
        &["Its value ^{prefix_condition:prefix_condition}^ with '{prefix}'"],
        value_starts,
    );
    d.each(
        &[
            "Its {first_or_final:first_or_final} element",
            "Its {first_or_final:first_or_final} element at depth {ignored:d}",
        ],
        first_or_final,
    );
    d.select(&["An IFC model"], |_, _, _| one(pass(Val::Model)));
    d.each(&["Each instance pair at depth 1"], instance_pairs);
}

/// The MVD in the header: the text in brackets in the first description.
pub(crate) fn mvd(ctx: &Ctx<'_, '_>) -> Option<String> {
    let desc = ctx.ifc.model.header.description();
    let first = desc.first()?;
    let a = first.find('[')?;
    let b = first[a + 1..].find(']')?;
    Some(first[a + 1..a + 1 + b].to_string())
}

fn file_with(ctx: &mut Ctx<'_, '_>, _: Option<&Val>, a: &Args) -> StepResult {
    let values: Vec<String> = strip_split(a.text("values"), "'", " or ", true)
        .into_iter()
        .map(|v| if v == "ifc4.3" { "ifc4x3".into() } else { v })
        .collect();
    let applicable = match a.text("field") {
        "Model View Definition" => mvd(ctx).is_some_and(|m| values.contains(&m.to_lowercase())),
        "Schema Identifier" => values.contains(&ctx.ifc.schema_identifier().to_lowercase()),
        "Schema" => values.contains(&ctx.ifc.schema().to_lowercase()),
        f => return Err(format!("A file with '{f}' is not implemented")),
    };
    ctx.applicable = ctx.applicable && applicable;
    none()
}

/// `attributes.condition_met`.
fn condition_met(value: &str, condition: &str, expected: &[String]) -> bool {
    match condition {
        "starts" => expected.iter().any(|e| value.starts_with(e.as_str())),
        "does not start" | "must not start" => {
            !expected.iter().any(|e| value.starts_with(e.as_str()))
        }
        "conforms" => expected
            .iter()
            .any(|e| Regex::new(e).is_ok_and(|r| r.matches_start(value))),
        "does not conform" | "must not conform" => !expected
            .iter()
            .any(|e| Regex::new(e).is_ok_and(|r| r.matches_start(value))),
        _ => false,
    }
}

fn py_str(ctx: &Ctx<'_, '_>, v: &Val) -> String {
    match v {
        Val::Str(s) => s.to_string(),
        other => ctx.ifc.display(other),
    }
}

fn value_conforms(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let Val::Str(s) = inst else {
        return Err("expected string or bytes-like object".into());
    };
    let pattern = a.text("regex_pattern").to_string();
    if condition_met(s, a.text("regex_condition"), std::slice::from_ref(&pattern)) {
        one(pass(inst.clone()))
    } else {
        one(fail(inst.clone(), Some(pattern), Some(py_str(ctx, inst))))
    }
}

fn attribute_starts(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let attribute = a.text("attribute");
    if !ctx.ifc.has_attr(inst, attribute) {
        return one(fail(
            inst.clone(),
            Some(attribute.to_string()),
            Some(format!("not {attribute}")),
        ));
    }
    let value = py_str(ctx, &ctx.ifc.attr(inst, attribute));
    let prefixes = strip_split(a.text("prefix"), " '", " or ", false);
    let cond = a.text("prefix_condition");
    if condition_met(&value, cond, &prefixes) {
        one(pass(inst.clone()))
    } else {
        let p = format!("{prefixes:?}");
        let expected = if cond == "starts" {
            p
        } else {
            format!("not {p}")
        };
        one(fail(inst.clone(), Some(expected), Some(value)))
    }
}

fn value_starts(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let Val::Str(s) = inst else {
        return Err(format!(
            "'{}' has no attribute 'startswith'",
            ctx.ifc.display(inst)
        ));
    };
    let prefixes = strip_split(a.text("prefix"), " '", " or ", false);
    let cond = a.text("prefix_condition");
    if condition_met(s, cond, &prefixes) {
        one(pass(inst.clone()))
    } else {
        let p = format!("{prefixes:?}");
        let expected = if cond == "starts" {
            p
        } else {
            format!("not {p}")
        };
        one(fail(inst.clone(), Some(expected), Some(s.to_string())))
    }
}

fn first_or_final(_: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let Some(items) = inst.as_list() else {
        return Err("the value is not a list".into());
    };
    let v = match a.text("first_or_final") {
        "final" => items.last(),
        _ => items.first(),
    };
    match v {
        Some(v) => one(pass(v.clone())),
        None => Err("list index out of range".into()),
    }
}

fn instance_pairs(_: &mut Ctx<'_, '_>, inst: Option<&Val>, _: &Args) -> StepResult {
    let items = need(inst)?.as_list().unwrap_or(&[]).to_vec();
    let pairs: Vec<Val> = items
        .windows(2)
        .map(|w| Val::list(vec![w[0].clone(), w[1].clone()]))
        .collect();
    one(pass(Val::list(vec![Val::list(pairs)])))
}

pub(super) fn thens(d: &mut Defs) {
    d.each(
        &["The {entity} attribute must point to the {other_entity} of the container element established with {relationship} relationship"],
        points_to_container,
    );
    d.each(
        &["The relative placement of that {entity} must be provided by an {other_entity} entity"],
        relative_placement,
    );
    d.each(
        &["The type of attribute .{attribute}. must be '{expected_entity_type}'"],
        attribute_type,
    );
    d.each(
        &[
            "The value of attribute .{attribute}. must be '{value_or_comparison_op}'",
            "The value of attribute .{attribute}. must be ^{value_or_comparison_op}^",
            "The value of attribute .{attribute}. must be ^{value_or_comparison_op}^ [{display_entity:display_entity}]",
            "The value of attribute .{attribute}. must be ^{value_or_comparison_op}^ the expression: [{expression}]",
            "The value of attribute .{attribute}. must be ^{value_or_comparison_op}^ the expression: [{expression}] [within a tolerance of] {comparison_tolerance:g}",
            "The resulting value must be ^{value_or_comparison_op}^",
        ],
        value_of_attribute,
    );
    d.each(
        &["The {field} of the {file_or_model} must be '{values}'"],
        field_of_file,
    );
    d.each(
        &["The {length_attribute} of the {segment_type} must be 0"],
        length_is_zero,
    );
    d.each(
        &["The string length must be {constraint} '{num:d}' characters"],
        string_length,
    );
    d.each(
        &["The characters must be within the official encoding character set"],
        guid_characters,
    );
}

fn points_to_container(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let relationship = a.text("relationship");
    let relating_attr = crate::tables::relating_attribute(relationship);
    let related_attr = crate::tables::related_attribute(relationship);
    let Some(id) = inst.as_inst() else {
        return none();
    };
    let mut out = Vec::new();
    for &r in ctx.ifc.referencing(id).iter() {
        let rel = Val::Inst(r);
        if !ctx.ifc.is_a(&rel, relationship) {
            continue;
        }
        let related = related_attr
            .map(|n| ctx.ifc.attr(&rel, n))
            .unwrap_or(Val::None);
        let related: Vec<Val> = match related {
            Val::List(v) => v.to_vec(),
            other => vec![other],
        };
        for obj in related {
            if !obj.py_eq(inst) {
                continue;
            }
            let placement = ctx.ifc.attr(&obj, "ObjectPlacement");
            let relating = relating_attr
                .map(|n| ctx.ifc.attr(&rel, n))
                .unwrap_or(Val::None);
            let relating_placement = ctx.ifc.attr(&relating, "ObjectPlacement");
            let rel_to = ctx.ifc.attr(&placement, "PlacementRelTo");
            if !relating_placement.py_eq(&rel_to) {
                let observed = if rel_to.truthy() {
                    ctx.ifc.display(&rel_to)
                } else {
                    "Not found".into()
                };
                out.push(fail(
                    inst.clone(),
                    Some(ctx.ifc.display(&relating_placement)),
                    Some(observed),
                ));
            }
        }
    }
    Ok(out)
}

fn relative_placement(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let placement = ctx.ifc.attr(inst, "ObjectPlacement");
    if !ctx.ifc.is_a(&placement, a.text("other_entity")) {
        return one(fail(
            inst.clone(),
            Some(a.text("other_entity").to_string()),
            Some(ctx.ifc.display(&placement)),
        ));
    }
    none()
}

fn attribute_type(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let expected = strip_split(a.text("expected_entity_type"), "'", " or ", true);
    let attribute = a.text("attribute");
    let mut errors = Vec::new();
    // `map_state` over the value, then over the attribute values.
    fn leaves(v: &Val, out: &mut Vec<Val>) {
        match v {
            Val::List(items) => items.iter().for_each(|i| leaves(i, out)),
            other => out.push(other.clone()),
        }
    }
    let mut insts = Vec::new();
    leaves(inst, &mut insts);
    let mut related = Vec::new();
    for i in &insts {
        leaves(&ctx.ifc.attr(i, attribute), &mut related);
    }
    for r in related {
        if r.is_none() {
            continue;
        }
        let Some(t) = ctx.ifc.type_of(&r) else {
            return Err(format!("'{}' has no attribute 'is_a'", ctx.ifc.display(&r)));
        };
        if !expected.iter().any(|e| e == &t.to_lowercase()) {
            for _ in &insts {
                errors.push(fail(
                    inst.clone(),
                    Some(a.text("expected_entity_type").to_string()),
                    Some(t.clone()),
                ));
            }
        }
    }
    Ok(errors)
}

const BINARY_OPS: &[&str] = &[
    "equal to",
    "not equal to",
    "greater than",
    "less than",
    "greater than or equal to",
    "less than or equal to",
];

fn compare(op: &str, a: f64, b: f64) -> bool {
    match op {
        "equal to" => a == b,
        "not equal to" => a != b,
        "greater than" => a > b,
        "less than" => a < b,
        "greater than or equal to" => a >= b,
        "less than or equal to" => a <= b,
        _ => false,
    }
}

fn value_of_attribute(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let op = a.text("value_or_comparison_op");
    if let Some(expression) = a.get("expression") {
        return crate::geometry::compare_expression(
            ctx,
            inst,
            a.text("attribute"),
            op,
            expression,
            a.float("comparison_tolerance"),
        );
    }
    #[derive(PartialEq)]
    enum Pred {
        Eq,
        Ne,
        In(Vec<String>),
        Num(String, f64),
    }
    let mut expected = Val::str(op);
    let mut pred = Pred::Eq;
    if op == "empty" {
        expected = Val::empty();
    } else if op == "not empty" {
        expected = Val::empty();
        pred = Pred::Ne;
    } else if op.contains("or") {
        pred = Pred::In(op.split(" or ").map(str::to_string).collect());
    } else if let Some((name, x)) = BINARY_OPS.iter().find_map(|b| {
        let rest = op.strip_prefix(b)?;
        let x = rest.trim();
        (rest.starts_with(char::is_whitespace)
            && !x.is_empty()
            && x.chars().all(|c| c.is_ascii_digit() || c == '.')
            && x.split('.').count() <= 2)
            .then(|| (b.to_string(), x.parse::<f64>().ok()))
            .and_then(|(b, x)| Some((b, x?)))
    }) {
        pred = Pred::Num(name, x);
    }
    let inst = match inst {
        Val::List(items) => items.first().cloned().unwrap_or(Val::None),
        other => other.clone(),
    };
    let value = match a.get("attribute") {
        None => inst.clone(),
        Some(attr) => ctx.ifc.get(&inst, attr).unwrap_or_else(Val::empty),
    };
    let value = if value.is_none() { Val::empty() } else { value };
    if inst.is_none() {
        return none();
    }
    let ok = match &pred {
        Pred::Eq => value.py_eq(&expected),
        Pred::Ne => !value.py_eq(&expected),
        Pred::In(opts) => match &value {
            Val::Str(s) => opts.iter().any(|o| o == &**s),
            _ => false,
        },
        Pred::Num(name, x) => match value.as_f64() {
            Some(v) => compare(name, v, *x),
            None => return Err("'<' not supported between the values".into()),
        },
    };
    if ok {
        none()
    } else {
        one(fail(inst, None, Some(ctx.ifc.display(&unpack(&value)))))
    }
}

fn field_of_file(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let values = strip_split(a.text("values"), "'", " or ", true);
    let s = match a.text("field") {
        "Schema Identifier" => ctx.ifc.schema_identifier(),
        "Schema" => ctx.ifc.schema(),
        _ => return none(),
    };
    if values.contains(&s.to_lowercase()) {
        none()
    } else {
        let exp: Vec<String> = values.iter().map(|v| v.to_uppercase()).collect();
        one(fail(
            inst.clone(),
            Some(format!("{exp:?}")),
            Some(s.to_uppercase()),
        ))
    }
}

/// `geometry.GEOM_TOLERANCE` of the rules.
pub(crate) const GEOM_TOLERANCE: f64 = 1e-12;

fn length_is_zero(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let attr = a.text("length_attribute");
    let segment = a.text("segment_type");
    let business = [
        "IFCALIGNMENTHORIZONTALSEGMENT",
        "IFCALIGNMENTVERTICALSEGMENT",
        "IFCALIGNMENTCANTSEGMENT",
    ];
    let length = if segment == "segment" {
        if attr != "SegmentLength" && attr != "Length" {
            return Err(format!("Invalid length_attribute '{attr}'."));
        }
        match ctx.ifc.attr(inst, attr) {
            Val::Typed(_, v) => v.as_f64(),
            _ => return Err("'NoneType' object has no attribute 'wrappedValue'".into()),
        }
    } else if business.contains(&segment.to_uppercase().as_str()) {
        if attr != "SegmentLength" && attr != "HorizontalLength" {
            return Err(format!("Invalid length_attribute '{attr}'."));
        }
        ctx.ifc.attr(inst, attr).as_f64()
    } else {
        return Err(format!("Invalid segment_type '{segment}'."));
    };
    let Some(length) = length else {
        return Err("bad operand type for abs()".into());
    };
    if length.abs() > GEOM_TOLERANCE {
        one(fail(
            inst.clone(),
            Some("0.0".into()),
            Some(format!("{length:?}")),
        ))
    } else {
        none()
    }
}

fn string_length(_: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let op = stmt_to_op(a.text("constraint"))?;
    let num = a.int("num").unwrap_or(0);
    let mut out = Vec::new();
    let s = match inst {
        Val::Str(s) => s.to_string(),
        other => {
            out.push(fail(other.clone(), Some("string".into()), None));
            format!("{other:?}")
        }
    };
    let n = s.chars().count();
    if !op(n as f64, num as f64) {
        out.push(fail(
            inst.clone(),
            Some(format!("length {num}")),
            Some(format!("length {n}")),
        ));
    }
    Ok(out)
}

fn guid_characters(_: &mut Ctx<'_, '_>, inst: Option<&Val>, _: &Args) -> StepResult {
    let Some(Val::Str(s)) = inst else {
        return none();
    };
    let bad: Vec<char> = s
        .chars()
        .filter(|c| !(c.is_ascii_alphanumeric() || *c == '_' || *c == '$'))
        .collect();
    if bad.is_empty() {
        none()
    } else {
        one(fail(
            inst.cloned().unwrap_or(Val::None),
            Some("0-9, A-Z, a-z, _, $".into()),
            Some(bad.iter().collect()),
        ))
    }
}

pub(super) fn selection(d: &mut Defs) {
    d.each(
        &[
            "Its attribute .{attribute}.",
            "Its attribute .{attribute}. [stored as '{varname}']",
        ],
        |ctx, inst, a| {
            let inst = need(inst)?;
            one(pass(ctx.ifc.attr(inst, a.text("attribute"))))
        },
    );
}

pub(super) fn value(d: &mut Defs) {
    d.each(
        &[".{attribute}. ^{comparison_operator:equal_or_not_equal}^ ^null^"],
        is_null,
    );
    d.each(
        &[
            "[{attribute}] ^{comparison_operator:equal_or_not_equal}^ {value}",
            "[{attribute}] ^{comparison_operator:equal_or_not_equal}^ {value} ^{subtype_handling:include_or_exclude_subtypes}^",
            ".{attribute}. ^{comparison_operator:equal_or_not_equal}^ {value}",
            ".{attribute}. ^{comparison_operator:equal_or_not_equal}^ {value} ^{subtype_handling:include_or_exclude_subtypes}^",
        ],
        attribute_equals,
    );
}

fn is_null(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let observed = ctx.ifc.attr(inst, a.text("attribute"));
    let is_null = observed.is_none();
    let expect_null = matches!(a.text("comparison_operator"), "is" | "=");
    if is_null == expect_null {
        one(pass(inst.clone()))
    } else {
        one(fail(
            inst.clone(),
            Some(if expect_null { "null" } else { "not null" }.into()),
            Some(if is_null {
                "null".into()
            } else {
                ctx.ifc.display(&observed)
            }),
        ))
    }
}

fn attribute_equals(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let start = a.text("value");
    let op = a.text("comparison_operator");
    let subtypes = a.get("subtype_handling").unwrap_or("excluding subtypes");
    enum Pred {
        Eq,
        Ne,
        In,
    }
    let mut pred = Pred::Eq;
    let mut values = Vec::new();
    let value = if start == "empty" {
        Val::empty()
    } else if start == "not empty" {
        pred = Pred::Ne;
        Val::empty()
    } else if let Some(v) = literal(start) {
        v
    } else {
        for part in start.split(" or ") {
            values.push(
                literal(part.trim()).ok_or_else(|| format!("malformed node or string: {part}"))?,
            );
        }
        pred = Pred::In;
        Val::None
    };
    let negate = matches!(op, "is not" | "!=");
    let attribute = a.text("attribute");
    let (holds, observed) = if matches!(
        attribute.to_lowercase().as_str(),
        "its type" | "its entity type"
    ) {
        let observed = ctx
            .ifc
            .type_of(inst)
            .map(|t| Val::str(&t))
            .unwrap_or_else(Val::empty);
        let check = |v: &Val| -> bool {
            let Some(name) = v.as_str() else {
                return false;
            };
            if subtypes == "including subtypes" {
                ctx.ifc.is_a(inst, name)
            } else {
                ctx.ifc.type_of(inst).is_some_and(|t| t == name)
            }
        };
        let holds = match pred {
            Pred::In => {
                // `pred(values, True)`: `values` contains `True`.
                values.iter().any(check)
            }
            Pred::Eq => check(&value) == Val::Bool(true).truthy() && check(&value),
            Pred::Ne => !check(&value),
        };
        (holds, observed)
    } else {
        let observed = ctx.ifc.get(inst, attribute).unwrap_or_else(Val::empty);
        let observed = if observed.truthy() {
            observed
        } else {
            Val::empty()
        };
        let holds = match pred {
            Pred::Eq => value.py_eq(&observed),
            Pred::Ne => !value.py_eq(&observed),
            Pred::In => values.iter().any(|v| v.py_eq(&observed)),
        };
        (holds, observed)
    };
    let holds = if negate { !holds } else { holds };
    if holds {
        one(pass(inst.clone()))
    } else {
        let not = if negate || start.contains("not") {
            "not "
        } else {
            ""
        };
        let exp = if matches!(&value, Val::List(v) if v.is_empty()) {
            "empty".to_string()
        } else if matches!(pred, Pred::In) {
            values
                .iter()
                .map(|v| ctx.ifc.display(v))
                .collect::<Vec<_>>()
                .join(" or ")
        } else {
            ctx.ifc.display(&value)
        };
        let obs = if matches!(&observed, Val::List(v) if v.is_empty()) {
            "empty".to_string()
        } else {
            ctx.ifc.display(&observed)
        };
        one(fail(inst.clone(), Some(format!("{not}{exp}")), Some(obs)))
    }
}
