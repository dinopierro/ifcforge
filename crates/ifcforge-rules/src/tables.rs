// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The tables the rules read (`gherkin/resources`, CSV), embedded in the
//! library.

use std::collections::HashMap;
use std::sync::OnceLock;

/// The text of a table, by its path under `resources` (`IFC4X3/x.csv`).
pub(crate) fn text(path: &str) -> Option<&'static str> {
    crate::embedded::RESOURCES
        .iter()
        .find(|(p, _)| p.eq_ignore_ascii_case(path))
        .map(|(_, t)| *t)
}

/// The first table whose path ends with `name` (`glob("resources/**/name")`).
pub(crate) fn find(name: &str) -> Option<&'static str> {
    crate::embedded::RESOURCES
        .iter()
        .find(|(p, _)| {
            p.rsplit('/')
                .next()
                .is_some_and(|f| f.eq_ignore_ascii_case(name))
        })
        .map(|(_, t)| *t)
}

/// The rows of a CSV text (fields in double quotes may hold commas,
/// line breaks and doubled quotes).
pub(crate) fn rows(text: &str, quote: char) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        if quoted {
            if c == quote {
                if chars.peek() == Some(&quote) {
                    field.push(quote);
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            c if c == quote => {
                quoted = true;
                any = true;
            }
            ',' => {
                row.push(std::mem::take(&mut field));
                any = true;
            }
            '\r' | '\n' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                if any || !field.is_empty() {
                    row.push(std::mem::take(&mut field));
                    out.push(std::mem::take(&mut row));
                }
                any = false;
            }
            c => {
                field.push(c);
                any = true;
            }
        }
    }
    if any || !field.is_empty() {
        row.push(field);
        out.push(row);
    }
    out
}

/// `csv.DictReader`: each row as header -> value (a repeated header keeps
/// the last value).
pub(crate) fn dicts(text: &str) -> Vec<HashMap<String, String>> {
    let mut r = rows(text, '"').into_iter();
    let Some(header) = r.next() else {
        return Vec::new();
    };
    r.map(|row| {
        let mut m = HashMap::new();
        for (i, h) in header.iter().enumerate() {
            m.insert(h.clone(), row.get(i).cloned().unwrap_or_default());
        }
        m
    })
    .collect()
}

/// The header of a table and its rows, in order.
pub(crate) fn ordered(text: &str) -> (Vec<String>, Vec<Vec<String>>) {
    let mut r = rows(text, '"').into_iter();
    let header = r.next().unwrap_or_default();
    (header, r.collect())
}

fn matrix(name: &str) -> HashMap<String, String> {
    find(name)
        .map(dicts)
        .and_then(|d| d.into_iter().next())
        .unwrap_or_default()
}

/// The attribute of a relationship pointing to the relating object.
pub(crate) fn relating_attribute(relationship: &str) -> Option<&'static str> {
    static M: OnceLock<HashMap<String, String>> = OnceLock::new();
    M.get_or_init(|| matrix("relating_entity_attributes.csv"))
        .get(relationship)
        .map(String::as_str)
}

/// The attribute of a relationship pointing to the related objects.
pub(crate) fn related_attribute(relationship: &str) -> Option<&'static str> {
    static M: OnceLock<HashMap<String, String>> = OnceLock::new();
    M.get_or_init(|| matrix("related_entity_attributes.csv"))
        .get(relationship)
        .map(String::as_str)
}

/// Both matrices, in order (relationship, attribute), for lookups by
/// supertype.
pub(crate) fn related_entries() -> &'static [(String, String)] {
    static M: OnceLock<Vec<(String, String)>> = OnceLock::new();
    M.get_or_init(|| {
        let (h, r) = find("related_entity_attributes.csv")
            .map(ordered)
            .unwrap_or_default();
        let row = r.into_iter().next().unwrap_or_default();
        h.into_iter().zip(row).collect()
    })
}

/// The first column of a single-column table of a schema
/// (`resources/IFC4X3/valid_X.csv`).
pub(crate) fn values(schema: &str, file: &str) -> Option<Vec<String>> {
    text(&format!("{schema}/{file}.csv")).map(|t| {
        rows(t, '"')
            .into_iter()
            .filter_map(|r| r.into_iter().next())
            .collect()
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn csv_fields() {
        let r = super::rows("a,\"b,c\",\"d\"\"e\"\r\nx,,z\n", '"');
        assert_eq!(r, vec![vec!["a", "b,c", "d\"e"], vec!["x", "", "z"]]);
        assert_eq!(
            super::relating_attribute("IfcRelAggregates"),
            Some("RelatingObject")
        );
        assert_eq!(
            super::related_attribute("IfcRelNests"),
            Some("RelatedObjects")
        );
    }
}
