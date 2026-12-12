// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Decoded parameters and instances (ISO 10303-21, clauses 6 and 11).

use crate::lexer::{LexError, Lexer, Token};
use crate::strings::decode_string;

/// Maximum nesting of lists and typed parameters.
pub const MAX_DEPTH: u32 = 128;

/// A parameter value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// `$`: unset optional attribute.
    Null,
    /// `*`: attribute redeclared as derived in a subtype.
    Derived,
    Integer(i64),
    Real(f64),
    String(String),
    Binary(Binary),
    /// `.NAME.`: enumeration item or BOOLEAN/LOGICAL value (`T`, `F`, `U`).
    Enumeration(String),
    /// `#123`
    Ref(u64),
    /// `#NAME` (edition 3).
    ConstantRef(String),
    /// `@123` (edition 3).
    ValueRef(u64),
    /// `@NAME` (edition 3).
    ConstantValueRef(String),
    /// `TYPE(value)`: a value of a defined type in a SELECT context.
    Typed(String, Box<Value>),
    List(Vec<Value>),
}

/// A bit string of `bits` bits, big-endian and right-aligned in `bytes`
/// (the padding bits at the start of the first byte are zero).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binary {
    pub bits: usize,
    pub bytes: Vec<u8>,
}

/// `NAME(params)`: a simple record or one partial entity of a complex one.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub name: String,
    pub params: Vec<Value>,
}

/// The right-hand side of an entity instance.
#[derive(Debug, Clone, PartialEq)]
pub enum InstanceBody {
    /// `#1 = NAME(...);`
    Simple(Record),
    /// `#1 = (A(...) B(...));` (external mapping of a complex instance).
    Complex(Vec<Record>),
}

impl InstanceBody {
    /// The values the instance holds, nested ones included (to about eight
    /// levels): a measure of the memory it takes once decoded.
    pub fn value_count(&self) -> usize {
        fn values(v: &Value, depth: u32) -> usize {
            match v {
                Value::List(items) if depth < 8 => {
                    1 + items.iter().map(|x| values(x, depth + 1)).sum::<usize>()
                }
                Value::List(items) => 1 + items.len(),
                Value::Typed(_, inner) => 1 + values(inner, depth + 1),
                _ => 1,
            }
        }
        self.records()
            .iter()
            .map(|r| 1 + r.params.iter().map(|p| values(p, 0)).sum::<usize>())
            .sum()
    }

    /// The records, one for a simple instance.
    pub fn records(&self) -> &[Record] {
        match self {
            InstanceBody::Simple(r) => std::slice::from_ref(r),
            InstanceBody::Complex(v) => v,
        }
    }

    /// The records, mutable.
    pub fn records_mut(&mut self) -> &mut [Record] {
        match self {
            InstanceBody::Simple(r) => std::slice::from_mut(r),
            InstanceBody::Complex(v) => v,
        }
    }
}

/// A problem met while decoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeError {
    /// Offset in the decoded bytes.
    pub offset: usize,
    pub message: String,
}

impl From<LexError> for DecodeError {
    fn from(e: LexError) -> Self {
        DecodeError {
            offset: e.offset,
            message: e.message,
        }
    }
}

/// Parser over the tokens of one statement.
#[derive(Debug)]
pub(crate) struct Parser<'a> {
    lexer: Lexer<'a>,
    peeked: Option<(usize, Token<'a>)>,
    /// Problems in string literals, kept (tolerant) or fatal (strict).
    pub strict: bool,
    pub warnings: Vec<DecodeError>,
}

impl<'a> Parser<'a> {
    pub(crate) fn new(src: &'a [u8], strict: bool) -> Self {
        Self {
            lexer: Lexer::new(src),
            peeked: None,
            strict,
            warnings: Vec::new(),
        }
    }

