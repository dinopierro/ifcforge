// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Lexing and parsing errors.

use crate::span::{LineIndex, Span};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorKind {
    SourceTooLarge,
    UnexpectedCharacter,
    UnterminatedRemark,
    UnterminatedString,
    InvalidEncodedString,
    InvalidBinary,
    InvalidNumber,
    IntegerOverflow,
    /// The parser found a token other than the ones it expected.
    Unexpected {
        expected: String,
        found: &'static str,
    },
    /// Nesting deeper than [`crate::parser::MAX_DEPTH`].
    TooDeep,
}

/// An error with its position in the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub span: Span,
}

impl Error {
    pub fn new(kind: ErrorKind, span: Span) -> Self {
        Self { kind, span }
    }

    /// Formats the error as `line:column: message`.
    pub fn display_with(&self, source: &str) -> String {
        let pos = LineIndex::new(source).line_col(self.span.start);
        format!("{pos}: {self}")
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.kind {
            ErrorKind::SourceTooLarge => write!(f, "source text larger than 4 GiB"),
            ErrorKind::UnexpectedCharacter => write!(f, "unexpected character"),
            ErrorKind::UnterminatedRemark => write!(f, "unterminated remark '(* ... *)'"),
            ErrorKind::UnterminatedString => write!(f, "unterminated string literal"),
            ErrorKind::InvalidEncodedString => {
                write!(
                    f,
                    "encoded string must contain groups of 8 hexadecimal digits"
                )
            }
            ErrorKind::InvalidBinary => write!(f, "binary literal must contain only 0 and 1"),
            ErrorKind::InvalidNumber => write!(f, "malformed numeric literal"),
            ErrorKind::IntegerOverflow => write!(f, "integer literal out of range"),
            ErrorKind::Unexpected { expected, found } => {
                write!(f, "expected {expected}, found {found}")
            }
            ErrorKind::TooDeep => write!(f, "nesting too deep"),
        }
    }
}

impl std::error::Error for Error {}
