# ifcforge — project guide

openBIM SDK built from scratch in Rust on the buildingSMART standards (IFC, IDS, BCF, bSDD). Dual-licensed AGPL-3.0-only + commercial.

## Non-negotiable principles

1. **Speed and robustness** drive every decision.
2. **Minimal memory.** Multi-GB IFC files must work in WebAssembly with limited memory (wasm32: 4 GiB cap, memory never shrinks). Never require a whole model in memory: stream, index compactly, decode lazily, respect an explicit memory budget, spill to disk (OPFS in browsers) when needed. Big-memory servers are a bonus, never an assumption.
3. **Never panic on input.** Malformed data yields diagnostics. Tolerant mode (read what is possible, report problems) and strict mode. Guard recursion depth and sizes.
4. **Measure.** A feature is done only when verified for correctness, speed and peak memory.
5. **Faithful to ISO 10303 (STEP):** complete EXPRESS (Part 11, including executable rules/functions), Part 21 (all editions), SDAI-style API (Part 22), Part 28 later.
6. **Schema-driven.** No IFC-version-specific logic in runtimes: everything comes from the Schema IR. IFC5/IFCX is not EXPRESS-based, so keep the IR format-neutral.
7. **Any language, web and desktop:** one Rust core exposed via C ABI, WebAssembly and bindings.
8. **From scratch.** Ask before adding any dependency; only permissive licenses (MIT/Apache-2.0/BSD/Zlib). Today: `serde`, `serde_json` (with `float_roundtrip` in `ifcforge-ffi`). Embedded third-party data: ifc-gherkin-rules (MIT) and a subset of the EPSG Dataset (IOGP terms of use, approved by the maintainer).

## Layout

