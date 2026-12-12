// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The values the steps pass to each other. The rules were written against
//! IfcOpenShell in Python, and their meaning depends on how values behave
//! there: enumerations are strings, a value of a defined type in a SELECT
//! is an instance of that type wrapping the value, aggregates are tuples,
//! and conditions test the truth of values (an empty tuple, `0` and `''`
//! are false). [`Val`] keeps those semantics.

use std::fmt::Write as _;
use std::rc::Rc;

use ifcforge_model::Value;

#[derive(Debug, Clone)]
pub enum Val {
    /// `None`: an unset attribute, or a value filtered out by a step.
    None,
    /// The model itself (`An IFC model`).
    Model,
    /// An entity instance.
    Inst(u64),
    Bool(bool),
    Int(i64),
    Real(f64),
    Str(Rc<str>),
    /// A value of a defined type written in a SELECT, as
    /// `IFCLENGTHMEASURE(2.)`: the type and the value.
    Typed(Rc<str>, Rc<Val>),
    /// A tuple: an aggregate, or the values of a step for many instances.
    List(Rc<Vec<Val>>),
}

impl Val {
    pub fn str(s: &str) -> Val {
        Val::Str(Rc::from(s))
    }

    pub fn list(v: Vec<Val>) -> Val {
        // Empty lists (an unused inverse of each of a million instances)
        // share one allocation.
        thread_local! {
            static EMPTY: Rc<Vec<Val>> = Rc::new(Vec::new());
        }
        if v.is_empty() {
            return Val::List(EMPTY.with(Rc::clone));
        }
        Val::List(Rc::new(v))
    }

    /// Whether `f` holds for a value of the flattened list, without
    /// building it.
    pub fn any_leaf(&self, f: impl Fn(&Val) -> bool + Copy) -> bool {
        match self {
            Val::List(items) => items.iter().any(|v| v.any_leaf(f)),
            other => f(other),
        }
    }

    pub fn empty() -> Val {
        Val::list(Vec::new())
    }

    pub fn is_none(&self) -> bool {
        matches!(self, Val::None)
    }

    pub fn is_list(&self) -> bool {
        matches!(self, Val::List(_))
    }

    pub fn as_list(&self) -> Option<&[Val]> {
        match self {
            Val::List(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Val::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_inst(&self) -> Option<u64> {
        match self {
            Val::Inst(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Val::Int(i) => Some(*i as f64),
            Val::Real(x) => Some(*x),
            Val::Bool(b) => Some(f64::from(u8::from(*b))),
            Val::Typed(_, v) => v.as_f64(),
            _ => None,
        }
    }

    /// The truth of the value in Python.
    pub fn truthy(&self) -> bool {
        match self {
            Val::None => false,
            Val::Model | Val::Inst(_) | Val::Typed(..) => true,
            Val::Bool(b) => *b,
            Val::Int(i) => *i != 0,
            Val::Real(x) => *x != 0.0,
            Val::Str(s) => !s.is_empty(),
            Val::List(v) => !v.is_empty(),
        }
    }

    /// `==` in Python.
    pub fn py_eq(&self, other: &Val) -> bool {
        match (self, other) {
            (Val::None, Val::None) | (Val::Model, Val::Model) => true,
            (Val::Inst(a), Val::Inst(b)) => a == b,
            (Val::Str(a), Val::Str(b)) => a == b,
            (Val::Typed(t, a), Val::Typed(u, b)) => t.eq_ignore_ascii_case(u) && a.py_eq(b),
            (Val::List(a), Val::List(b)) => {
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.py_eq(y))
            }
            (
                Val::Int(_) | Val::Real(_) | Val::Bool(_),
                Val::Int(_) | Val::Real(_) | Val::Bool(_),
            ) => match (self, other) {
                (Val::Int(a), Val::Int(b)) => a == b,
                _ => self.as_f64() == other.as_f64(),
            },
            _ => false,
        }
    }

    /// A key equal for values equal in Python (for sets and counting).
    pub fn key(&self) -> String {
        let mut s = String::new();
        self.write_key(&mut s);
        s
    }

    fn write_key(&self, s: &mut String) {
        match self {
            Val::None => s.push('N'),
            Val::Model => s.push('M'),
            Val::Inst(i) => {
                let _ = write!(s, "#{i}");
            }
            Val::Bool(_) | Val::Int(_) | Val::Real(_) => {
                let x = self.as_f64().unwrap_or(0.0);
                let _ = write!(s, "n{x:?}");
            }
            Val::Str(t) => {
                let _ = write!(s, "s{}:{t}", t.len());
            }
            Val::Typed(t, v) => {
                let _ = write!(s, "t{}:", t.to_ascii_uppercase());
                v.write_key(s);
            }
            Val::List(v) => {
                s.push('(');
                for x in v.iter() {
                    x.write_key(s);
                    s.push(',');
                }
                s.push(')');
            }
        }
    }

    /// Every value at the leaves of nested tuples.
    pub fn flatten(&self) -> Vec<&Val> {
        let mut out = Vec::new();
        fn go<'a>(v: &'a Val, out: &mut Vec<&'a Val>) {
            match v {
                Val::List(items) => items.iter().for_each(|i| go(i, out)),
                _ => out.push(v),
            }
        }
        go(self, &mut out);
        out
    }

    /// The value of a Part 21 attribute as IfcOpenShell gives it.
    pub fn from_value(v: &Value) -> Val {
        match v {
            Value::Null | Value::Derived => Val::None,
            Value::Integer(i) => Val::Int(*i),
            Value::Real(x) => Val::Real(*x),
            Value::String(s) => Val::str(s),
            Value::Binary(b) => {
                let mut s = String::new();
                for byte in &b.bytes {
                    let _ = write!(s, "{byte:02X}");
                }
                Val::str(&s)
            }
            Value::Enumeration(e) => match e.as_str() {
                "T" => Val::Bool(true),
                "F" => Val::Bool(false),
                "U" => Val::str("UNKNOWN"),
                other => Val::str(other),
            },
            Value::Ref(id) => Val::Inst(*id),
            Value::Typed(t, inner) => {
                Val::Typed(Rc::from(t.as_str()), Rc::new(Val::from_value(inner)))
            }
            Value::List(items) => Val::list(items.iter().map(Val::from_value).collect()),
            Value::ConstantRef(s) | Value::ConstantValueRef(s) => Val::str(s),
            Value::ValueRef(id) => Val::Inst(*id),
        }
    }
}
