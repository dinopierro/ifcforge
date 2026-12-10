// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Lexer for EXPRESS (ISO 10303-11:2004, Annex A.1).
//!
//! Works directly on bytes and produces compact tokens (12 bytes each) that
//! refer back to the source by span: no allocation per token. Keywords are
//! case-insensitive, as the standard requires.

use crate::error::{Error, ErrorKind};
use crate::span::Span;

macro_rules! keywords {
    ($($variant:ident = $text:literal,)*) => {
        /// EXPRESS reserved words (ISO 10303-11:2004, 7.2).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Kw { $($variant,)* }

        impl Kw {
            pub fn as_str(self) -> &'static str {
                match self { $(Kw::$variant => $text,)* }
            }

            /// Looks up an identifier, given in upper case.
            fn from_upper(s: &str) -> Option<Kw> {
                match s { $($text => Some(Kw::$variant),)* _ => None }
            }
        }
    };
}

keywords! {
    Abs = "ABS", Abstract = "ABSTRACT", Acos = "ACOS", Aggregate = "AGGREGATE",
    Alias = "ALIAS", And = "AND", AndOr = "ANDOR", Array = "ARRAY", As = "AS",
    Asin = "ASIN", Atan = "ATAN", Bag = "BAG", BasedOn = "BASED_ON", Begin = "BEGIN",
    Binary = "BINARY", Blength = "BLENGTH", Boolean = "BOOLEAN", By = "BY",
    Case = "CASE", Constant = "CONSTANT", ConstE = "CONST_E", Cos = "COS",
    Derive = "DERIVE", Div = "DIV", Else = "ELSE", End = "END",
    EndAlias = "END_ALIAS", EndCase = "END_CASE", EndConstant = "END_CONSTANT",
    EndEntity = "END_ENTITY", EndFunction = "END_FUNCTION", EndIf = "END_IF",
    EndLocal = "END_LOCAL", EndProcedure = "END_PROCEDURE", EndRepeat = "END_REPEAT",
    EndRule = "END_RULE", EndSchema = "END_SCHEMA",
    EndSubtypeConstraint = "END_SUBTYPE_CONSTRAINT", EndType = "END_TYPE",
    Entity = "ENTITY", Enumeration = "ENUMERATION", Escape = "ESCAPE",
    Exists = "EXISTS", Exp = "EXP", Extensible = "EXTENSIBLE", False = "FALSE",
    Fixed = "FIXED", For = "FOR", Format = "FORMAT", From = "FROM",
    Function = "FUNCTION", Generic = "GENERIC", GenericEntity = "GENERIC_ENTITY",
    Hibound = "HIBOUND", Hiindex = "HIINDEX", If = "IF", In = "IN", Insert = "INSERT",
    Integer = "INTEGER", Inverse = "INVERSE", Length = "LENGTH", Like = "LIKE",
    List = "LIST", Lobound = "LOBOUND", Local = "LOCAL", Log = "LOG", Log10 = "LOG10",
    Log2 = "LOG2", Logical = "LOGICAL", Loindex = "LOINDEX", Mod = "MOD", Not = "NOT",
    Number = "NUMBER", Nvl = "NVL", Odd = "ODD", Of = "OF", OneOf = "ONEOF",
    Optional = "OPTIONAL", Or = "OR", Otherwise = "OTHERWISE", Pi = "PI",
    Procedure = "PROCEDURE", Query = "QUERY", Real = "REAL", Reference = "REFERENCE",
    Remove = "REMOVE", Renamed = "RENAMED", Repeat = "REPEAT", Return = "RETURN",
    RolesOf = "ROLESOF", Rule = "RULE", Schema = "SCHEMA", Select = "SELECT",
    SelfKw = "SELF", Set = "SET", Sin = "SIN", SizeOf = "SIZEOF", Skip = "SKIP",
    Sqrt = "SQRT", String = "STRING", Subtype = "SUBTYPE",
    SubtypeConstraint = "SUBTYPE_CONSTRAINT", Supertype = "SUPERTYPE", Tan = "TAN",
    Then = "THEN", To = "TO", TotalOver = "TOTAL_OVER", True = "TRUE", Type = "TYPE",
    TypeOf = "TYPEOF", Unique = "UNIQUE", Unknown = "UNKNOWN", Until = "UNTIL",
    Use = "USE", UsedIn = "USEDIN", Value = "VALUE", ValueIn = "VALUE_IN",
    ValueUnique = "VALUE_UNIQUE", Var = "VAR", Where = "WHERE", While = "WHILE",
    With = "WITH", Xor = "XOR",
}