- `crates/ifcforge-express` — EXPRESS lexer/parser → AST (`ast.rs` mirrors ISO 10303-11 Annex A).
- `crates/ifcforge-schema` — AST → Schema IR (`ir.rs`: format and validated loading, `compile.rs`: declarations, layouts and checks, `check.rs`: name resolution inside expressions, `interface.rs`: USE/REFERENCE FROM long form, `registry.rs`: known schema versions and `FILE_SCHEMA` resolution).
- `crates/ifcforge-schema/schemas.tsv` — registry of every IFC schema version (ids, `FILE_SCHEMA` names, status, lenient flag, pinned URL, sha256); single source of truth for the fetch script and the registry module.
- `crates/ifcforge-step` — Part 21 reader (`scan.rs`: streaming statement splitter, `reader.rs`: open, header/sections, paged index, lazy decoding, `lexer.rs`/`value.rs`: tokens and values, `strings.rs`/`codepages.rs`: string directives, `validate.rs`: instances against the Schema IR, `spill.rs`: arrays within a memory budget, spilled to a store).
- `crates/ifcforge-eval` — EXPRESS evaluator on a Part 21 population (`val.rs`: run-time values, `model.rs`: typed instances, cache and reverse reference index, `interp.rs`: expressions, statements, calls, derived and inverse attributes, `builtins.rs`: clause 15 built-ins, `like.rs`: LIKE, `rules.rs`: WHERE, UNIQUE, inverse cardinalities, unique aggregate elements, global rules, derived attribute values, bounds depending on values).
- `crates/ifcforge-check` — reading and validation of a file in any format with the report (`lib.rs`: pipeline and checks, `input.rs`: format detection and ZIP entries, `xml.rs`: streaming XML reader, `ifcxml.rs`: ifcXML to Part 21 transcoder, `report.rs`/`html.rs`: JSON and HTML report). ZIP and DEFLATE are in `ifcforge-step` (`zip.rs`, `inflate.rs`).
- `crates/ifcforge-model` — model runtime, SDAI-style (`model.rs`: open, navigate, edit as an overlay with a spilled log, delete with references, transactions, read-only access, validate, write STEP; `aggregates.rs`: aggregate elements; `dictionary.rs`: the schema as data; `schemas.rs`: schema library; `xml.rs`: ifcXML writer, both encodings; `zipped.rs`: ifcZIP writer; `migrate/`: migration between schema versions — `mod.rs` engine, `table.rs` table format, `transforms.rs` built-in conversions, `report.rs` report; `migrations/*.txt`: built-in tables between IFC generations, checked by `tests/migrate.rs`; `federate.rs`: several models of one project merged into one, checked by `tests/federate.rs`, see `docs/federation.md`). The Part 21 writer is `ifcforge-step/src/writer.rs`, the DEFLATE compressor `deflate.rs`, `Population` (`population.rs`) lets validation and evaluation run on a file or an edited model.
- `crates/ifcforge-rules` — the buildingSMART Validation Service rules run natively (`gherkin/`: the vendored `ifc-gherkin-rules`, MIT, with their test files; `build.rs` embeds rules and tables; `gherkin.rs`: feature parser; `pattern.rs`: step patterns; `runner.rs`: behave semantics; `steps/*.rs`: the step implementations; `ifc.rs`: model access as the rules see it, with bounded caches; `geometry.rs`: geometry steps; `report.rs`: the `buildingsmart` report section; `tests/conformance.rs` + `conformance.tsv`: every test file with its rule, a ratchet, and the generated tables of `docs/rules.md` and the coverage pages, `IFCFORGE_WRITE_CONFORMANCE=1`). Integrated at the application level (CLI, web), since `ifcforge-model` depends on `ifcforge-check`.
- `crates/ifcforge-ifcx` — IFC5 (IFCX, the JSON format of the IFC5 alpha; not EXPRESS-based): `write.rs` any model as IFCX (object tree, `bsi::ifc::class`, `bsi::ifc::prop::*` in SI units, `usd::xformop`, `usd::usdgeom::mesh` from the geometry engine, types, materials, colours, classifications, local schemas for what the imports lack); `scan.rs` a streaming JSON reader keeping only where each attribute value is; `read.rs` layers composed (`children`, `inherits`, `null` deletions), values read back from the files, an IFC4.3 model built with `ifcforge-author`, and `to_step` for checking IFCX as IFC4.3; `ids.rs` GlobalId ↔ UUID and name-based UUIDs. `tests/write.rs` checks every sample both ways; the buildingSMART IFC5 examples ("do not create derivatives") are never committed: `IFCFORGE_IFCX_EXAMPLES=<dir>` reads a local copy. See `docs/ifcx.md`.
- `crates/ifcforge-geometry` — geometry engine (`lib.rs`: `Engine`, options, caches; `access.rs`: cached attribute access; `placement.rs`, `georef.rs`: placements, map conversion and CRS; `curve.rs`, `alignment.rs`: curves and IFC4.3 alignments; `profile.rs`, `triangulate.rs`: profiles and polygons with holes; `solid.rs`, `surface.rs`: swept solids, breps, tessellations, CSG, advanced faces; `boolean.rs`: BSP Booleans and openings; `style.rs`: colours; `shape.rs`: product shapes; `drawing.rs`: lines, texts, fill areas, hatching, symbols and lights; `export.rs`: GLB, OBJ and the binary stream; `repair.rs`: repairs noted per product; `quality.rs`: the `geometry` report section). `tests/data/*.ifc` are hand-written test files (ours, committed).
- `crates/ifcforge-crs` — coordinate reference systems (`db.rs`: the embedded EPSG tables `data/*.tsv`, lookup by code, URN or name; `project.rs`: the projection methods of IOGP GN 7-2; `datum.rs`: geocentric conversion and Helmert transformations to WGS 84; `lib.rs`: WGS 84 ↔ map coordinates, CRS usable at a place, `IfcMapConversion` of a site). The tables are a subset of the EPSG Dataset (IOGP terms of use, `NOTICE.md`), written by `scripts/build-epsg.py` from PROJ's `proj.db` in a pinned pyproj wheel; `tests/proj.rs` checks against PROJ (`--reference` writes the full set). Used by the GRF rules and `ifcforge crs`.
- `crates/ifcforge-author` — high-level authoring (`lib.rs`: project structure, spatial elements, extrusions, meshes, elements, openings and fillings, colours, property sets, georeferencing, `GlobalId`s; `run` takes and gives JSON for the C API; `shapes.rs`: geometry from primitives — CSG primitives, revolutions, sweeps, curves, NURBS, faceted and advanced breps, transforms, mapped instances, Booleans, clipping, measures). Version differences come from the schema (attributes and entities that exist), never from its name; lengths in metres. `tests/author.rs` builds one model in IFC2X3, IFC4 and IFC4.3 and checks it against the schema, the buildingSMART rules and the geometry engine; `tests/shapes.rs` does the same for every geometry operation with exact volumes.
- `crates/ifcforge-ffi` — C API (library name `ifcforge`: cdylib, staticlib, wasm): `lib.rs` safe functions, `json.rs` values as JSON, `extra.rs` authoring, mesh Booleans and CRS as JSON, `ffi.rs` the exports (the second isolated `unsafe` module: checked handle registry, `catch_unwind` at every boundary), `include/ifcforge.h` hand-written header (kept equal to the exports by `scripts/test-c-api.sh`), `tests/c/api_test.c`.
- `bindings/` — `python` (ctypes), `dotnet` (P/Invoke, net10.0), `javascript` (the wasm module, Node and browsers); `scripts/test-bindings.sh` runs their tests. Their package versions follow the workspace version.
- `tools/ifcforge-cli` — `ifcforge` binary (`check.rs`: the `check` command, schema download and cache; `convert.rs`: the `convert` command; `geometry.rs`: the `geometry` command; `crs.rs`: the `crs` command; `federate.rs`: the `federate` command; `live.rs`: live progress).
- `tools/ifcforge-web` + `web/` — WebAssembly module (raw FFI, no wasm-bindgen; `ffi.rs` is an isolated `unsafe` module) and the static pages in plain CSS (`style.css`: tokens, cards, panels; `theme.js` light/dark): `index.html`/`app.js` the library (cards of the models and federated models kept in IndexedDB by `store.js`, outputs of the application copied to OPFS first, pictures taken by the viewer, `view.html?thumb=1` in a hidden frame; check and save-as in a side sheet, settings in `settings.js`); `worker.js` checks; `convert.js` converts with the JavaScript binding and the `ifcforge-ffi` wasm; `view.html`/`view.js`/`view-worker.js` the 3D viewer fed by `streamGeometry`, drawn by `render-gpu.js` (WebGPU) or `render-gl.js` (WebGL2); `embed.js` the `<ifc-viewer>` element for any site (an iframe of `view.html?embed=1`, the file downloaded by the host page and posted to it; the snippet decides the background), `embed.html` its page with the copyable snippet, `demo.ifc` the house it shows, written by `scripts/make-demo.py`; `engine.js` shared loading of the module and schemas); `scripts/build-web.sh` builds both into `target/web`.
- `docs/` — user documentation (console, web, report, formats, testing, versions and releases, release notes used by `.github/workflows/release.yml`).
- `schemas/` — `<id>.exp` files, fetched by `scripts/fetch-schemas.sh` (copyrighted, never commit them or the generated IR).
- `samples/` — sample IFC files listed in `crates/ifcforge-step/samples.tsv`, fetched by `scripts/fetch-samples.sh` (never commit them).

