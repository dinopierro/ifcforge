// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Built-in functions (ISO 10303-11, clause 15).

use std::rc::Rc;

use ifcforge_schema::{EntityId, Underlying};
use ifcforge_step::Population;

use crate::interp::{EResult, EvalError, Interp, err};
use crate::val::{Agg, AggKind, Inst, Logical, Val};

impl<S: Population + ?Sized> Interp<'_, '_, S> {
    pub(crate) fn builtin(&self, name: &str, args: Vec<Val>) -> EResult<Val> {
        let upper = name.to_ascii_uppercase();
        let arity = |n: usize| -> EResult<()> {
            if args.len() == n {
                Ok(())
            } else {
                err(format!("{upper} takes {n} arguments, {} given", args.len()))
            }
        };
        let a0 = args.first().cloned().unwrap_or(Val::Indet);
        let num = |v: &Val| v.as_number();
        let real_fn = |f: fn(f64) -> f64| -> EResult<Val> {
            arity(1)?;
            match num(&a0) {
                _ if a0.is_indet() => Ok(Val::Indet),
                Some(x) => {
                    let y = f(x);
                    if y.is_finite() {
                        Ok(Val::Real(y))
                    } else {
                        err(format!("{upper}({x}) is not a real number"))
                    }
                }
                None => err(format!("{upper} needs a number")),
            }
        };
        match upper.as_str() {
            "ABS" => {
                arity(1)?;
                Ok(match a0.base() {
                    Val::Integer(i) => Val::Integer(
                        i.checked_abs()
                            .ok_or(EvalError("integer overflow".into()))?,
                    ),
                    Val::Real(r) => Val::Real(r.abs()),
                    Val::Indet => Val::Indet,
                    o => return err(format!("ABS of {}", o.kind_name())),
                })
            }
            "ACOS" => real_fn(f64::acos),
            "ASIN" => real_fn(f64::asin),
            "COS" => real_fn(f64::cos),
            "SIN" => real_fn(f64::sin),
            "TAN" => real_fn(f64::tan),
            "EXP" => real_fn(f64::exp),
            "LOG" => real_fn(f64::ln),
            "LOG2" => real_fn(f64::log2),
            "LOG10" => real_fn(f64::log10),
            "SQRT" => real_fn(f64::sqrt),
            "ATAN" => {
                arity(2)?;
                match (num(&a0), num(&args[1])) {
                    _ if a0.is_indet() || args[1].is_indet() => Ok(Val::Indet),
                    (Some(y), Some(x)) => {
                        if x == 0.0 && y == 0.0 {
                            err("ATAN(0, 0)")
                        } else {
                            Ok(Val::Real(y.atan2(x)))
                        }
                    }
                    _ => err("ATAN needs numbers"),
                }
            }
            "BLENGTH" => {
                arity(1)?;
                Ok(match a0.base() {
                    Val::Binary(b) => Val::Integer(b.len() as i64),
                    Val::Indet => Val::Indet,
                    o => return err(format!("BLENGTH of {}", o.kind_name())),
                })
            }
            "LENGTH" => {
                arity(1)?;
                Ok(match a0.base() {
                    Val::String(s) => Val::Integer(s.chars().count() as i64),
                    Val::Indet => Val::Indet,
                    o => return err(format!("LENGTH of {}", o.kind_name())),
                })
            }
            "EXISTS" => {
                arity(1)?;
                Ok(Val::logical(!a0.is_indet()))
            }
            "ODD" => {
                arity(1)?;
                Ok(match a0.base() {
                    Val::Integer(i) => Val::logical(i.rem_euclid(2) == 1),
                    Val::Indet => Val::Logical(Logical::Unknown),
                    o => return err(format!("ODD of {}", o.kind_name())),
                })
            }
            "SIZEOF" => {
                arity(1)?;
                Ok(match a0.base() {
                    Val::Agg(a) => Val::Integer(a.items.len() as i64),
                    Val::Indet => Val::Indet,
                    o => return err(format!("SIZEOF of {}", o.kind_name())),
                })
            }
            "HIINDEX" | "LOINDEX" | "HIBOUND" | "LOBOUND" => {
                arity(1)?;
                let a = match a0.base() {
                    Val::Agg(a) => a.clone(),
                    Val::Indet => return Ok(Val::Indet),
                    o => return err(format!("{upper} of {}", o.kind_name())),
                };
                Ok(match upper.as_str() {
                    "LOINDEX" => Val::Integer(a.lo_index()),
                    "HIINDEX" => Val::Integer(a.lo_index() + a.items.len() as i64 - 1),
                    "LOBOUND" => match a.bounds.0 {
                        Some(b) => Val::Integer(b),
                        None => Val::Integer(if matches!(a.kind, AggKind::Array { .. }) {
                            a.lo_index()
                        } else {
                            0
                        }),
                    },
                    _ => match a.bounds.1 {
                        Some(b) => Val::Integer(b),
                        None => Val::Indet,
                    },
                })
            }
            "NVL" => {
                arity(2)?;
                Ok(if a0.is_indet() { args[1].clone() } else { a0 })
            }
            "VALUE" => {
                arity(1)?;
                Ok(match a0.base() {
                    Val::String(s) => {
                        let t = s.trim();
                        if let Ok(i) = t.parse::<i64>() {
                            Val::Integer(i)
                        } else if let Ok(r) = t.parse::<f64>() {
                            Val::Real(r)
                        } else {
                            Val::Indet
                        }
                    }
                    Val::Indet => Val::Indet,
                    o => return err(format!("VALUE of {}", o.kind_name())),
                })
            }
            "VALUE_IN" => {
                arity(2)?;
                let Val::Agg(a) = a0.base() else {
                    return Ok(Val::Logical(Logical::Unknown));
                };
                let mut res = Logical::False;
                for i in &a.items {
                    match self.value_eq(i, &args[1], 0)? {
                        Logical::True => return Ok(Val::Logical(Logical::True)),
                        Logical::Unknown => res = Logical::Unknown,
                        Logical::False => {}
                    }
                }
                Ok(Val::Logical(res))
            }
            "VALUE_UNIQUE" => {
                arity(1)?;
                let Val::Agg(a) = a0.base() else {
                    return Ok(Val::Logical(Logical::Unknown));
                };
                let mut res = Logical::True;
                for (k, x) in a.items.iter().enumerate() {
                    for y in &a.items[k + 1..] {
                        match self.value_eq(x, y, 0)? {
                            Logical::True => return Ok(Val::Logical(Logical::False)),
                            Logical::Unknown => res = Logical::Unknown,
                            Logical::False => {}
                        }
                    }
                }
                Ok(Val::Logical(res))
            }
            "FORMAT" => {
                arity(2)?;
                format_number(&a0, &args[1])
            }
            "TYPEOF" => {
                arity(1)?;
                if a0.is_indet() {
                    return Ok(Val::Indet);
                }
                // Instances, the common case: names prepared once.
                if let Val::Inst(i) | Val::Group(i, _) = a0.base() {
                    let items = self
                        .entity_types(i)?
                        .iter()
                        .map(|&e| Val::String(self.t.entity_names[e as usize].clone()))
                        .collect();
                    return Ok(Val::Agg(Rc::new(Agg::new(AggKind::Set, items))));
                }
                let mut names = Vec::new();
                self.type_names(&a0, &mut names)?;
                names.sort();
                names.dedup();
                Ok(set_of_strings(names))
            }
            "USEDIN" => {
                arity(2)?;
                self.usedin(&a0, &args[1])
            }
            "ROLESOF" => {
                arity(1)?;
                self.rolesof(&a0)
            }
            _ => err(format!("unknown function '{name}'")),
        }
    }

