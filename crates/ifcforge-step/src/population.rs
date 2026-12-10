// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! A population of entity instances, as validation and rule evaluation
//! see it: an opened Part 21 file, or a model being edited on top of one.
//!
//! Instances have a position (`0..len()`); a position may be empty (an
//! instance deleted from an edited model), and is then skipped by
//! [`Population::for_each_instance`] and not found by
//! [`Population::position`].

use std::io;

use crate::reader::{ExternalReference, ReadOptions, StepFile};
use crate::source::ByteSource;
use crate::value::{DecodeError, Instance};

/// Type index of an empty position.
pub const DELETED: u32 = 0xFF_FFFE;

pub trait Population {
    /// Number of positions (deleted ones included).
    fn len(&self) -> usize;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Id of the instance at `position`.
    fn id(&self, position: usize) -> u64;

    /// Position of instance `#id`, if it exists.
    fn position(&self, id: u64) -> Option<usize>;

    /// Index in [`Population::type_names`] of the type of the instance at
    /// `position`; [`crate::COMPLEX`] for a complex instance, [`DELETED`]
    /// for an empty position.
    fn type_index(&self, position: usize) -> u32;

    /// Type names (upper case) indexed by [`Population::type_index`].
    fn type_names(&self) -> &[String];

    /// Decodes the instance at `position`.
    fn decode_at(&self, position: usize) -> Result<Instance, DecodeError>;

    /// Decodes every instance in position order, skipping empty positions;
    /// returning `false` from `f` stops early.
    fn for_each_instance(
        &self,
        f: &mut dyn FnMut(usize, Result<Instance, DecodeError>) -> bool,
    ) -> io::Result<()>;

    /// Gives the Part 21 text of every instance (from its name to the
    /// closing `;`) in position order, skipping empty positions, without
    /// decoding it; returning `false` from `f` stops early.
    fn for_each_raw_instance(&self, f: &mut dyn FnMut(usize, &[u8]) -> bool) -> io::Result<()>;

    /// Byte range of the instance in the file it was read from; `(0, 0)`
    /// for an instance that was created or changed after reading.
    fn span(&self, position: usize) -> (u64, u64);

    /// Reading options: strictness, memory budget, spill store.
    fn options(&self) -> &ReadOptions;

    /// Whether reading spilled data back failed.
    fn spill_failed(&self) -> bool;

    /// External references (REFERENCE section, edition 3).
    fn references(&self) -> &[ExternalReference];
}

impl<S: ByteSource> Population for StepFile<S> {
    fn len(&self) -> usize {
        StepFile::len(self)
    }

    fn id(&self, position: usize) -> u64 {
        StepFile::id(self, position)
    }

    fn position(&self, id: u64) -> Option<usize> {
        StepFile::position(self, id)
    }

    fn type_index(&self, position: usize) -> u32 {
        StepFile::type_index(self, position)
    }

    fn type_names(&self) -> &[String] {
        StepFile::type_names(self)
    }

    fn decode_at(&self, position: usize) -> Result<Instance, DecodeError> {
        StepFile::decode_at(self, position)
    }

    fn for_each_instance(
        &self,
        f: &mut dyn FnMut(usize, Result<Instance, DecodeError>) -> bool,
    ) -> io::Result<()> {
        self.for_each(f)
    }

    fn for_each_raw_instance(&self, f: &mut dyn FnMut(usize, &[u8]) -> bool) -> io::Result<()> {
        self.for_each_raw(f)
    }

    fn span(&self, position: usize) -> (u64, u64) {
        StepFile::span(self, position)
    }

    fn options(&self) -> &ReadOptions {
        StepFile::options(self)
    }

    fn spill_failed(&self) -> bool {
        StepFile::spill_failed(self)
    }

    fn references(&self) -> &[ExternalReference] {
        &self.references
    }
}