impl Kw {
    /// Built-in functions (ISO 10303-11, clause 15).
    pub fn is_builtin_function(self) -> bool {
        matches!(
            self,
            Kw::Abs
                | Kw::Acos
                | Kw::Asin
                | Kw::Atan
                | Kw::Blength
                | Kw::Cos
                | Kw::Exists
                | Kw::Exp
                | Kw::Format
                | Kw::Hibound
                | Kw::Hiindex
                | Kw::Length
                | Kw::Lobound
                | Kw::Loindex
                | Kw::Log
                | Kw::Log2
                | Kw::Log10
                | Kw::Nvl
                | Kw::Odd
                | Kw::RolesOf
                | Kw::Sin
                | Kw::SizeOf
                | Kw::Sqrt
                | Kw::Tan
                | Kw::TypeOf
                | Kw::UsedIn
                | Kw::Value
                | Kw::ValueIn
                | Kw::ValueUnique
        )
    }

    /// Built-in procedures (ISO 10303-11, clause 16).
    pub fn is_builtin_procedure(self) -> bool {
        matches!(self, Kw::Insert | Kw::Remove)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Ident,
    Keyword(Kw),
    Integer,
    Real,
    /// `'...'`
    SimpleString,
    /// `"..."`
    EncodedString,
    /// `%0101`
    Binary,
    Semi,
    Colon,
    Comma,
    Dot,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Eq,
    Lt,
    Gt,
    Le,
    Ge,
    Ne,
    Plus,
    Minus,
    Star,
    Slash,
    /// `**`
    Pow,
    /// `||`
    Concat,
    /// `|`
    Bar,
    /// `\`
    Backslash,
    /// `:=`
    Assign,
    /// `:=:`
    InstanceEq,
    /// `:<>:`
    InstanceNe,
    /// `<*`
    LtStar,
    /// `?`
    Question,
    Eof,
}

impl TokenKind {
    pub fn describe(self) -> &'static str {
        match self {
            TokenKind::Ident => "identifier",
            TokenKind::Keyword(k) => k.as_str(),
            TokenKind::Integer => "integer literal",
            TokenKind::Real => "real literal",
            TokenKind::SimpleString | TokenKind::EncodedString => "string literal",
            TokenKind::Binary => "binary literal",
            TokenKind::Semi => "';'",
            TokenKind::Colon => "':'",
            TokenKind::Comma => "','",
            TokenKind::Dot => "'.'",
            TokenKind::LParen => "'('",
            TokenKind::RParen => "')'",
            TokenKind::LBracket => "'['",
            TokenKind::RBracket => "']'",
            TokenKind::LBrace => "'{'",
            TokenKind::RBrace => "'}'",
            TokenKind::Eq => "'='",
            TokenKind::Lt => "'<'",
            TokenKind::Gt => "'>'",
            TokenKind::Le => "'<='",
            TokenKind::Ge => "'>='",
            TokenKind::Ne => "'<>'",
            TokenKind::Plus => "'+'",
            TokenKind::Minus => "'-'",
            TokenKind::Star => "'*'",
            TokenKind::Slash => "'/'",
            TokenKind::Pow => "'**'",
            TokenKind::Concat => "'||'",
            TokenKind::Bar => "'|'",
            TokenKind::Backslash => "'\\'",
            TokenKind::Assign => "':='",
            TokenKind::InstanceEq => "':=:'",
            TokenKind::InstanceNe => "':<>:'",
            TokenKind::LtStar => "'<*'",
            TokenKind::Question => "'?'",
            TokenKind::Eof => "end of input",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

/// Maximum accepted source size. Spans are `u32`.
pub const MAX_SOURCE_LEN: usize = u32::MAX as usize - 1;

/// Splits `source` into tokens. The last token is always [`TokenKind::Eof`].
pub fn tokenize(source: &str) -> Result<Vec<Token>, Error> {
    if source.len() > MAX_SOURCE_LEN {
        return Err(Error::new(ErrorKind::SourceTooLarge, Span::default()));
    }
    let mut lexer = Lexer {
        src: source.as_bytes(),
        pos: 0,
    };
    // Rough estimate (one token every ~6 bytes) to avoid repeated growth.
    let mut tokens = Vec::with_capacity(source.len() / 6 + 1);
    loop {
        let tok = lexer.next_token()?;
        tokens.push(tok);
        if tok.kind == TokenKind::Eof {
            return Ok(tokens);
        }
    }
}

struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
}

impl Lexer<'_> {
    fn peek(&self, ahead: usize) -> u8 {
        self.src.get(self.pos + ahead).copied().unwrap_or(0)
    }

