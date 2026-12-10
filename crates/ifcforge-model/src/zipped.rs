// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Writing a model as ifcZIP: a ZIP archive holding one IFC file (Part 21
//! or ifcXML), compressed with DEFLATE while it is written.

use std::io::{self, Write};

use ifcforge_step::deflate::Level;
use ifcforge_step::zip::ZipWriter;

use crate::Model;

/// The format of the file inside the archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inner {
    Step,
    Xml,
}

/// Writes `model` as an ifcZIP archive whose only entry is `entry`
/// (`model.ifc`, `model.ifcXML`).
pub fn write_ifczip<W: Write>(model: &Model, out: W, entry: &str, inner: Inner) -> io::Result<W> {
    write_ifczip_with(model, out, entry, inner, Level::DEFAULT)
}

/// [`write_ifczip`] with a compression level.
pub fn write_ifczip_with<W: Write>(
    model: &Model,
    out: W,
    entry: &str,
    inner: Inner,
    level: Level,
) -> io::Result<W> {
    let mut zip = ZipWriter::new(out);
    let mut e = zip.entry(entry, Some(level))?;
    {
        let buffered = io::BufWriter::with_capacity(1 << 16, &mut e);
        let mut buffered = match inner {
            Inner::Step => model.write_step(buffered)?,
            Inner::Xml => crate::xml::write_ifcxml(model, buffered)?,
        };
        buffered.flush()?;
    }
    e.finish()?;
    zip.finish()
}
