// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The regular expressions the rules write (`Its value must not conform to
//! the expression /^[Pp][Ss][Ee][Tt]/`): literals, `.`, classes with
//! ranges and negation, `\d \w \s` and escaped characters, the anchors
//! `^ $` and the quantifiers `* + ? {n} {n,} {n,m}`, matched as Python's
//! `re.match` does (at the start of the text).

#[derive(Debug, Clone)]
enum Atom {
    Any,
    Char(char),
    Class {
        negated: bool,
        items: Vec<(char, char)>,
    },
    Start,
    End,
}

#[derive(Debug, Clone)]
struct Piece {
    atom: Atom,
    min: usize,
    max: usize,
}

#[derive(Debug, Clone)]
pub struct Regex {
    pieces: Vec<Piece>,
}

fn class_of(c: char) -> Option<Vec<(char, char)>> {
    Some(match c {
        'd' => vec![('0', '9')],
        'w' => vec![('a', 'z'), ('A', 'Z'), ('0', '9'), ('_', '_')],
        's' => vec![
            (' ', ' '),
            ('\t', '\t'),
            ('\n', '\n'),
            ('\r', '\r'),
            ('\x0b', '\x0c'),
        ],
        _ => return None,
    })
}

impl Regex {
    pub fn new(src: &str) -> Result<Regex, String> {
        let chars: Vec<char> = src.chars().collect();
        let mut i = 0;
        let mut pieces = Vec::new();
        while i < chars.len() {
            let c = chars[i];
            i += 1;
            let atom = match c {
                '^' => Atom::Start,
                '$' => Atom::End,
                '.' => Atom::Any,
                '\\' => {
                    let e = *chars.get(i).ok_or("trailing backslash")?;
                    i += 1;
                    match class_of(e) {
                        Some(items) => Atom::Class {
                            negated: false,
                            items,
                        },
                        None => match e {
                            'D' | 'W' | 'S' => Atom::Class {
                                negated: true,
                                items: class_of(e.to_ascii_lowercase()).unwrap_or_default(),
                            },
                            'n' => Atom::Char('\n'),
                            't' => Atom::Char('\t'),
                            other => Atom::Char(other),
                        },
                    }
                }
                '[' => {
                    let mut negated = false;
                    if chars.get(i) == Some(&'^') {
                        negated = true;
                        i += 1;
                    }
                    let mut items = Vec::new();
                    let mut first = true;
                    loop {
                        let c = *chars.get(i).ok_or("unterminated class")?;
                        i += 1;
                        if c == ']' && !first {
                            break;
                        }
                        first = false;
                        let lo = if c == '\\' {
                            let e = *chars.get(i).ok_or("trailing backslash")?;
                            i += 1;
                            if let Some(cl) = class_of(e) {
                                items.extend(cl);
                                continue;
                            }
                            e
                        } else {
                            c
                        };
                        if chars.get(i) == Some(&'-') && chars.get(i + 1).is_some_and(|c| *c != ']')
                        {
                            let hi = chars[i + 1];
                            i += 2;
                            items.push((lo, hi));
                        } else {
                            items.push((lo, lo));
                        }
                    }
                    Atom::Class { negated, items }
                }
                '(' | ')' | '|' => return Err(format!("'{c}' is not supported")),
                other => Atom::Char(other),
            };
            let (mut min, mut max) = (1, 1);
            match chars.get(i) {
                Some('*') => (min, max, i) = (0, usize::MAX, i + 1),
                Some('+') => (min, max, i) = (1, usize::MAX, i + 1),
                Some('?') => (min, max, i) = (0, 1, i + 1),
                Some('{') => {
                    let end = chars[i..]
                        .iter()
                        .position(|c| *c == '}')
                        .ok_or("unterminated {")?
                        + i;
                    let spec: String = chars[i + 1..end].iter().collect();
                    let (a, b) = match spec.split_once(',') {
                        Some((a, b)) => (a.trim().to_string(), Some(b.trim().to_string())),
                        None => (spec.trim().to_string(), None),
                    };
                    min = a.parse().map_err(|_| "bad repetition")?;
                    max = match b {
                        None => min,
                        Some(b) if b.is_empty() => usize::MAX,
                        Some(b) => b.parse().map_err(|_| "bad repetition")?,
                    };
                    i = end + 1;
                }
                _ => {}
            }
            pieces.push(Piece { atom, min, max });
        }
        Ok(Regex { pieces })
    }

    /// `re.match`: whether the expression matches at the start of `text`.
    pub fn matches_start(&self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        self.go(0, &chars, 0)
    }

    fn one(atom: &Atom, c: char) -> bool {
        match atom {
            Atom::Any => c != '\n',
            Atom::Char(x) => *x == c,
            Atom::Class { negated, items } => {
                items.iter().any(|(a, b)| *a <= c && c <= *b) != *negated
            }
            Atom::Start | Atom::End => false,
        }
    }

    fn go(&self, p: usize, text: &[char], at: usize) -> bool {
        let Some(piece) = self.pieces.get(p) else {
            return true;
        };
        match piece.atom {
            Atom::Start => return at == 0 && self.go(p + 1, text, at),
            Atom::End => return at == text.len() && self.go(p + 1, text, at),
            _ => {}
        }
        let mut n = 0;
        while n < piece.max && at + n < text.len() && Self::one(&piece.atom, text[at + n]) {
            n += 1;
        }
        loop {
            if n >= piece.min && self.go(p + 1, text, at + n) {
                return true;
            }
            if n == 0 || n <= piece.min {
                return false;
            }
            n -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Regex;

    #[test]
    fn pset_prefix() {
        let r = Regex::new("^[Pp][Ss][Ee][Tt]").unwrap();
        assert!(r.matches_start("pset_X"));
        assert!(r.matches_start("PSet"));
        assert!(!r.matches_start("XPset"));
        let r = Regex::new(r"\d{2,3}x$").unwrap();
        assert!(r.matches_start("123x"));
        assert!(!r.matches_start("1x"));
    }
}
