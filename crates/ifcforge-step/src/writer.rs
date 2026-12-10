// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Writing Part 21 files (ISO 10303-21, editions 1 to 3).
//!
//! [`StepWriter`] streams a file to any [`io::Write`]: the header, then each
//! DATA section one instance at a time, then the edition 3 sections. Values
//! are encoded so that reading them back gives the same values:
//! - strings keep the characters of the basic alphabet as they are, double
//!   `'` and `\`, and write every other character with `\X2\` (or `\X4\`
//!   beyond the Basic Multilingual Plane), as clause 7.3.3 says;
//! - reals take the shortest form that reads back to the same number,
//!   always with a decimal point (`1.`, `0.5`, `1.E-05` style exponents);
//!   NaN and infinities have no Part 21 form and are refused;
//! - binaries start with the count of padding bits (clause 7.3.6).

use std::fmt::Write as _;
use std::io::{self, Write};

use crate::header::Header;
use crate::reader::{Anchor, ExternalReference};
use crate::value::{Binary, InstanceBody, MAX_DEPTH, Record, Value};

/// A value that has no Part 21 form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodeError(pub String);

impl std::fmt::Display for EncodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EncodeError {}

impl From<EncodeError> for io::Error {
    fn from(e: EncodeError) -> Self {
        io::Error::new(io::ErrorKind::InvalidData, e.0)
    }
}

/// Appends the Part 21 form of a string (with its quotes).
pub fn encode_string(s: &str, out: &mut String) {
    out.push('\'');
    let mut wide: Vec<u32> = Vec::new();
    let flush = |wide: &mut Vec<u32>, out: &mut String| {
        if wide.is_empty() {
            return;
        }
        if wide.iter().all(|&c| c <= 0xFFFF) {
            out.push_str("\\X2\\");
            for &c in wide.iter() {
                let _ = write!(out, "{c:04X}");
            }
        } else {
            out.push_str("\\X4\\");
            for &c in wide.iter() {
                let _ = write!(out, "{c:08X}");
            }
        }
        out.push_str("\\X0\\");
        wide.clear();
    };
    for c in s.chars() {
        let code = c as u32;
        if (0x20..=0x7E).contains(&code) {
            flush(&mut wide, out);
            match c {
                '\'' => out.push_str("''"),
                '\\' => out.push_str("\\\\"),
                c => out.push(c),
            }
        } else {
            // Keep runs of the same width together.
            if let Some(&last) = wide.last() {
                if (last > 0xFFFF) != (code > 0xFFFF) {
                    flush(&mut wide, out);
                }
            }
            wide.push(code);
        }
    }
    flush(&mut wide, out);
    out.push('\'');
}

/// Appends the Part 21 form of a real.
pub fn encode_real(x: f64, out: &mut String) -> Result<(), EncodeError> {
    if !x.is_finite() {
        return Err(EncodeError(format!(
            "the real {x} has no ISO 10303-21 form"
        )));
    }
    // `{:?}` is the shortest form that reads back to the same value:
    // `1.0`, `0.1`, `1e-7`, `1.5e300`, `-0.0`.
    let s = format!("{x:?}");
    let (mantissa, exponent) = match s.split_once('e') {
        Some((m, e)) => (m, Some(e)),
        None => (s.as_str(), None),
    };
    match mantissa.split_once('.') {
        Some((int, frac)) => {
            out.push_str(int);
            out.push('.');
            out.push_str(frac.trim_end_matches('0'));
        }
        None => {
            out.push_str(mantissa);
            out.push('.');
        }
    }
    if let Some(e) = exponent {
        out.push('E');
        out.push_str(e);
    }
    Ok(())
}

/// Appends the Part 21 form of a binary.
pub fn encode_binary(b: &Binary, out: &mut String) {
    let nibbles = b.bits.div_ceil(4);
    let pad = nibbles * 4 - b.bits;
    out.push('"');
    let _ = write!(out, "{pad}");
    let total = b.bytes.len() * 2;
    for k in total.saturating_sub(nibbles)..total {
        let byte = b.bytes[k / 2];
        let n = if k % 2 == 0 { byte >> 4 } else { byte & 0xF };
        let _ = write!(out, "{n:X}");
    }
    out.push('"');
}

