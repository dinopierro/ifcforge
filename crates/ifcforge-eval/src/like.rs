// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The LIKE operator (ISO 10303-11, 12.2.5).
//!
//! Pattern characters: `@` any letter, `^` an upper-case letter, `?` any
//! character, `&` the rest of the string (any number of characters, at
//! the end), `#` a digit, `$` any number of characters forming a word
//! (non-blank), `*` any number of characters, `\` makes the next pattern
//! character literal, `!` a lower-case letter. Other characters match
//! themselves.

/// Whether `s` matches `pattern`.
pub fn like(s: &str, pattern: &str) -> bool {
    let s: Vec<char> = s.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    // Memo over (i, j) keeps the match polynomial.
    let mut memo = vec![None; (s.len() + 1) * (p.len() + 1)];
    matches(&s, &p, 0, 0, &mut memo)
}

fn matches(s: &[char], p: &[char], i: usize, j: usize, memo: &mut Vec<Option<bool>>) -> bool {
    let key = i * (p.len() + 1) + j;
    if let Some(r) = memo[key] {
        return r;
    }
    let r = if j == p.len() {
        i == s.len()
    } else {
        match p[j] {
            '*' | '&' => (i..=s.len()).any(|k| matches(s, p, k, j + 1, memo)),
            '$' => {
                let mut k = i;
                let mut ok = false;
                while k <= s.len() {
                    if matches(s, p, k, j + 1, memo) {
                        ok = true;
                        break;
                    }
                    if k < s.len() && !s[k].is_whitespace() {
                        k += 1;
                    } else {
                        break;
                    }
                }
                ok
            }
            '\\' if j + 1 < p.len() => {
                i < s.len() && s[i] == p[j + 1] && matches(s, p, i + 1, j + 2, memo)
            }
            c => {
                i < s.len()
                    && match c {
                        '@' => s[i].is_alphabetic(),
                        '^' => s[i].is_uppercase(),
                        '!' => s[i].is_lowercase(),
                        '?' => true,
                        '#' => s[i].is_ascii_digit(),
                        c => s[i] == c,
                    }
                    && matches(s, p, i + 1, j + 1, memo)
            }
        }
    };
    memo[key] = Some(r);
    r
}

#[cfg(test)]
mod tests {
    use super::like;

    #[test]
    fn patterns() {
        assert!(like("ABC12", "^@@##"));
        assert!(like("Abc", "^!!"));
        assert!(!like("abc", "^!!"));
        assert!(like("hello world", "h*d"));
        assert!(like("a.b", "a\\.b"));
        assert!(like("x", "?"));
        assert!(!like("xy", "?"));
        assert!(like("word rest", "$ rest"));
        assert!(!like("two words rest", "$ rest"));
        assert!(like("", "*"));
        assert!(like("abc", "a&"));
    }
}
