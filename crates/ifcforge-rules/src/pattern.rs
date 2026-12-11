// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Step patterns as the rules write them: literal text with fields in
//! braces, `{name}` (any text, as short as possible), `{name:d}` (an
//! integer), `{name:g}` (a number) or `{name:enum}` (one of the values of a
//! registered list). A pattern matches the whole text of a step, literals
//! ignoring case, like the `parse` library behind behave.

use std::collections::HashMap;

/// The registered lists of values (`registered_type_definitions.json` of
/// the rules).
pub(crate) const ENUMS: &[(&str, &[&str])] = &[
    ("unique_or_identical", &["unique", "identical"]),
    ("value_or_type", &["value", "type"]),
    ("values_or_types", &["values", "types"]),
    ("from_to", &["from", "to"]),
    (
        "exist_or_not_exist",
        &["exists", "must exist", "does not exist", "must not exist"],
    ),
    (
        "include_or_exclude_subtypes",
        &["including subtypes", "excluding subtypes"],
    ),
    ("first_or_final", &["first", "final"]),
    (
        "geodetic_or_vertical_datum",
        &["geodetic datum", "vertical datum"],
    ),
    ("absence_or_presence", &["absence", "presence"]),
    (
        "equal_or_not_equal",
        &["=", "!=", "is not", "is", "must be", "must be not"],
    ),
    (
        "length_and_or_angle_units",
        &["length", "length and angle", "angle"],
    ),
    (
        "nested_sentences",
        &[
            "must nest only 1",
            "must not a list of only",
            "is nested by only 1",
            "is nested by a list of only",
        ],
    ),
    (
        "aggregated_or_contained_or_positioned",
        &["aggregated", "contained", "positioned"],
    ),
    (
        "prefix_condition",
        &["starts", "does not start", "must not start"],
    ),
    (
        "regex_condition",
        &["conforms", "does not conform", "must not conform"],
    ),
    ("maybe_and_following_that", &[" ", "and following that"]),
    ("display_entity", &[" ", "and display entity instance"]),
    (
        "property_set_or_element_quantity",
        &["IfcPropertySet", "IfcElementQuantity"],
    ),
    (
        "property_or_physical_quantity",
        &["IfcProperty", "IfcPhysicalQuantity"],
    ),
    (
        "continuity_type",
        &["position", "tangency", "cant gradient", "vertical gradient"],
    ),
    (
        "geodetic_or_vertical_datum",
        &["geodetic datum", "vertical datum"],
    ),
];

#[derive(Debug, Clone)]
enum Kind {
    Text,
    Int,
    Float,
    Enum(&'static [&'static str]),
}

#[derive(Debug, Clone)]
enum Token {
    Literal(Vec<char>),
    Field { name: String, kind: Kind },
}

/// A compiled step pattern.
#[derive(Debug, Clone)]
pub struct Pattern {
    pub source: &'static str,
    tokens: Vec<Token>,
}

/// The values of the fields of a matched step.
#[derive(Debug, Clone, Default)]
pub struct Args {
    values: HashMap<String, String>,
}

impl Args {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    /// A field the pattern always has.
    pub fn text(&self, name: &str) -> &str {
        self.get(name).unwrap_or("")
    }

    pub fn int(&self, name: &str) -> Option<i64> {
        self.get(name).and_then(|v| v.trim().parse().ok())
    }

    pub fn float(&self, name: &str) -> Option<f64> {
        self.get(name).and_then(|v| v.trim().parse().ok())
    }
}

