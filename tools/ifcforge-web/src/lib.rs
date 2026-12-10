// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The WebAssembly module of the web application (see `web/`): it reads
//! the file the user picked through the host (a Web Worker reading the
//! `File` a slice at a time), spills to an OPFS file through the host, and
//! returns the same JSON and HTML reports as the console application.
//!
//! The module is built for `wasm32-unknown-unknown` without any binding
//! generator; the boundary is in `ffi.rs`.

#[cfg(target_arch = "wasm32")]
mod ffi;

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::RefCell;
    use std::io;
    use std::rc::Rc;

    use ifcforge_check::{CheckOptions, SchemaText, Stage, check, html, identify};
    use ifcforge_schema::registry;
    use ifcforge_step::ByteSource;
    use ifcforge_step::spill::{BlockDevice, ChunkedStores};
    use serde::{Deserialize, Serialize};

    use crate::ffi;

    /// The file picked by the user, read through the host.
    #[derive(Debug, Clone, Copy)]
    struct HostFile;

    impl ByteSource for HostFile {
        fn len(&self) -> u64 {
            ffi::file_len()
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            ffi::file_read(offset, buf)
                .ok_or_else(|| io::Error::other("the browser could not read the file"))
        }
    }

    /// The OPFS spill file of the host.
    #[derive(Debug)]
    struct HostSpill;

    impl BlockDevice for HostSpill {
        fn write_at(&mut self, offset: u64, data: &[u8]) -> io::Result<()> {
            if ffi::spill_write(offset, data) {
                Ok(())
            } else {
                Err(io::Error::other("writing the OPFS spill file failed"))
            }
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
            if ffi::spill_read(offset, buf) {
                Ok(())
            } else {
                Err(io::Error::other("reading the OPFS spill file failed"))
            }
        }
    }

    #[derive(Serialize)]
    struct Identity {
        format: String,
        declared_schema: Option<String>,
        /// The registered schema to fetch: id, URL, SHA-256, release.
        schema: Option<SchemaRef>,
        error: Option<String>,
    }

    #[derive(Serialize)]
    struct SchemaRef {
        id: &'static str,
        url: &'static str,
        sha256: &'static str,
        release: &'static str,
        approximate: bool,
    }

    pub fn identify_json() -> String {
        let out = match identify(&HostFile) {
            Ok(id) => Identity {
                format: id.describe(),
                declared_schema: id.schema.clone(),
                schema: id
                    .schema
                    .as_deref()
                    .and_then(registry::resolve_file_schema)
                    .map(|(e, m)| SchemaRef {
                        id: e.id,
                        url: e.url,
                        sha256: e.sha256,
                        release: e.release,
                        approximate: m == registry::Match::Approximate,
                    }),
                error: None,
            },
            Err(e) => Identity {
                format: "unknown".into(),
                declared_schema: None,
                schema: None,
                error: Some(e.to_string()),
            },
        };
        serde_json::to_string(&out).unwrap_or_default()
    }

    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Options {
        file_name: String,
        strict: bool,
        /// MiB; absent: no budget.
        memory_mib: Option<u64>,
        rules: bool,
        max_items: Option<usize>,
        /// Whether the host has an OPFS spill file.
        spill: bool,
        started_at: String,
        /// Registry id of the schema whose text is given, or the name of a
        /// user schema file (`user: true`).
        schema_id: Option<String>,
        schema_source: String,
        user_schema: bool,
    }

    thread_local! {
        static LAST_HTML: RefCell<String> = const { RefCell::new(String::new()) };
    }

    pub fn run_json(options: &[u8], schema: &[u8]) -> String {
        let o: Options = serde_json::from_slice(options).unwrap_or_default();
        let schema_text = String::from_utf8_lossy(schema).into_owned();
        let spill = o
            .spill
            .then(|| ChunkedStores::new(Box::new(HostSpill)).factory());
        let mut opts = CheckOptions {
            file_name: o.file_name.clone(),
            strict: o.strict,
            memory_budget: o.memory_mib.map(|m| (m as usize).saturating_mul(1 << 20)),
            spill,
            rules: o.rules,
            max_items: o.max_items.unwrap_or(1000),
            platform: "web (WebAssembly)".into(),
            started_at: o.started_at.clone(),
            progress: Some(Rc::new(|stage: Stage, done, total, detail: &str| {
                ffi::progress(stage as u32, done, total, detail)
            })),
            clock: Some(Rc::new(ffi::now)),
            ..CheckOptions::default()
        };
        if o.user_schema {
            opts.schema_override = Some((
                o.schema_id.clone().unwrap_or_else(|| "user schema".into()),
                SchemaText {
                    text: schema_text.clone(),
                    source: o.schema_source.clone(),
                },
            ));
        }
        let given = o.schema_id.clone();
        let source = o.schema_source.clone();
        let mut provider = |entry: &'static registry::SchemaEntry| {
            if given.as_deref() == Some(entry.id) && !schema_text.is_empty() {
                Ok(SchemaText {
                    text: schema_text.clone(),
                    source: source.clone(),
                })
            } else {
                Err(format!(
                    "the EXPRESS text of {} was not downloaded ({})",
                    entry.id, entry.url
                ))
            }
        };
        let report = check(HostFile, &opts, &mut provider);
        LAST_HTML.with(|h| *h.borrow_mut() = html::to_html(&report));
        report.to_json()
    }

    pub fn last_html() -> String {
        LAST_HTML.with(|h| std::mem::take(&mut *h.borrow_mut()))
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) use web::{identify_json, last_html, run_json};