## Commands

```bash
./scripts/fetch-schemas.sh            # once
./scripts/fetch-samples.sh            # once: sample IFC files for the step tests
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
IFCFORGE_REQUIRE_SCHEMAS=1 IFCFORGE_REQUIRE_SAMPLES=1 cargo test --workspace
cargo run --release -p ifcforge-cli -- schema info IFC4X3_ADD2
cargo run --release -p ifcforge-cli -- schema compile-all   # every downloaded version
cargo run --release -p ifcforge-cli -- check model.ifc --memory 64
cargo run --release -p ifcforge-cli -- convert model.ifc model.ifcZIP --memory 64
cargo run --release -p ifcforge-cli -- convert model.ifc model-2x3.ifc --schema IFC2X3 --validate
cargo run --release -p ifcforge-cli -- schema diff IFC4_ADD2_TC1 IFC2X3_TC1
cargo run --release -p ifcforge-cli -- geometry model.ifc model.glb   # --info: georeferencing
cargo run --release -p ifcforge-cli -- crs find 45.07 7.69            # EPSG codes at a place; info, to-latlon, to-map, map-conversion
scripts/build-epsg.py                                             # rewrite the EPSG tables from a pinned pyproj wheel
scripts/pset-changes.py                                           # standard property set rules of the migration tables
scripts/check-budgets.sh target/release/ifcforge samples/*.ifc   # same verdict at every budget
./scripts/test-c-api.sh                                           # C API, header = exports
./scripts/test-bindings.sh                                        # Python, .NET, JavaScript
./scripts/build-web.sh                                            # web app into target/web
```

## Conventions

- Parsing and compilation are strict (ISO 10303-11) by default; lenient mode exists only for known defects in published schemas (syntax deviations, errors inside expressions) and must report every deviation as a warning. Errors in declarations are never downgraded.
- `tests/all_versions.rs` pins a fingerprint of the Part 21 layouts of every registered schema: a change there alters how IFC files are read and must be justified (regenerate with `IFCFORGE_PRINT_FINGERPRINTS=1`).

- Every source file starts with `// SPDX-License-Identifier: AGPL-3.0-only` and the copyright line.
- `unsafe` is forbidden workspace-wide; if ever needed, it must be isolated, justified and reviewed.
- Versions follow Semantic Versioning (`docs/releasing.md`): one workspace version in the root `Cargo.toml`, changed only when a release is published; below 1.0, patch for fixes only, minor for new features or incompatible changes. Tag `vX.Y.Z` (matching `Cargo.toml`) only after CI passes and the maintainer approves.
- Bump `FORMAT_VERSION` in `crates/ifcforge-schema/src/ir.rs` on any incompatible IR change.
- English only for everything in the repository and on GitHub: code, comments, identifiers, docs, commit messages, PR/issue text, release notes, CI output. Conversation with the maintainer may be in Italian; nothing Italian is ever committed or published.
