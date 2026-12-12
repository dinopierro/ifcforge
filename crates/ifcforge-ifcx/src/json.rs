// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Writing JSON text: strings, numbers, and nothing else is needed.

use std::fmt::Write;

/// Appends `s` as a JSON string.
pub fn string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Appends a real number: the shortest text that reads back the same, or
/// 0 for what JSON cannot hold (NaN, infinities).
pub fn real(out: &mut String, v: f64) {
    if !v.is_finite() {
        out.push('0');
    } else if v == v.trunc() && v.abs() < 1e15 {
        // Whole numbers without a fraction (and -0 as 0).
        let _ = write!(out, "{}", v as i64);
    } else {
        let _ = write!(out, "{v}");
    }
}

/// Appends a coordinate, rounded to the micrometre (metres).
pub fn coordinate(out: &mut String, v: f64) {
    let r = (v * 1e6).round() / 1e6;
    real(out, if r == 0.0 { 0.0 } else { r });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_and_numbers() {
        let mut s = String::new();
        string(&mut s, "a\"b\\c\nd\u{1}é");
        assert_eq!(s, "\"a\\\"b\\\\c\\nd\\u0001é\"");
        let mut s = String::new();
        real(&mut s, 2.0);
        s.push(',');
        real(&mut s, 0.1);
        s.push(',');
        real(&mut s, f64::NAN);
        s.push(',');
        coordinate(&mut s, 1.000_000_4);
        s.push(',');
        coordinate(&mut s, -0.000_000_1);
        assert_eq!(s, "2,0.1,0,1,0");
    }
}
