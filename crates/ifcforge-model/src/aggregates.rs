// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Element-wise access to aggregate attributes (SDAI aggregate
//! operations): read, add, insert, replace and remove one element. Each
//! element is checked against the element type; the size bounds of the
//! aggregate are left to validation, so an aggregate can be built one
//! element at a time. Indices start at 0.

use ifcforge_schema::{Aggregation, SchemaIr, TypeRef, Underlying};
use ifcforge_step::{Instance, Population, Value, check_value};

use crate::model::{Place, decode_err, not_found};
use crate::{Model, ModelError};

/// The aggregation of an attribute type, through defined types.
fn aggregation<'a>(ir: &'a SchemaIr, ty: &'a TypeRef) -> Option<&'a Aggregation> {
    let mut t = ty;
    for _ in 0..64 {
        match t {
            TypeRef::Aggregation(a) => return Some(a),
            TypeRef::Defined { id, .. } => match &ir.defined_type(*id).underlying {
                Underlying::Alias { ty, .. } => t = ty,
                _ => return None,
            },
            _ => return None,
        }
    }
    None
}

/// An aggregate attribute of an instance, decoded.
struct Slot {
    pos: usize,
    inst: Instance,
    record: usize,
    index: usize,
    element: TypeRef,
    optional: bool,
}

impl Slot {
    fn items(&self) -> &[Value] {
        match self.inst.body.records()[self.record].params.get(self.index) {
            Some(Value::List(items)) => items,
            _ => &[],
        }
    }

    fn items_mut(&mut self) -> &mut Vec<Value> {
        let r = &mut self.inst.body.records_mut()[self.record];
        if r.params.len() <= self.index {
            r.params.resize(self.index + 1, Value::Null);
        }
        let p = &mut r.params[self.index];
        if !matches!(p, Value::List(_)) {
            *p = Value::List(Vec::new());
        }
        match p {
            Value::List(items) => items,
            _ => unreachable!("set to a list above"),
        }
    }
}

impl Model {
    fn slot(&self, id: u64, name: &str) -> Result<Slot, ModelError> {
        let pos = Population::position(self, id).ok_or_else(|| not_found(id))?;
        let inst = Population::decode_at(self, pos).map_err(|e| decode_err(id, e))?;
        let Place::Param {
            record,
            index,
            ty,
            derived: false,
        } = self.place(&inst.body, name)?
        else {
            return Err(ModelError::Value(format!(
                "{name} is not an explicit attribute of {}",
                self.entity_name(id)?
            )));
        };
        let agg = aggregation(self.schema(), &ty).ok_or_else(|| {
            ModelError::Value(format!("{name} of #{id} is not an aggregate attribute"))
        })?;
        match inst.body.records()[record].params.get(index) {
            None | Some(Value::Null) | Some(Value::List(_)) => {}
            Some(v) => {
                return Err(ModelError::Value(format!(
                    "{name} of #{id} holds {v:?}, not an aggregate"
                )));
            }
        }
        Ok(Slot {
            pos,
            record,
            index,
            element: agg.element.clone(),
            optional: agg.optional,
            inst,
        })
    }

    fn check_element(&self, slot: &Slot, name: &str, value: &Value) -> Result<(), ModelError> {
        if matches!(value, Value::Null) {
            if slot.optional {
                return Ok(());
            }
            return Err(ModelError::Value(format!(
                "{name}: '$' is allowed only in an ARRAY OPTIONAL"
            )));
        }
        check_value(self, self.schema(), value, &slot.element)
            .map_err(|e| ModelError::Value(format!("{name}: {e}")))
    }

    fn put_slot(&mut self, id: u64, slot: &Slot) -> Result<(), ModelError> {
        self.store(id, slot.pos, &slot.inst.body)
    }

    /// The number of elements of aggregate attribute `name` of `#id` (0
    /// when unset).
    pub fn aggregate_len(&self, id: u64, name: &str) -> Result<usize, ModelError> {
        Ok(self.slot(id, name)?.items().len())
    }

    /// Element `index` of aggregate attribute `name` of `#id`.
    pub fn aggregate_get(&self, id: u64, name: &str, index: usize) -> Result<Value, ModelError> {
        let slot = self.slot(id, name)?;
        slot.items()
            .get(index)
            .cloned()
            .ok_or_else(|| out_of_range(name, index, slot.items().len()))
    }

    /// Appends `value` to aggregate attribute `name` of `#id` (an unset
    /// attribute becomes a one-element aggregate).
    pub fn aggregate_add(&mut self, id: u64, name: &str, value: Value) -> Result<(), ModelError> {
        self.writable()?;
        let mut slot = self.slot(id, name)?;
        self.check_element(&slot, name, &value)?;
        slot.items_mut().push(value);
        self.put_slot(id, &slot)
    }

    /// Inserts `value` before element `index` (`index` = length appends).
    pub fn aggregate_insert(
        &mut self,
        id: u64,
        name: &str,
        index: usize,
        value: Value,
    ) -> Result<(), ModelError> {
        self.writable()?;
        let mut slot = self.slot(id, name)?;
        let len = slot.items().len();
        if index > len {
            return Err(out_of_range(name, index, len));
        }
        self.check_element(&slot, name, &value)?;
        slot.items_mut().insert(index, value);
        self.put_slot(id, &slot)
    }

    /// Replaces element `index`.
    pub fn aggregate_set(
        &mut self,
        id: u64,
        name: &str,
        index: usize,
        value: Value,
    ) -> Result<(), ModelError> {
        self.writable()?;
        let mut slot = self.slot(id, name)?;
        let len = slot.items().len();
        if index >= len {
            return Err(out_of_range(name, index, len));
        }
        self.check_element(&slot, name, &value)?;
        slot.items_mut()[index] = value;
        self.put_slot(id, &slot)
    }

    /// Removes element `index`.
    pub fn aggregate_remove(
        &mut self,
        id: u64,
        name: &str,
        index: usize,
    ) -> Result<(), ModelError> {
        self.writable()?;
        let mut slot = self.slot(id, name)?;
        let len = slot.items().len();
        if index >= len {
            return Err(out_of_range(name, index, len));
        }
        slot.items_mut().remove(index);
        self.put_slot(id, &slot)
    }
}

fn out_of_range(name: &str, index: usize, len: usize) -> ModelError {
    ModelError::Value(format!(
        "{name}: no element {index} (the aggregate has {len})"
    ))
}

impl Model {
    /// The element type of aggregate attribute `name` of `#id` (for
    /// converting values given in another form, like JSON).
    pub fn aggregate_element_type(&self, id: u64, name: &str) -> Result<TypeRef, ModelError> {
        Ok(self.slot(id, name)?.element)
    }
}
