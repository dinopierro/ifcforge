// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Reader for ISO 10303-21 (STEP Part 21) exchange files, editions 1 to 3.
//!
//! [`StepFile::open`] scans a file once in fixed-size chunks, parses the
//! header and builds a compact index (16 bytes per entity instance); the
//! instances themselves are decoded only when asked for, by id or in file
//! order. Memory therefore grows with the number of instances, not with the
//! size of the file (and stays within [`ReadOptions::memory_budget`], the
//! rest of the index going to a [`spill::SpillStore`]), and the bytes can
//! come from any [`ByteSource`]: a
//! buffer, a file, or a browser blob. Malformed input never panics: it is
//! reported as diagnostics (tolerant mode) or rejected (strict mode).
//! [`validate`] checks the instances against a compiled schema.

mod codepages;
pub mod deflate;
mod header;
pub mod inflate;
mod lexer;
mod population;
mod reader;
mod scan;
mod source;
pub mod spill;
mod strings;
mod validate;
mod value;
mod writer;
pub mod zip;

pub use header::Header;
pub use lexer::{LexError, Lexer, Token};
pub use population::{DELETED, Population};
pub use reader::{
    Anchor, COMPLEX, DataSection, Diagnostic, Diagnostics, ExternalReference, ReadError,
    ReadOptions, Severity, StepFile,
};
pub use source::{ByteSource, CachedSource, FileSource, Progress};
pub use strings::{Decoded, decode_string};
pub use validate::{Validation, check_value, validate, validate_instance, validate_with};
pub use value::{
    Binary, DecodeError, Instance, InstanceBody, MAX_DEPTH, Record, Value, decode_instance,
};
pub use writer::{
    EncodeError, StepWriter, encode_binary, encode_instance, encode_real, encode_record,
    encode_string, encode_value,
};