    pub(crate) fn peek(&mut self) -> Result<Token<'a>, DecodeError> {
        if self.peeked.is_none() {
            self.peeked = Some(self.lexer.next_token()?);
        }
        Ok(self.peeked.map_or(Token::Eof, |(_, t)| t))
    }

    pub(crate) fn next(&mut self) -> Result<(usize, Token<'a>), DecodeError> {
        match self.peeked.take() {
            Some(t) => Ok(t),
            None => Ok(self.lexer.next_token()?),
        }
    }

    pub(crate) fn offset(&self) -> usize {
        self.peeked.map_or(self.lexer.offset(), |(o, _)| o)
    }

    pub(crate) fn error<T>(&self, message: impl Into<String>) -> Result<T, DecodeError> {
        Err(DecodeError {
            offset: self.offset(),
            message: message.into(),
        })
    }

    pub(crate) fn expect(&mut self, want: Token<'_>, what: &str) -> Result<(), DecodeError> {
        let (offset, t) = self.next()?;
        if t == want {
            Ok(())
        } else {
            Err(DecodeError {
                offset,
                message: format!("expected {what}, found {}", describe(&t)),
            })
        }
    }

    pub(crate) fn keyword(&mut self) -> Result<&'a [u8], DecodeError> {
        match self.next()? {
            (_, Token::Keyword(k)) => Ok(k),
            (offset, t) => Err(DecodeError {
                offset,
                message: format!("expected a keyword, found {}", describe(&t)),
            }),
        }
    }

    /// `( [param {, param}] )`
    pub(crate) fn params(&mut self, depth: u32) -> Result<Vec<Value>, DecodeError> {
        self.expect(Token::LParen, "'('")?;
        let mut out = Vec::new();
        if self.peek()? == Token::RParen {
            self.next()?;
            return Ok(out);
        }
        loop {
            out.push(self.value(depth)?);
            match self.next()? {
                (_, Token::Comma) => {}
                (_, Token::RParen) => return Ok(out),
                (offset, t) => {
                    return Err(DecodeError {
                        offset,
                        message: format!("expected ',' or ')', found {}", describe(&t)),
                    });
                }
            }
        }
    }

    pub(crate) fn value(&mut self, depth: u32) -> Result<Value, DecodeError> {
        if depth > MAX_DEPTH {
            return self.error("parameters nested too deeply");
        }
        let (offset, t) = self.next()?;
        Ok(match t {
            Token::Dollar => Value::Null,
            Token::Star => Value::Derived,
            Token::Integer(v) => Value::Integer(v),
            Token::Real(v) => Value::Real(v),
            Token::String(raw) => {
                let d = decode_string(raw);
                if let Some(message) = d.problem {
                    let e = DecodeError { offset, message };
                    if self.strict {
                        return Err(e);
                    }
                    self.warnings.push(e);
                }
                Value::String(d.text)
            }
            Token::Binary(hex) => Value::Binary(binary(hex)),
            Token::Enumeration(name) => Value::Enumeration(upper(name)),
            Token::InstanceName(n) => Value::Ref(n),
            Token::ConstantInstance(n) => Value::ConstantRef(upper(n)),
            Token::ValueName(n) => Value::ValueRef(n),
            Token::ConstantValue(n) => Value::ConstantValueRef(upper(n)),
            Token::LParen => {
                self.peeked = Some((offset, Token::LParen));
                Value::List(self.params(depth + 1)?)
            }
            Token::Keyword(k) => {
                self.expect(Token::LParen, "'(' after a type name")?;
                let inner = self.value(depth + 1)?;
                self.expect(Token::RParen, "')' closing a typed parameter")?;
                Value::Typed(upper(k), Box::new(inner))
            }
            t => {
                return Err(DecodeError {
                    offset,
                    message: format!("expected a parameter, found {}", describe(&t)),
                });
            }
        })
    }

    /// `NAME(params)`
    pub(crate) fn record(&mut self) -> Result<Record, DecodeError> {
        let name = upper(self.keyword()?);
        let params = self.params(0)?;
        Ok(Record { name, params })
    }
}

pub(crate) fn upper(name: &[u8]) -> String {
    String::from_utf8_lossy(name).to_ascii_uppercase()
}

fn binary(hex: &[u8]) -> Binary {
    // The lexer guarantees hex digits and a first digit 0..=3: the number
    // of unused (leading) bits of the first hex digit that follows.
    let unused = (hex[0] - b'0') as usize;
    let mut nibbles: Vec<u8> = hex[1..]
        .iter()
        .map(|&c| (c as char).to_digit(16).unwrap_or(0) as u8)
        .collect();
    let bits = (nibbles.len() * 4).saturating_sub(unused);
    if nibbles.len() % 2 == 1 {
        nibbles.insert(0, 0);
    }
    let mut bytes: Vec<u8> = nibbles.chunks(2).map(|p| p[0] << 4 | p[1]).collect();
    let padding = bytes.len() * 8 - bits;
    if let Some(first) = bytes.first_mut() {
        if padding < 8 {
            *first &= 0xFF >> padding;
        }
    }
    Binary { bits, bytes }
}

