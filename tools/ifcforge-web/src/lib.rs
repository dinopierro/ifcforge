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
        // IFC5 (IFCX): checked through its conversion to IFC4.3.
        if ifcforge_ifcx::is_ifcx_source(&HostFile) {
            let e = registry::by_id(ifcforge_ifcx::SCHEMA);
            let out = Identity {
                format: "IFC5 (IFCX)".into(),
                declared_schema: Some(ifcforge_ifcx::SCHEMA.into()),
                schema: e.map(|e| SchemaRef {
                    id: e.id,
                    url: e.url,
                    sha256: e.sha256,
                    release: e.release,
                    approximate: false,
                }),
                error: None,
            };
            return serde_json::to_string(&out).unwrap_or_default();
        }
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
        /// Whether the buildingSMART rules run too.
        buildingsmart: bool,
        /// Whether the body of every product is meshed for the report.
        geometry: bool,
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
            spill: spill.clone(),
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
        // Instances are read back one at a time (rules, references): from
        // blocks kept in memory, within the budget.
        let cache = opts
            .memory_budget
            .map_or(32 << 20, |b| (b / 4).clamp(1 << 20, 32 << 20));
        // IFC5 (IFCX) is not based on EXPRESS: converted to IFC4.3, which is
        // checked, the report saying so.
        // The IFC4.3 file an IFCX file became, opened again for the
        // buildingSMART rules and the geometry (the model built is dropped
        // first: the two would take the budget twice).
        let mut built: Option<ifcforge_model::migrate::SpillBytes> = None;
        let mut report = if ifcforge_ifcx::is_ifcx_source(&HostFile) && !o.user_schema {
            match convert_ifcx(&schema_text, &opts, cache) {
                Ok((bytes, model, summary)) => {
                    drop(model);
                    let mut r = check(&bytes, &opts, &mut provider);
                    r.input.size = HostFile.len();
                    r.input.format = match &summary.version {
                        Some(v) => format!("IFC5 (IFCX {v})"),
                        None => "IFC5 (IFCX)".into(),
                    };
                    r.input.converted = Some(ifcforge_ifcx::check_note(&summary));
                    built = Some(bytes);
                    r
                }
                Err(e) => {
                    let mut r = check(
                        ifcforge_step::CachedSource::new(HostFile, cache),
                        &opts,
                        &mut provider,
                    );
                    r.input.format = "IFC5 (IFCX)".into();
                    r.input.converted = Some(format!(
                        "the conversion of IFC5 (IFCX) to IFC4.3 failed: {e}"
                    ));
                    r
                }
            }
        } else {
            check(
                ifcforge_step::CachedSource::new(HostFile, cache),
                &opts,
                &mut provider,
            )
        };
        if (o.buildingsmart || o.geometry) && ifcforge_rules::report::applies(&report) {
            let first = if o.buildingsmart {
                Stage::BuildingSmart
            } else {
                Stage::Geometry
            };
            ffi::progress(first as u32, 0, 0, "opening the model");
            let user = opts.schema_override.as_ref().map(|(_, t)| t.text.clone());
            let id = report
                .schema
                .as_ref()
                .map(|s| s.id.clone())
                .unwrap_or_default();
            let mut resolve = |_: Option<&str>| -> Result<Rc<ifcforge_schema::SchemaIr>, String> {
                let (text, lenient) = match &user {
                    Some(t) => (t.clone(), false),
                    None => {
                        let lenient = registry::by_id(&id).is_some_and(|e| e.lenient);
                        (schema_text.clone(), lenient)
                    }
                };
                Ok(Rc::new(ifcforge_check::compile_schema(&text, lenient)?.0))
            };
            let options = ifcforge_model::OpenOptions {
                memory_budget: opts.memory_budget,
                spill: spill.clone(),
                read_only: true,
                ..ifcforge_model::OpenOptions::default()
            };
            let source = ifcforge_step::CachedSource::new(HostFile, cache);
            let opened = match built.take() {
                Some(bytes) => {
                    ifcforge_model::Model::open_with(Box::new(bytes), options, &mut resolve)
                }
                None => ifcforge_model::Model::open_with(Box::new(source), options, &mut resolve),
            };
            match opened {
                Ok(model) => {
                    if o.buildingsmart {
                        let t0 = ffi::now();
                        let stage = Stage::BuildingSmart;
                        let mut progress = |done, total, code: &str| {
                            ffi::progress(stage as u32, done, total, code)
                        };
                        let section = ifcforge_rules::report::section(
                            &ifcforge_rules::Rules::builtin(),
                            &model,
                            opts.max_items,
                            &mut progress,
                        );
                        report.add_buildingsmart(section);
                        report.timings.push(ifcforge_check::Timing {
                            stage: "buildingSMART rules".into(),
                            ms: ((ffi::now() - t0) * 10.0).round() / 10.0,
                        });
                    }
                    if o.geometry {
                        let t0 = ffi::now();
                        let stage = Stage::Geometry;
                        let mut progress =
                            |done, total| ffi::progress(stage as u32, done, total, "");
                        let engine = ifcforge_geometry::Engine::new(
                            &model,
                            ifcforge_geometry::Options::default(),
                        );
                        report.add_geometry(engine.quality(opts.max_items, &mut progress));
                        report.timings.push(ifcforge_check::Timing {
                            stage: "geometry".into(),
                            ms: ((ffi::now() - t0) * 10.0).round() / 10.0,
                        });
                    }
                }
                Err(e) => {
                    if o.buildingsmart {
                        report.add_buildingsmart(ifcforge_rules::report::not_performed(&format!(
                            "the model could not be opened: {e}"
                        )));
                    }
                }
            }
        }
        LAST_HTML.with(|h| *h.borrow_mut() = html::to_html(&report));
        report.to_json()
    }

    /// The IFCX file of the host as an IFC4.3 Part 21 file and model.
    fn convert_ifcx(
        schema_text: &str,
        opts: &CheckOptions,
        cache: usize,
    ) -> Result<
        (
            ifcforge_model::migrate::SpillBytes,
            ifcforge_model::Model,
            ifcforge_ifcx::ReadSummary,
        ),
        String,
    > {
        if schema_text.is_empty() {
            return Err("the EXPRESS text of IFC4.3 was not downloaded".into());
        }
        ffi::progress(Stage::Identify as u32, 0, 0, "converting IFCX to IFC4.3");
        let lenient = registry::by_id(ifcforge_ifcx::SCHEMA).is_some_and(|e| e.lenient);
        let ir = Rc::new(ifcforge_check::compile_schema(schema_text, lenient)?.0);
        let source = ifcforge_step::CachedSource::new(HostFile, cache);
        let options = ifcforge_model::OpenOptions {
            memory_budget: opts.memory_budget,
            spill: opts.spill.clone(),
            ..ifcforge_model::OpenOptions::default()
        };
        ifcforge_ifcx::to_step(&[&source as &dyn ByteSource], ir, options)
            .map_err(|e| e.to_string())
    }

    pub fn last_html() -> String {
        LAST_HTML.with(|h| std::mem::take(&mut *h.borrow_mut()))
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) use web::{identify_json, last_html, run_json};
