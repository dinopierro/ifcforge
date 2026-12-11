// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Gherkin: the subset the IFC rules use. Features with tags and a
//! description, a background, scenarios and scenario outlines (expanded
//! here, one scenario per row of their examples), and steps.

/// The kind of a step; `And` and `But` take the kind of the step before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    Given,
    When,
    Then,
}

#[derive(Debug, Clone)]
pub struct Step {
    pub kind: StepKind,
    /// The text after the keyword.
    pub text: String,
    /// The line in the feature file (1-based).
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct Scenario {
    pub name: String,
    pub tags: Vec<String>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone)]
pub struct Feature {
    /// The name after `Feature:`, as `ALB001 - Alignment layout`.
    pub name: String,
    pub tags: Vec<String>,
    pub description: String,
    pub background: Vec<Step>,
    pub scenarios: Vec<Scenario>,
}

impl Feature {
    /// The rule code at the start of the name (`ALB001`).
    pub fn code(&self) -> &str {
        let n = self.name.trim();
        let end = n
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(n.len());
        &n[..end]
    }

    /// Whether a tag is present (without `@`, case-insensitive).
    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t.eq_ignore_ascii_case(tag))
    }

    /// The version of the rule, from its `@versionN` tag.
    pub fn version(&self) -> Option<u32> {
        self.tags
            .iter()
            .find_map(|t| t.strip_prefix("version").and_then(|v| v.parse().ok()))
    }
}

/// An error in a feature file.
#[derive(Debug, Clone, PartialEq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

enum Section {
    None,
    Feature,
    Background,
    Scenario,
    Outline { steps_end: bool },
}

struct Outline {
    name: String,
    tags: Vec<String>,
    steps: Vec<Step>,
    header: Option<Vec<String>>,
    rows: Vec<Vec<String>>,
}

fn cells(line: &str) -> Vec<String> {
    let inner = line.trim().trim_start_matches('|');
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    inner.split('|').map(|c| c.trim().to_string()).collect()
}

fn substitute(text: &str, header: &[String], row: &[String]) -> String {
    let mut s = text.to_string();
    for (h, v) in header.iter().zip(row) {
        s = s.replace(&format!("<{h}>"), v);
    }
    s
}

fn finish_outline(o: Outline, out: &mut Vec<Scenario>) {
    let Some(header) = o.header else {
        return;
    };
    for row in &o.rows {
        out.push(Scenario {
            name: substitute(&o.name, &header, row),
            tags: o.tags.clone(),
            steps: o
                .steps
                .iter()
                .map(|s| Step {
                    kind: s.kind,
                    text: substitute(&s.text, &header, row),
                    line: s.line,
                })
                .collect(),
        });
    }
}

/// Reads a feature file.
pub fn parse(text: &str) -> Result<Feature, ParseError> {
    let mut feature = Feature {
        name: String::new(),
        tags: Vec::new(),
        description: String::new(),
        background: Vec::new(),
        scenarios: Vec::new(),
    };
    let mut pending_tags: Vec<String> = Vec::new();
    let mut section = Section::None;
    let mut outline: Option<Outline> = None;
    let mut last_kind = StepKind::Given;
    let mut in_doc = false;
    for (i, raw) in text.lines().enumerate() {
        let line_no = i + 1;
        let line = raw.trim();
        let err = |m: &str| ParseError {
            line: line_no,
            message: m.to_string(),
        };
        if line.starts_with("\"\"\"") || line.starts_with("```") {
            in_doc = !in_doc;
            continue;
        }
        if in_doc || line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('@') {
            for t in line.split_whitespace() {
                if let Some(t) = t.strip_prefix('@') {
                    pending_tags.push(t.to_string());
                } else if t.starts_with('#') {
                    break;
                }
            }
            continue;
        }
        let keyword = |k: &str| line.strip_prefix(k).map(str::trim).map(str::to_string);
        if let Some(name) = keyword("Feature:") {
            feature.name = name;
            feature.tags = std::mem::take(&mut pending_tags);
            section = Section::Feature;
            continue;
        }
        if keyword("Background:").is_some() {
            section = Section::Background;
            continue;
        }
        if let Some(name) = keyword("Scenario Outline:").or_else(|| keyword("Scenario Template:")) {
            if let Some(o) = outline.take() {
                finish_outline(o, &mut feature.scenarios);
            }
            outline = Some(Outline {
                name,
                tags: std::mem::take(&mut pending_tags),
                steps: Vec::new(),
                header: None,
                rows: Vec::new(),
            });
            section = Section::Outline { steps_end: false };
            continue;
        }
        if let Some(name) = keyword("Scenario:").or_else(|| keyword("Example:")) {
            if let Some(o) = outline.take() {
                finish_outline(o, &mut feature.scenarios);
            }
            feature.scenarios.push(Scenario {
                name,
                tags: std::mem::take(&mut pending_tags),
                steps: Vec::new(),
            });
            section = Section::Scenario;
            continue;
        }
        if keyword("Examples:").is_some() || keyword("Scenarios:").is_some() {
            if outline.is_none() {
                return Err(err("Examples outside a scenario outline"));
            }
            pending_tags.clear();
            section = Section::Outline { steps_end: true };
            continue;
        }
        if line.starts_with('|') {
            match (&section, outline.as_mut()) {
                (Section::Outline { steps_end: true }, Some(o)) => {
                    let c = cells(line);
                    if o.header.is_none() {
                        o.header = Some(c);
                    } else {
                        o.rows.push(c);
                    }
                }
                _ => return Err(err("a table after a step is not supported")),
            }
            continue;
        }
        let step = [
            ("Given ", Some(StepKind::Given)),
            ("When ", Some(StepKind::When)),
            ("Then ", Some(StepKind::Then)),
            ("And ", None),
            ("But ", None),
            ("* ", None),
        ]
        .iter()
        .find_map(|(k, kind)| line.strip_prefix(k).map(|rest| (rest.trim(), *kind)));
        match (step, &section) {
            (
                Some((rest, kind)),
                Section::Background | Section::Scenario | Section::Outline { steps_end: false },
            ) => {
                let kind = kind.unwrap_or(last_kind);
                last_kind = kind;
                let s = Step {
                    kind,
                    text: rest.to_string(),
                    line: line_no,
                };
                match section {
                    Section::Background => feature.background.push(s),
                    Section::Scenario => feature.scenarios.last_mut().unwrap().steps.push(s),
                    _ => outline.as_mut().unwrap().steps.push(s),
                }
            }
            (Some(_), _) => return Err(err("a step outside a scenario")),
            (None, Section::Feature) => {
                if !feature.description.is_empty() {
                    feature.description.push('\n');
                }
                feature.description.push_str(line);
            }
            // Descriptions of scenarios and backgrounds.
            (None, _) => {}
        }
    }
    if let Some(o) = outline.take() {
        finish_outline(o, &mut feature.scenarios);
    }
    if feature.name.is_empty() {
        return Err(ParseError {
            line: 1,
            message: "no Feature".into(),
        });
    }
    Ok(feature)
}