pub(crate) fn describe(t: &Token<'_>) -> String {
    match t {
        Token::Keyword(k) => format!("'{}'", String::from_utf8_lossy(k)),
        Token::InstanceName(n) => format!("'#{n}'"),
        Token::ValueName(n) => format!("'@{n}'"),
        Token::ConstantInstance(_) | Token::ConstantValue(_) => "a constant name".into(),
        Token::Integer(_) | Token::Real(_) => "a number".into(),
        Token::String(_) => "a string".into(),
        Token::Binary(_) => "a binary".into(),
        Token::Enumeration(_) => "an enumeration".into(),
        Token::Resource(_) => "a resource reference".into(),
        Token::Dollar => "'$'".into(),
        Token::Star => "'*'".into(),
        Token::LParen => "'('".into(),
        Token::RParen => "')'".into(),
        Token::Comma => "','".into(),
        Token::Equals => "'='".into(),
        Token::Semicolon => "';'".into(),
        Token::Eof => "the end of the statement".into(),
    }
}

/// An entity instance: `#id = body;`.
#[derive(Debug, Clone, PartialEq)]
pub struct Instance {
    pub id: u64,
    pub body: InstanceBody,
    /// String problems kept in tolerant mode.
    pub warnings: Vec<DecodeError>,
}

/// Decodes one entity instance statement, `;` included or not.
pub fn decode_instance(src: &[u8], strict: bool) -> Result<Instance, DecodeError> {
    let mut p = Parser::new(src, strict);
    let id = match p.next()? {
        (_, Token::InstanceName(n)) => n,
        (offset, t) => {
            return Err(DecodeError {
                offset,
                message: format!("expected an instance name, found {}", describe(&t)),
            });
        }
    };
    p.expect(Token::Equals, "'='")?;
    let body = if p.peek()? == Token::LParen {
        p.next()?;
        let mut records = Vec::new();
        while p.peek()? != Token::RParen {
            records.push(p.record()?);
        }
        p.next()?;
        if records.is_empty() {
            return p.error("complex instance without partial entities");
        }
        InstanceBody::Complex(records)
    } else {
        InstanceBody::Simple(p.record()?)
    };
    match p.next()? {
        (_, Token::Semicolon | Token::Eof) => {}
        (offset, t) => {
            return Err(DecodeError {
                offset,
                message: format!("expected ';', found {}", describe(&t)),
            });
        }
    }
    if p.peek()? != Token::Eof {
        return p.error("text after the end of the instance");
    }
    Ok(Instance {
        id,
        body,
        warnings: p.warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_and_complex() {
        let i = decode_instance(
            b"#5 = IFCX('a\\X\\E9', $, *, .t., (1, (2.5)), \"20F\", #9, IFCLABEL('b'), ());",
            true,
        )
        .unwrap();
        assert_eq!(i.id, 5);
        let InstanceBody::Simple(r) = &i.body else {
            panic!()
        };
        assert_eq!(r.name, "IFCX");
        assert_eq!(
            r.params,
            vec![
                Value::String("aé".into()),
                Value::Null,
                Value::Derived,
                Value::Enumeration("T".into()),
                Value::List(vec![Value::Integer(1), Value::List(vec![Value::Real(2.5)])]),
                Value::Binary(Binary {
                    bits: 6,
                    bytes: vec![0x0F]
                }),
                Value::Ref(9),
                Value::Typed("IFCLABEL".into(), Box::new(Value::String("b".into()))),
                Value::List(vec![]),
            ]
        );
        let c = decode_instance(b"#1=(A()B(1)C((#2)))", true).unwrap();
        assert_eq!(
            c.body
                .records()
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            ["A", "B", "C"]
        );
    }

    #[test]
    fn strings_strict_and_tolerant() {
        let src = "#1=X('caf\u{e9}');".as_bytes();
        assert!(decode_instance(src, true).is_err());
        let i = decode_instance(src, false).unwrap();
        assert_eq!(i.warnings.len(), 1);
    }

    #[test]
    fn malformed() {
        for bad in [
            "#1=X(",
            "#1=X(1,)",
            "#1 X()",
            "#1=()",
            "#1=X() #2",
            "#1=X(1 2)",
            "X()",
            "#1=X(Y)",
            "#1=X(Y(1,2))",
        ] {
            assert!(decode_instance(bad.as_bytes(), false).is_err(), "{bad}");
        }
        let deep = format!("#1=X({}{});", "(".repeat(1000), ")".repeat(1000));
        assert!(decode_instance(deep.as_bytes(), false).is_err());
    }
}
