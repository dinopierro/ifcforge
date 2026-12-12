// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Opening a file of any format (STEP, ifcXML, ifcZIP) as a Part 21
//! population, for programs that work on the data rather than produce a
//! report: the ZIP entry is decompressed and ifcXML is transcoded to a
//! store (spilled within the memory budget), and the result is indexed.
//! `options.progress` is told of each stage (decompressing, transcoding,
//! scanning) as it advances.

use std::rc::Rc;

use ifcforge_schema::SchemaIr;
use ifcforge_step::{ByteSource, Diagnostics, Progress, ReadOptions, StepFile};

use crate::input::{self, Payload};
use crate::{CheckOptions, Format, Identified, Stage, identify, ifcxml};

/// Finds the compiled schema for the name a file declares (FILE_SCHEMA or
/// the ifcXML namespace; `None` when it declares none).
pub type SchemaResolver<'a> = dyn FnMut(Option<&str>) -> Result<Rc<SchemaIr>, String> + 'a;

/// A file opened by [`open`].
#[derive(Debug)]
pub struct Opened<S: ByteSource> {
    /// The Part 21 data: the file itself, the ZIP entry, or the transcoded
    /// ifcXML document.
    pub file: StepFile<Payload<S>>,
    pub identified: Identified,
    /// The schema the resolver gave (always for ifcXML, which cannot be
    /// read without it; for STEP, when the resolver found one).
    pub schema: Option<Rc<SchemaIr>>,
    /// Problems met while transcoding ifcXML.
    pub transcoding: Option<Diagnostics>,
}

/// Opens `source` in any format. For STEP data a resolver error is not
/// fatal (the data is read without a schema); ifcXML needs the schema.
pub fn open<S: ByteSource>(
    source: S,
    options: &CheckOptions,
    resolve: &mut SchemaResolver<'_>,
) -> Result<Opened<S>, String> {
    let identified = identify(&source).map_err(|e| format!("cannot read the file: {e}"))?;
    let payload = match &identified.zip {
        None => Payload::Plain(source),
        Some(z) => {
            let chosen = z
                .chosen
                .ok_or("the ZIP archive holds no .ifc, .ifcXML or .xml entry")?;
            let e = &z.entries[chosen];
            let progress = stage(options, Stage::Decompress, e.compressed_size, &e.name);
            input::open_entry(source, e, options, progress.as_ref())?.0
        }
    };
    let read_options = |len: u64| ReadOptions {
        strict: options.strict,
        memory_budget: options.memory_budget.map(|b| b / 2),
        spill: options.spill.clone(),
        progress: stage(options, Stage::Scan, len, "indexing the instances"),
        ..ReadOptions::default()
    };
    let declared = identified.schema.clone();
    match identified.inner {
        Format::Step => {
            let len = payload.len();
            let file = StepFile::open(payload, read_options(len)).map_err(|e| e.to_string())?;
            let declared =
                declared.or_else(|| file.header.schemas().first().map(|s| s.to_string()));
            let schema = resolve(declared.as_deref()).ok();
            Ok(Opened {
                file,
                identified,
                schema,
                transcoding: None,
            })
        }
        Format::Xml => {
            let ir = resolve(declared.as_deref())
                .map_err(|e| format!("the schema of the ifcXML document is needed: {e}"))?;
            let tell = options.progress.clone();
            let progress = move |done: u64, total: u64, detail: &str| {
                if let Some(p) = &tell {
                    p(Stage::Transcode, done, total, detail);
                }
            };
            let t = ifcxml::transcode(&payload, &ir, options, Some(&progress))?;
            drop(payload);
            let diagnostics = t.diagnostics.clone();
            let (store, _) = t.into_parts();
            let len = store.len();
            let file = StepFile::open(Payload::store(store, options), read_options(len))
                .map_err(|e| e.to_string())?;
            Ok(Opened {
                file,
                identified,
                schema: Some(ir),
                transcoding: Some(diagnostics),
            })
        }
        Format::Unknown => Err("the file is neither STEP (ISO 10303-21) nor ifcXML".into()),
    }
}

/// A byte progress for `stage`, telling `options.progress` (which is told
/// the start at once).
fn stage(options: &CheckOptions, stage: Stage, total: u64, detail: &str) -> Option<Progress> {
    let p = options.progress.clone()?;
    p(stage, 0, total, detail);
    let detail = detail.to_string();
    Some(Progress::new(move |n| p(stage, n, total, &detail)))
}