/// Appends the Part 21 form of a value.
pub fn encode_value(v: &Value, out: &mut String) -> Result<(), EncodeError> {
    value(v, out, 0)
}

fn value(v: &Value, out: &mut String, depth: u32) -> Result<(), EncodeError> {
    if depth > MAX_DEPTH {
        return Err(EncodeError("value nested too deeply".into()));
    }
    match v {
        Value::Null => out.push('$'),
        Value::Derived => out.push('*'),
        Value::Integer(i) => {
            let _ = write!(out, "{i}");
        }
        Value::Real(x) => encode_real(*x, out)?,
        Value::String(s) => encode_string(s, out),
        Value::Binary(b) => encode_binary(b, out),
        Value::Enumeration(e) => {
            check_name(e, "enumeration item")?;
            out.push('.');
            out.push_str(e);
            out.push('.');
        }
        Value::Ref(id) => {
            let _ = write!(out, "#{id}");
        }
        Value::ConstantRef(n) => {
            check_name(n, "constant")?;
            out.push('#');
            out.push_str(n);
        }
        Value::ValueRef(id) => {
            let _ = write!(out, "@{id}");
        }
        Value::ConstantValueRef(n) => {
            check_name(n, "constant")?;
            out.push('@');
            out.push_str(n);
        }
        Value::Typed(name, inner) => {
            check_name(name, "type")?;
            out.push_str(name);
            out.push('(');
            value(inner, out, depth + 1)?;
            out.push(')');
        }
        Value::List(items) => {
            out.push('(');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                value(item, out, depth + 1)?;
            }
            out.push(')');
        }
    }
    Ok(())
}

/// Keywords, enumeration items and names: letters, digits and `_`,
/// starting with a letter or `_` (`!` allowed first for user-defined
/// keywords).
fn check_name(name: &str, what: &str) -> Result<(), EncodeError> {
    let mut chars = name.chars();
    let first_ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '!');
    if first_ok && chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        Ok(())
    } else {
        Err(EncodeError(format!("{what} name {name:?} is not valid")))
    }
}

/// Appends `NAME(params)`.
pub fn encode_record(r: &Record, out: &mut String) -> Result<(), EncodeError> {
    check_name(&r.name, "entity")?;
    out.push_str(&r.name);
    out.push('(');
    for (i, p) in r.params.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        value(p, out, 1)?;
    }
    out.push(')');
    Ok(())
}

/// Appends `#id=BODY;` (no line break).
pub fn encode_instance(id: u64, body: &InstanceBody, out: &mut String) -> Result<(), EncodeError> {
    let _ = write!(out, "#{id}=");
    match body {
        InstanceBody::Simple(r) => encode_record(r, out)?,
        InstanceBody::Complex(records) => {
            out.push('(');
            for r in records {
                encode_record(r, out)?;
            }
            out.push(')');
        }
    }
    out.push(';');
    Ok(())
}

/// Where the writer is in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Start,
    Body,
    Data,
    Done,
}

/// Streams a Part 21 file: [`StepWriter::header`], then any number of
/// [`StepWriter::begin_data`] / [`StepWriter::instance`] /
/// [`StepWriter::end_data`], optionally [`StepWriter::anchors`] and
/// [`StepWriter::references`], then [`StepWriter::finish`].
#[derive(Debug)]
pub struct StepWriter<W: Write> {
    out: W,
    state: State,
    line: String,
    written: u64,
}

impl<W: Write> StepWriter<W> {
    pub fn new(out: W) -> Self {
        Self {
            out,
            state: State::Start,
            line: String::with_capacity(256),
            written: 0,
        }
    }

    /// Bytes written so far.
    pub fn written(&self) -> u64 {
        self.written
    }

    fn emit(&mut self) -> io::Result<()> {
        self.line.push('\n');
        self.out.write_all(self.line.as_bytes())?;
        self.written += self.line.len() as u64;
        self.line.clear();
        Ok(())
    }