impl Pattern {
    /// Compiles a pattern. Panics on an unknown field type: patterns are
    /// written in this crate, not read from input.
    pub fn new(source: &'static str) -> Pattern {
        let mut tokens = Vec::new();
        let mut lit = Vec::new();
        let mut chars = source.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '{' && chars.peek() == Some(&'{') {
                chars.next();
                lit.push('{');
            } else if c == '}' && chars.peek() == Some(&'}') {
                chars.next();
                lit.push('}');
            } else if c == '{' {
                let mut spec = String::new();
                for d in chars.by_ref() {
                    if d == '}' {
                        break;
                    }
                    spec.push(d);
                }
                if !lit.is_empty() {
                    tokens.push(Token::Literal(std::mem::take(&mut lit)));
                }
                let (name, ty) = spec.split_once(':').unwrap_or((&spec, ""));
                let kind = match ty {
                    "" => Kind::Text,
                    "d" => Kind::Int,
                    "g" => Kind::Float,
                    e => Kind::Enum(
                        ENUMS
                            .iter()
                            .find(|(n, _)| *n == e)
                            .map(|(_, v)| *v)
                            .unwrap_or_else(|| panic!("unknown field type {e} in {source}")),
                    ),
                };
                tokens.push(Token::Field {
                    name: name.to_string(),
                    kind,
                });
            } else {
                lit.push(c);
            }
        }
        if !lit.is_empty() {
            tokens.push(Token::Literal(lit));
        }
        Pattern { source, tokens }
    }

    /// The fields, if the pattern matches the whole of `text`.
    pub fn matches(&self, text: &str) -> Option<Args> {
        let chars: Vec<char> = text.chars().collect();
        let mut found = Vec::new();
        if self.go(0, &chars, 0, &mut found) {
            let mut args = Args::default();
            for (name, value) in found {
                args.values.entry(name).or_insert(value);
            }
            Some(args)
        } else {
            None
        }
    }

    fn go(&self, t: usize, text: &[char], at: usize, found: &mut Vec<(String, String)>) -> bool {
        let Some(token) = self.tokens.get(t) else {
            return at == text.len();
        };
        match token {
            Token::Literal(l) => {
                if at + l.len() > text.len() {
                    return false;
                }
                let same = l
                    .iter()
                    .zip(&text[at..at + l.len()])
                    .all(|(a, b)| a == b || a.to_lowercase().eq(b.to_lowercase()));
                same && self.go(t + 1, text, at + l.len(), found)
            }
            Token::Field { name, kind } => {
                let rest = &text[at..];
                let candidates: Vec<(usize, String)> = match kind {
                    Kind::Text => (1..=rest.len())
                        .map(|n| (n, rest[..n].iter().collect()))
                        .collect(),
                    Kind::Int => {
                        let mut v = Vec::new();
                        let sign = usize::from(matches!(rest.first(), Some('-' | '+' | ' ')));
                        let digits = rest[sign..]
                            .iter()
                            .take_while(|c| c.is_ascii_digit())
                            .count();
                        for n in (1..=digits).rev() {
                            v.push((sign + n, rest[..sign + n].iter().collect()));
                        }
                        v
                    }
                    Kind::Float => {
                        let mut v = Vec::new();
                        for n in (1..=rest.len().min(64)).rev() {
                            let s: String = rest[..n].iter().collect();
                            let ok = s.trim().parse::<f64>().is_ok()
                                && s.chars().all(|c| {
                                    c.is_ascii_digit()
                                        || matches!(c, '.' | '-' | '+' | 'e' | 'E' | ' ')
                                });
                            if ok {
                                v.push((n, s));
                            }
                        }
                        v
                    }
                    Kind::Enum(values) => values
                        .iter()
                        .filter_map(|v| {
                            let n = v.chars().count();
                            let s: String = rest.get(..n)?.iter().collect();
                            s.eq_ignore_ascii_case(v).then(|| (n, v.to_string()))
                        })
                        .collect(),
                };
                for (n, value) in candidates {
                    found.push((name.clone(), value));
                    if self.go(t + 1, text, at + n, found) {
                        return true;
                    }
                    found.pop();
                }
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_take_the_shortest_text() {
        let p = Pattern::new("Its attribute .{attribute}.");
        assert_eq!(
            p.matches("its attribute .Representation.")
                .unwrap()
                .text("attribute"),
            "Representation"
        );
        assert!(p.matches("Its attribute .A. [stored as 'x']").is_none());
        let p = Pattern::new(".{attribute}. ^{comparison_operator:equal_or_not_equal}^ {value}");
        let a = p
            .matches(".PredefinedType. ^is not^ 'USERDEFINED'")
            .unwrap();
        assert_eq!(a.text("comparison_operator"), "is not");
        assert_eq!(a.text("value"), "'USERDEFINED'");
        let p = Pattern::new("There must be {constraint} {num:d} instance(s) of .{entity}.");
        let a = p
            .matches("There must be at least 1 instance(s) of .IfcSite.")
            .unwrap();
        assert_eq!((a.text("constraint"), a.int("num")), ("at least", Some(1)));
    }
}