    /// TYPEOF: the names of every type the value belongs to.
    fn type_names(&self, v: &Val, out: &mut Vec<String>) -> EResult<()> {
        match v {
            Val::Defined(t, inner) => {
                out.push(self.t.type_names_q[*t as usize].to_string());
                self.type_names(inner, out)?;
            }
            Val::Inst(i) | Val::Group(i, _) => {
                for &e in self.entity_types(i)?.iter() {
                    out.push(self.t.entity_names[e as usize].to_string());
                }
            }
            Val::Enum { ty, .. } => {
                let mut t = *ty;
                while let Some(id) = t {
                    out.push(self.t.type_names_q[id as usize].to_string());
                    t = match &self.ir.defined_type(id).underlying {
                        Underlying::Enumeration { based_on, .. } => *based_on,
                        _ => None,
                    };
                }
            }
            Val::Integer(_) => out.push("INTEGER".into()),
            Val::Real(_) => out.push("REAL".into()),
            Val::String(_) => out.push("STRING".into()),
            Val::Binary(_) => out.push("BINARY".into()),
            Val::Logical(l) => {
                out.push("LOGICAL".into());
                if *l != Logical::Unknown {
                    out.push("BOOLEAN".into());
                }
            }
            Val::Agg(a) => out.push(
                match a.kind {
                    AggKind::Array { .. } => "ARRAY",
                    AggKind::List => "LIST",
                    AggKind::Bag => "BAG",
                    AggKind::Set => "SET",
                }
                .into(),
            ),
            Val::Indet => {}
        }
        Ok(())
    }

    /// Entity types of an instance, supertypes included.
    pub(crate) fn entity_types(&self, i: &Inst) -> EResult<Rc<[EntityId]>> {
        Ok(match i {
            Inst::File(id) => self.m.resolve(*id).map_err(EvalError)?.all.clone(),
            Inst::Local(l) => {
                let mut all: Vec<EntityId> = l
                    .entities()
                    .into_iter()
                    .flat_map(|e| self.m.closure(e).iter().copied())
                    .collect();
                all.sort_unstable();
                all.dedup();
                Rc::from(all)
            }
        })
    }