    fn expect(&self, state: State, what: &str) -> io::Result<()> {
        if self.state == state {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "{what} is not allowed here (writer state {:?})",
                self.state
            )))
        }
    }

    /// `ISO-10303-21;` and the HEADER section.
    pub fn header(&mut self, header: &Header) -> io::Result<()> {
        self.expect(State::Start, "the header")?;
        self.line.push_str("ISO-10303-21;");
        self.emit()?;
        self.line.push_str("HEADER;");
        self.emit()?;
        for r in &header.entities {
            encode_record(r, &mut self.line)?;
            self.line.push(';');
            self.emit()?;
        }
        self.line.push_str("ENDSEC;");
        self.emit()?;
        self.state = State::Body;
        Ok(())
    }

    /// `DATA;`, or `DATA('name',('SCHEMA'));` for a named section of
    /// edition 3.
    pub fn begin_data(&mut self, name: Option<&str>, schemas: &[String]) -> io::Result<()> {
        self.expect(State::Body, "a DATA section")?;
        self.line.push_str("DATA");
        if let Some(name) = name {
            self.line.push('(');
            encode_string(name, &mut self.line);
            self.line.push_str(",(");
            for (i, s) in schemas.iter().enumerate() {
                if i > 0 {
                    self.line.push(',');
                }
                encode_string(s, &mut self.line);
            }
            self.line.push_str("))");
        }
        self.line.push(';');
        self.emit()?;
        self.state = State::Data;
        Ok(())
    }

    /// One instance of the current DATA section.
    pub fn instance(&mut self, id: u64, body: &InstanceBody) -> io::Result<()> {
        self.expect(State::Data, "an instance")?;
        encode_instance(id, body, &mut self.line)?;
        self.emit()
    }

    /// An instance already encoded as `#id=...;` (from
    /// [`encode_instance`] or copied from another file).
    pub fn raw_instance(&mut self, statement: &[u8]) -> io::Result<()> {
        self.expect(State::Data, "an instance")?;
        self.out.write_all(statement)?;
        self.out.write_all(b"\n")?;
        self.written += statement.len() as u64 + 1;
        Ok(())
    }

    pub fn end_data(&mut self) -> io::Result<()> {
        self.expect(State::Data, "ENDSEC")?;
        self.line.push_str("ENDSEC;");
        self.emit()?;
        self.state = State::Body;
        Ok(())
    }

    /// The ANCHOR section (edition 3); nothing if `anchors` is empty.
    pub fn anchors(&mut self, anchors: &[Anchor]) -> io::Result<()> {
        self.expect(State::Body, "the ANCHOR section")?;
        if anchors.is_empty() {
            return Ok(());
        }
        self.line.push_str("ANCHOR;");
        self.emit()?;
        for a in anchors {
            if a.name.contains(['<', '>']) {
                return Err(EncodeError(format!("anchor name {:?} is not valid", a.name)).into());
            }
            self.line.push('<');
            self.line.push_str(&a.name);
            self.line.push_str(">=");
            encode_value(&a.value, &mut self.line)?;
            self.line.push(';');
            self.emit()?;
        }
        self.line.push_str("ENDSEC;");
        self.emit()
    }

    /// The REFERENCE section (edition 3); nothing if `references` is empty.
    pub fn references(&mut self, references: &[ExternalReference]) -> io::Result<()> {
        self.expect(State::Body, "the REFERENCE section")?;
        if references.is_empty() {
            return Ok(());
        }
        self.line.push_str("REFERENCE;");
        self.emit()?;
        for r in references {
            if r.uri.contains(['<', '>']) {
                return Err(EncodeError(format!("reference URI {:?} is not valid", r.uri)).into());
            }
            encode_value(&r.name, &mut self.line)?;
            self.line.push_str("=<");
            self.line.push_str(&r.uri);
            self.line.push_str(">;");
            self.emit()?;
        }
        self.line.push_str("ENDSEC;");
        self.emit()
    }

    /// `END-ISO-10303-21;`, then flushes; gives the output back.
    pub fn finish(mut self) -> io::Result<W> {
        self.expect(State::Body, "the end of the file")?;
        self.line.push_str("END-ISO-10303-21;");
        self.emit()?;
        self.out.flush()?;
        self.state = State::Done;
        Ok(self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::decode_instance;

    fn enc(v: &Value) -> String {
        let mut s = String::new();
        encode_value(v, &mut s).unwrap();
        s
    }

    #[test]
    fn reals() {
        for (x, s) in [
            (1.0, "1."),
            (0.5, "0.5"),
            (-2.25, "-2.25"),
            (1e-7, "1.E-7"),
            (1.5e300, "1.5E300"),
            (0.0, "0."),
            (-0.0, "-0."),
            (123456789.0, "123456789."),
        ] {
            assert_eq!(enc(&Value::Real(x)), s, "{x}");
        }
        assert!(encode_value(&Value::Real(f64::NAN), &mut String::new()).is_err());
        assert!(encode_value(&Value::Real(f64::INFINITY), &mut String::new()).is_err());
    }

    #[test]
    fn strings() {
        assert_eq!(enc(&Value::String("it's".into())), "'it''s'");
        assert_eq!(enc(&Value::String("a\\b".into())), "'a\\\\b'");
        assert_eq!(
            enc(&Value::String("Città".into())),
            "'Citt\\X2\\00E0\\X0\\'"
        );
        assert_eq!(enc(&Value::String("😀x".into())), "'\\X4\\0001F600\\X0\\x'");
        assert_eq!(enc(&Value::String("a\nb".into())), "'a\\X2\\000A\\X0\\b'");
    }

    #[test]
    fn binaries() {
        let b = Binary {
            bits: 5,
            bytes: vec![0b1_0110],
        };
        assert_eq!(enc(&Value::Binary(b)), "\"316\"");
        let b = Binary {
            bits: 8,
            bytes: vec![0xAB],
        };
        assert_eq!(enc(&Value::Binary(b)), "\"0AB\"");
    }

    /// Every value kind reads back the same.
    #[test]
    fn round_trip() {
        let params = vec![
            Value::Null,
            Value::Derived,
            Value::Integer(-42),
            Value::Real(3.25e-12),
            Value::Real(1.0 / 3.0),
            Value::String("Ünïcødé 'q' \\ 😀 tab\t".into()),
            Value::Binary(Binary {
                bits: 9,
                bytes: vec![0x01, 0x23],
            }),
            Value::Enumeration("T".into()),
            Value::Ref(7),
            Value::ConstantRef("PI_CONST".into()),
            Value::ValueRef(3),
            Value::ConstantValueRef("NAME".into()),
            Value::Typed("IFCLABEL".into(), Box::new(Value::String("x".into()))),
            Value::List(vec![
                Value::List(vec![Value::Real(1.0), Value::Real(2.5)]),
                Value::List(vec![]),
            ]),
        ];
        let body = InstanceBody::Simple(Record {
            name: "IFCTEST".into(),
            params,
        });
        let mut s = String::new();
        encode_instance(12, &body, &mut s).unwrap();
        let back = decode_instance(s.as_bytes(), true).unwrap();
        assert_eq!(back.id, 12);
        assert_eq!(back.body, body, "{s}");
        let complex = InstanceBody::Complex(vec![
            Record {
                name: "A".into(),
                params: vec![Value::Integer(1)],
            },
            Record {
                name: "B".into(),
                params: vec![],
            },
        ]);
        let mut s = String::new();
        encode_instance(1, &complex, &mut s).unwrap();
        assert_eq!(s, "#1=(A(1)B());");
        assert_eq!(decode_instance(s.as_bytes(), true).unwrap().body, complex);
    }

    #[test]
    fn bad_names_are_refused() {
        assert!(encode_value(&Value::Enumeration("A B".into()), &mut String::new()).is_err());
        let r = Record {
            name: "1X".into(),
            params: vec![],
        };
        assert!(encode_record(&r, &mut String::new()).is_err());
    }

    #[test]
    fn sections_in_order() {
        let mut w = StepWriter::new(Vec::new());
        assert!(w.instance(1, &InstanceBody::Complex(vec![])).is_err());
        w.header(&Header::default()).unwrap();
        w.begin_data(None, &[]).unwrap();
        w.end_data().unwrap();
        let out = w.finish().unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n"
        );
    }
}
