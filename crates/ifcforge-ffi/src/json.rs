// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Values as JSON, the form the C API and the bindings exchange.
//!
//! | Part 21            | JSON                                   |
//! |--------------------|----------------------------------------|
//! | `$`                | `null`                                 |
//! | `*`                | `{"derived": true}`                    |
//! | integer            | `3`                                    |
//! | real               | `3.0` (always with a fraction or exponent) |
//! | string             | `"text"`                               |
//! | `.ITEM.`           | `{"enum": "ITEM"}`                     |
//! | `.T.` `.F.` `.U.`  | `{"enum": "T"}` ...                    |
//! | binary             | `{"binary": "1F", "bits": 5}`          |
//! | `#12`              | `{"ref": 12}`                          |
//! | `IFCLABEL('a')`    | `{"type": "IFCLABEL", "value": "a"}`   |
//! | list               | `[ ... ]`                              |
//! | `#NAME`, `@12`, `@NAME` (edition 3) | `{"constant": "NAME"}`, `{"value_ref": 12}`, `{"constant_value": "NAME"}` |
//!
//! Values given to set an attribute may be simpler, the declared type
//! telling the rest: a number for an integer or a real, `true`, `false`
//! or `"UNKNOWN"`... for BOOLEAN and LOGICAL, a string for an enumeration
//! item. Only SELECT values need `{"type": ..., "value": ...}`.

use ifcforge_model::{Binary, SchemaIr, TypeRef, Value};
use ifcforge_schema::Underlying;
use serde_json::{Map, Number, Value as Json};

/// A value as JSON.
pub fn to_json(v: &Value) -> Json {
    match v {
        Value::Null => Json::Null,
        Value::Derived => tagged("derived", Json::Bool(true)),
        Value::Integer(i) => Json::Number((*i).into()),
        Value::Real(x) => Number::from_f64(*x).map_or(Json::Null, Json::Number),
        Value::String(s) => Json::String(s.clone()),
        Value::Binary(b) => {
            let mut m = Map::new();
            let hex: String = b.bytes.iter().map(|x| format!("{x:02X}")).collect();
            m.insert("binary".into(), Json::String(hex));
            m.insert("bits".into(), Json::Number(b.bits.into()));
            Json::Object(m)
        }
        Value::Enumeration(e) => tagged("enum", Json::String(e.clone())),
        Value::Ref(id) => tagged("ref", Json::Number((*id).into())),
        Value::ConstantRef(n) => tagged("constant", Json::String(n.clone())),
        Value::ValueRef(id) => tagged("value_ref", Json::Number((*id).into())),
        Value::ConstantValueRef(n) => tagged("constant_value", Json::String(n.clone())),
        Value::Typed(t, inner) => {
            let mut m = Map::new();
            m.insert("type".into(), Json::String(t.clone()));
            m.insert("value".into(), to_json(inner));
            Json::Object(m)
        }
        Value::List(items) => Json::Array(items.iter().map(to_json).collect()),
    }
}

fn tagged(key: &str, v: Json) -> Json {
    let mut m = Map::new();
    m.insert(key.into(), v);
    Json::Object(m)
}

/// What a declared type expects of a bare JSON value.
enum Expect<'t> {
    Integer,
    Real,
    Logical,
    Enumeration,
    Text,
    Aggregate(&'t TypeRef),
    Other,
}

fn expect<'t>(ir: &'t SchemaIr, ty: &'t TypeRef) -> Expect<'t> {
    let mut t = ty;
    for _ in 0..32 {
        return match t {
            TypeRef::Integer => Expect::Integer,
            TypeRef::Real { .. } | TypeRef::Number => Expect::Real,
            TypeRef::Boolean | TypeRef::Logical => Expect::Logical,
            TypeRef::String { .. } => Expect::Text,
            TypeRef::Aggregation(a) => Expect::Aggregate(&a.element),
            TypeRef::Aggregate { of, .. } => Expect::Aggregate(of),
            TypeRef::Defined { id, .. } => match &ir.defined_type(*id).underlying {
                Underlying::Alias { ty, .. } => {
                    t = ty;
                    continue;
                }
                Underlying::Enumeration { .. } => Expect::Enumeration,
                Underlying::Select { .. } => Expect::Other,
            },
            _ => Expect::Other,
        };
    }
    Expect::Other
}