    /// USEDIN(T, R): instances that reference `T` through role `R`
    /// (`'SCHEMA.ENTITY.ATTRIBUTE'`, or `''` for any role).
    fn usedin(&self, t: &Val, role: &Val) -> EResult<Val> {
        let Some(Inst::File(id)) = t.as_inst() else {
            return Ok(if t.is_indet() {
                Val::Indet
            } else {
                bag(Vec::new())
            });
        };
        let id = *id;
        let role = match role.base() {
            Val::String(s) => s.to_string(),
            Val::Indet => return Ok(Val::Indet),
            _ => return err("USEDIN role must be a string"),
        };
        let filter = if role.is_empty() {
            None
        } else {
            let parts: Vec<&str> = role.split('.').collect();
            let [_, entity, attribute] = parts.as_slice() else {
                return err(format!("malformed role '{role}'"));
            };
            let Some(e) = self.entity_named(entity) else {
                return Ok(bag(Vec::new()));
            };
            Some((e, attribute.to_string()))
        };
        let Some(pos) = self.m.file.position(id) else {
            return Ok(bag(Vec::new()));
        };
        let mut list = Vec::new();
        self.m.users(pos, &mut list).map_err(EvalError)?;
        let mut users: Vec<u32> = list.iter().map(|x| x.0).collect();
        users.dedup();
        let mut out = Vec::new();
        for u in users {
            let uid = self.m.file.id(u as usize);
            let user = Inst::File(uid);
            let keep = match &filter {
                None => true,
                Some((e, attr)) => {
                    self.entity_types(&user)?.contains(e)
                        && contains_ref(&self.attribute(&user, Some(*e), attr)?, id)
                }
            };
            if keep {
                out.push(Val::Inst(user));
            }
        }
        Ok(bag(out))
    }

    /// ROLESOF(V): `'SCHEMA.ENTITY.ATTRIBUTE'` for each role in which V is used.
    fn rolesof(&self, v: &Val) -> EResult<Val> {
        let Some(Inst::File(id)) = v.as_inst() else {
            return Ok(if v.is_indet() {
                Val::Indet
            } else {
                set_of_strings(Vec::new())
            });
        };
        let id = *id;
        let Some(pos) = self.m.file.position(id) else {
            return Ok(set_of_strings(Vec::new()));
        };
        let mut out = Vec::new();
        let mut list = Vec::new();
        self.m.users(pos, &mut list).map_err(EvalError)?;
        let mut users: Vec<u32> = list.iter().map(|x| x.0).collect();
        users.dedup();
        for u in users {
            let uid = self.m.file.id(u as usize);
            let r = self.m.resolve(uid).map_err(EvalError)?;
            for a in &r.attrs {
                let (oe, oname, ty, _) = self.m.slot_info(a.slot);
                if contains_ref(&self.m.convert(&a.raw, ty), id) {
                    out.push(format!(
                        "{}.{}",
                        self.t.entity_names[oe as usize],
                        oname.to_ascii_uppercase()
                    ));
                }
            }
        }
        out.sort();
        out.dedup();
        Ok(set_of_strings(out))
    }
}

fn contains_ref(v: &Val, id: u64) -> bool {
    match v.base() {
        Val::Inst(Inst::File(x)) | Val::Group(Inst::File(x), _) => *x == id,
        Val::Agg(a) => a.items.iter().any(|i| contains_ref(i, id)),
        _ => false,
    }
}

fn bag(items: Vec<Val>) -> Val {
    Val::Agg(Rc::new(Agg::new(AggKind::Bag, items)))
}

fn set_of_strings(names: Vec<String>) -> Val {
    Val::Agg(Rc::new(Agg::new(
        AggKind::Set,
        names.into_iter().map(|n| Val::String(n.into())).collect(),
    )))
}

/// FORMAT(n, f) for the common forms: `nI` (integer of width n), `w.dF`
/// (fixed point), `w.dE` (exponent); an empty format gives the default text.
fn format_number(n: &Val, f: &Val) -> EResult<Val> {
    let (Some(x), Val::String(f)) = (n.as_number(), f.base()) else {
        return Ok(if n.is_indet() || f.is_indet() {
            Val::Indet
        } else {
            return err("FORMAT(number, string)");
        });
    };
    let spec = f.trim();
    let text = if spec.is_empty() {
        match n.base() {
            Val::Integer(i) => i.to_string(),
            _ => format!("{x:?}"),
        }
    } else if let Some(w) = spec.strip_suffix('I') {
        let w: usize = w.trim_start_matches(['+', '-', '0']).parse().unwrap_or(0);
        format!("{:>w$}", x.round() as i64)
    } else if let Some(wd) = spec.strip_suffix(['F', 'E']) {
        let (w, d) = wd.split_once('.').unwrap_or((wd, "0"));
        let w: usize = w.trim_start_matches(['+', '-']).parse().unwrap_or(0);
        let d: usize = d.parse().unwrap_or(0);
        if spec.ends_with('F') {
            format!("{x:>w$.d$}")
        } else {
            format!("{x:>w$.d$E}")
        }
    } else {
        return err(format!("unsupported FORMAT '{spec}'"));
    };
    Ok(Val::String(text.into()))
}