    fn span_from(&self, start: usize) -> Span {
        Span::new(start as u32, self.pos as u32)
    }

    fn err(&self, kind: ErrorKind, start: usize) -> Error {
        Error::new(kind, self.span_from(start))
    }

    /// Skips white space, tail remarks (`-- ...`) and embedded remarks
    /// (`(* ... *)`, which may be nested).
    fn skip_trivia(&mut self) -> Result<(), Error> {
        loop {
            match self.peek(0) {
                b' ' | b'\t' | b'\r' | b'\n' | 0x0B | 0x0C => self.pos += 1,
                b'-' if self.peek(1) == b'-' => {
                    while self.pos < self.src.len() && self.src[self.pos] != b'\n' {
                        self.pos += 1;
                    }
                }
                b'(' if self.peek(1) == b'*' => {
                    let start = self.pos;
                    self.pos += 2;
                    let mut depth = 1u32;
                    while depth > 0 {
                        if self.pos >= self.src.len() {
                            return Err(self.err(ErrorKind::UnterminatedRemark, start));
                        }
                        if self.peek(0) == b'(' && self.peek(1) == b'*' {
                            depth += 1;
                            self.pos += 2;
                        } else if self.peek(0) == b'*' && self.peek(1) == b')' {
                            depth -= 1;
                            self.pos += 2;
                        } else {
                            self.pos += 1;
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn next_token(&mut self) -> Result<Token, Error> {
        self.skip_trivia()?;
        let start = self.pos;
        let Some(&c) = self.src.get(self.pos) else {
            return Ok(Token {
                kind: TokenKind::Eof,
                span: self.span_from(start),
            });
        };
        let kind = match c {
            b'a'..=b'z' | b'A'..=b'Z' => self.ident_or_keyword(),
            b'0'..=b'9' => self.number(start)?,
            b'\'' => self.simple_string(start)?,
            b'"' => self.encoded_string(start)?,
            b'%' => self.binary(start)?,
            _ => self.punct(start)?,
        };
        Ok(Token {
            kind,
            span: self.span_from(start),
        })
    }

    fn ident_or_keyword(&mut self) -> TokenKind {
        let start = self.pos;
        while matches!(self.peek(0), b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_') {
            self.pos += 1;
        }
        let text = &self.src[start..self.pos];
        // Longest keyword is END_SUBTYPE_CONSTRAINT (22 bytes).
        if text.len() <= 22 {
            let mut buf = [0u8; 22];
            for (dst, src) in buf.iter_mut().zip(text) {
                *dst = src.to_ascii_uppercase();
            }
            // Identifier bytes are ASCII, so this cannot fail.
            let upper = std::str::from_utf8(&buf[..text.len()]).unwrap_or_default();
            if let Some(kw) = Kw::from_upper(upper) {
                return TokenKind::Keyword(kw);
            }
        }
        TokenKind::Ident
    }

    /// `integer_literal` or `real_literal`.
    fn number(&mut self, start: usize) -> Result<TokenKind, Error> {
        self.digits();
        let mut real = false;
        if self.peek(0) == b'.' {
            real = true;
            self.pos += 1;
            self.digits();
        }
        if real && matches!(self.peek(0), b'e' | b'E') {
            let save = self.pos;
            self.pos += 1;
            if matches!(self.peek(0), b'+' | b'-') {
                self.pos += 1;
            }
            if self.peek(0).is_ascii_digit() {
                self.digits();
            } else {
                self.pos = save;
                return Err(self.err(ErrorKind::InvalidNumber, start));
            }
        }
        Ok(if real {
            TokenKind::Real
        } else {
            TokenKind::Integer
        })
    }

    fn digits(&mut self) {
        while self.peek(0).is_ascii_digit() {
            self.pos += 1;
        }
    }

    /// `'...'` where `''` stands for a single quote. Strings may not span
    /// lines in EXPRESS, but real schemas sometimes do; we accept them.
    fn simple_string(&mut self, start: usize) -> Result<TokenKind, Error> {
        self.pos += 1;
        loop {
            match self.src.get(self.pos) {
                None => return Err(self.err(ErrorKind::UnterminatedString, start)),
                Some(b'\'') if self.peek(1) == b'\'' => self.pos += 2,
                Some(b'\'') => {
                    self.pos += 1;
                    return Ok(TokenKind::SimpleString);
                }
                Some(_) => self.pos += 1,
            }
        }
    }

    /// `"..."`: groups of 8 hexadecimal digits (ISO 10646 code points).
    fn encoded_string(&mut self, start: usize) -> Result<TokenKind, Error> {
        self.pos += 1;
        let content = self.pos;
        while self.peek(0).is_ascii_hexdigit() {
            self.pos += 1;
        }
        if self.peek(0) != b'"' {
            return Err(self.err(ErrorKind::InvalidEncodedString, start));
        }
        let len = self.pos - content;
        self.pos += 1;
        if len % 8 != 0 {
            return Err(self.err(ErrorKind::InvalidEncodedString, start));
        }
        Ok(TokenKind::EncodedString)
    }

    /// `%` followed by one or more `0`/`1`.
    fn binary(&mut self, start: usize) -> Result<TokenKind, Error> {
        self.pos += 1;
        let content = self.pos;
        while matches!(self.peek(0), b'0' | b'1') {
            self.pos += 1;
        }
        if self.pos == content {
            return Err(self.err(ErrorKind::InvalidBinary, start));
        }
        Ok(TokenKind::Binary)
    }

    fn punct(&mut self, start: usize) -> Result<TokenKind, Error> {
        let (kind, len) = match (self.peek(0), self.peek(1), self.peek(2), self.peek(3)) {
            (b':', b'<', b'>', b':') => (TokenKind::InstanceNe, 4),
            (b':', b'=', b':', _) => (TokenKind::InstanceEq, 3),
            (b':', b'=', _, _) => (TokenKind::Assign, 2),
            (b':', _, _, _) => (TokenKind::Colon, 1),
            (b'<', b'=', _, _) => (TokenKind::Le, 2),
            (b'<', b'>', _, _) => (TokenKind::Ne, 2),
            (b'<', b'*', _, _) => (TokenKind::LtStar, 2),
            (b'<', _, _, _) => (TokenKind::Lt, 1),
            (b'>', b'=', _, _) => (TokenKind::Ge, 2),
            (b'>', _, _, _) => (TokenKind::Gt, 1),
            (b'*', b'*', _, _) => (TokenKind::Pow, 2),
            (b'*', _, _, _) => (TokenKind::Star, 1),
            (b'|', b'|', _, _) => (TokenKind::Concat, 2),
            (b'|', _, _, _) => (TokenKind::Bar, 1),
            (b';', _, _, _) => (TokenKind::Semi, 1),
            (b',', _, _, _) => (TokenKind::Comma, 1),
            (b'.', _, _, _) => (TokenKind::Dot, 1),
            (b'(', _, _, _) => (TokenKind::LParen, 1),
            (b')', _, _, _) => (TokenKind::RParen, 1),
            (b'[', _, _, _) => (TokenKind::LBracket, 1),
            (b']', _, _, _) => (TokenKind::RBracket, 1),
            (b'{', _, _, _) => (TokenKind::LBrace, 1),
            (b'}', _, _, _) => (TokenKind::RBrace, 1),
            (b'=', _, _, _) => (TokenKind::Eq, 1),
            (b'+', _, _, _) => (TokenKind::Plus, 1),
            (b'-', _, _, _) => (TokenKind::Minus, 1),
            (b'/', _, _, _) => (TokenKind::Slash, 1),
            (b'\\', _, _, _) => (TokenKind::Backslash, 1),
            (b'?', _, _, _) => (TokenKind::Question, 1),
            _ => {
                // Advance over one full UTF-8 character for a clean span.
                let ch_len = std::str::from_utf8(&self.src[start..])
                    .ok()
                    .and_then(|s| s.chars().next())
                    .map_or(1, char::len_utf8);
                self.pos += ch_len;
                return Err(self.err(ErrorKind::UnexpectedCharacter, start));
            }
        };
        self.pos += len;
        Ok(kind)
    }
}

/// Decodes the content of a simple string token (with its quotes).
pub fn decode_simple_string(token_text: &str) -> String {
    token_text[1..token_text.len() - 1].replace("''", "'")
}

/// Decodes the content of an encoded string token (with its quotes).
pub fn decode_encoded_string(token_text: &str) -> Option<String> {
    let hex = &token_text[1..token_text.len() - 1];
    let mut out = String::with_capacity(hex.len() / 8);
    for chunk in hex.as_bytes().chunks(8) {
        let s = std::str::from_utf8(chunk).ok()?;
        out.push(char::from_u32(u32::from_str_radix(s, 16).ok()?)?);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<TokenKind> {
        tokenize(src).unwrap().into_iter().map(|t| t.kind).collect()
    }

    #[test]
    fn keywords_are_case_insensitive() {
        assert_eq!(
            kinds("entity End_Entity foo"),
            vec![
                TokenKind::Keyword(Kw::Entity),
                TokenKind::Keyword(Kw::EndEntity),
                TokenKind::Ident,
                TokenKind::Eof
            ]
        );
    }

    #[test]
    fn operators() {
        use TokenKind::*;
        assert_eq!(
            kinds(":=: :<>: := : <= <> <* < >= > ** * || | \\ ?"),
            vec![
                InstanceEq, InstanceNe, Assign, Colon, Le, Ne, LtStar, Lt, Ge, Gt, Pow, Star,
                Concat, Bar, Backslash, Question, Eof
            ]
        );
    }

    #[test]
    fn numbers() {
        use TokenKind::*;
        assert_eq!(
            kinds("1 1.5 2. 1.0E-6 3e"),
            vec![Integer, Real, Real, Real, Integer, Ident, Eof]
        );
    }

    #[test]
    fn remarks() {
        assert_eq!(
            kinds("a (* x (* nested *) y *) b -- tail\nc"),
            vec![
                TokenKind::Ident,
                TokenKind::Ident,
                TokenKind::Ident,
                TokenKind::Eof
            ]
        );
        assert!(tokenize("a (* open").is_err());
    }

    #[test]
    fn strings() {
        let src = "'it''s' \"0000004100000042\"";
        let toks = tokenize(src).unwrap();
        assert_eq!(toks[0].kind, TokenKind::SimpleString);
        let t0 = &src[toks[0].span.start as usize..toks[0].span.end as usize];
        assert_eq!(decode_simple_string(t0), "it's");
        let t1 = &src[toks[1].span.start as usize..toks[1].span.end as usize];
        assert_eq!(decode_encoded_string(t1).unwrap(), "AB");
        assert!(tokenize("\"123\"").is_err());
        assert!(tokenize("'open").is_err());
    }

    #[test]
    fn binary_literal() {
        assert_eq!(kinds("%0101"), vec![TokenKind::Binary, TokenKind::Eof]);
        assert!(tokenize("%2").is_err());
    }

    #[test]
    fn bad_character() {
        let err = tokenize("a § b").unwrap_err();
        assert_eq!(err.kind, ErrorKind::UnexpectedCharacter);
    }
}