/// A JSON value as a value of `ty` (when known).
pub fn from_json(
    ir: &SchemaIr,
    j: &Json,
    ty: Option<&TypeRef>,
    depth: u32,
) -> Result<Value, String> {
    if depth > 64 {
        return Err("values nested too deeply".into());
    }
    let e = ty.map_or(Expect::Other, |t| expect(ir, t));
    Ok(match j {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Enumeration(if *b { "T" } else { "F" }.into()),
        Json::Number(n) => match e {
            Expect::Real => Value::Real(n.as_f64().ok_or("not a number")?),
            Expect::Integer => {
                Value::Integer(n.as_i64().ok_or_else(|| format!("{n} is not an integer"))?)
            }
            _ => match n.as_i64() {
                Some(i) if !n.to_string().contains(['.', 'e', 'E']) => Value::Integer(i),
                _ => Value::Real(n.as_f64().ok_or("not a number")?),
            },
        },
        Json::String(s) => match e {
            Expect::Enumeration | Expect::Logical => {
                let up = s.trim().trim_matches('.').to_ascii_uppercase();
                Value::Enumeration(match up.as_str() {
                    "TRUE" => "T".into(),
                    "FALSE" => "F".into(),
                    "UNKNOWN" => "U".into(),
                    _ => up,
                })
            }
            _ => Value::String(s.clone()),
        },
        Json::Array(items) => {
            let element = match e {
                Expect::Aggregate(el) => Some(el),
                _ => None,
            };
            Value::List(
                items
                    .iter()
                    .map(|x| from_json(ir, x, element, depth + 1))
                    .collect::<Result<_, _>>()?,
            )
        }
        Json::Object(m) => object(ir, m, depth)?,
    })
}

fn object(ir: &SchemaIr, m: &Map<String, Json>, depth: u32) -> Result<Value, String> {
    let str_of = |k: &str| -> Result<String, String> {
        m.get(k)
            .and_then(Json::as_str)
            .map(str::to_string)
            .ok_or_else(|| format!("\"{k}\" must be a string"))
    };
    let u64_of = |k: &str| -> Result<u64, String> {
        m.get(k)
            .and_then(Json::as_u64)
            .ok_or_else(|| format!("\"{k}\" must be a positive integer"))
    };
    if m.contains_key("ref") {
        return Ok(Value::Ref(u64_of("ref")?));
    }
    if m.contains_key("enum") {
        return Ok(Value::Enumeration(str_of("enum")?.to_ascii_uppercase()));
    }
    if m.contains_key("type") {
        let name = str_of("type")?;
        let t = ir
            .types
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(&name))
            .ok_or_else(|| format!("{name} is not a type of {}", ir.name))?;
        let ty = TypeRef::Defined {
            id: t.id,
            name: t.name.clone(),
        };
        let inner = m.get("value").ok_or("\"value\" is missing")?;
        return Ok(Value::Typed(
            t.name.to_ascii_uppercase(),
            Box::new(from_json(ir, inner, Some(&ty), depth + 1)?),
        ));
    }
    if m.contains_key("binary") {
        let hex = str_of("binary")?;
        let bits = m
            .get("bits")
            .and_then(Json::as_u64)
            .map_or(hex.len() * 4, |b| b as usize);
        if hex.len() % 2 != 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("\"binary\" must be an even number of hexadecimal digits".into());
        }
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0))
            .collect();
        if bits > bytes.len() * 8 || bits + 8 <= bytes.len() * 8 && bits > 0 {
            return Err(format!("{bits} bits do not fit {} bytes", bytes.len()));
        }
        return Ok(Value::Binary(Binary { bits, bytes }));
    }
    if m.get("derived") == Some(&Json::Bool(true)) {
        return Ok(Value::Derived);
    }
    if m.contains_key("constant") {
        return Ok(Value::ConstantRef(str_of("constant")?));
    }
    if m.contains_key("value_ref") {
        return Ok(Value::ValueRef(u64_of("value_ref")?));
    }
    if m.contains_key("constant_value") {
        return Ok(Value::ConstantValueRef(str_of("constant_value")?));
    }
    Err("an object must be one of {\"ref\"}, {\"enum\"}, {\"type\", \"value\"}, {\"binary\", \"bits\"}, {\"derived\"}, {\"constant\"}, {\"value_ref\"}, {\"constant_value\"}".into())
}

/// A JSON string literal.
pub fn quote(s: &str) -> String {
    Json::String(s.to_string()).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_round_trip() {
        let ir = ifcforge_model::compile_express("SCHEMA t; END_SCHEMA;").unwrap();
        let values = [
            Value::Null,
            Value::Derived,
            Value::Integer(-3),
            Value::Real(1.0),
            Value::Real(1.5e-300),
            Value::String("a \"b\" é".into()),
            Value::Enumeration("ELEMENT".into()),
            Value::Ref(12),
            Value::Binary(Binary {
                bits: 5,
                bytes: vec![0x1F],
            }),
            Value::List(vec![Value::Integer(1), Value::List(vec![])]),
            Value::ConstantRef("K".into()),
            Value::ValueRef(4),
            Value::ConstantValueRef("V".into()),
        ];
        for v in values {
            let text = to_json(&v).to_string();
            let back: Json = serde_json::from_str(&text).unwrap();
            assert_eq!(from_json(&ir, &back, None, 0).unwrap(), v, "{text}");
        }
        assert!(from_json(&ir, &serde_json::json!({"what": 1}), None, 0).is_err());
        assert!(from_json(&ir, &serde_json::json!({"binary": "1G"}), None, 0).is_err());
    }
}
