# ifcforge

Open-source SDK and toolset for openBIM, built on the buildingSMART standards: IFC 2x3/4/4.3 parsing, authoring and validation, IDS checking, BCF issue management, bSDD integration and model querying, diffing and conversion. Built to go from the file to production workflows.

> ⚠️ **Status: early development.** APIs are not stable yet.

## Goals

ifcforge aims to cover the openBIM standards published by [buildingSMART International](https://www.buildingsmart.org/):

| Standard | Scope | Status |
|---|---|---|
| **IFC 2x3 / IFC 4 / IFC 4.3** (ISO 16739-1:2024) | Parse, author, validate STEP (`.ifc`), XML (`.ifcXML`) and zipped (`.ifcZIP`) models | Planned |
| **IDS 1.0** | Information Delivery Specification: author and check requirements | Planned |
| **BCF 2.1 / 3.0** | BIM Collaboration Format: file-based (`.bcfzip`) and BCF API | Planned |
| **bSDD** | buildingSMART Data Dictionary: lookup and classification | Planned |
| **MVD** | Model View Definitions: conformance checking | Planned |
| **IFC5** | Next-generation IFC (in development at buildingSMART) | Tracking |

## Design principles

- **Fast and robust.** Every component is benchmarked and fuzzed; malformed input produces diagnostics, never crashes.
- **Low memory, any file size.** Models of many gigabytes must work even in WebAssembly with limited memory: streaming reads, compact indexes, lazy decoding and explicit memory budgets.
- **Schema-driven.** Nothing is hard-coded for a specific IFC version: everything is generated from the official EXPRESS schemas, so new versions are supported by compiling their schema.
- **Faithful to ISO 10303 (STEP).** EXPRESS (Part 11), exchange files (Part 21), SDAI-style data access (Part 22) and XML (Part 28), implemented completely.
- **Any language, web and desktop.** A single Rust core, exposed through a C API, WebAssembly and language bindings.

## Repository layout

| Path | Contents | Status |
|---|---|---|
| [`crates/ifcforge-express`](crates/ifcforge-express) | Lexer and parser for the complete EXPRESS language (ISO 10303-11) | ✅ |
| [`crates/ifcforge-schema`](crates/ifcforge-schema) | Compiles EXPRESS into the **Schema IR**, the language-neutral, resolved description of a schema | ✅ |
| [`tools/ifcforge-cli`](tools/ifcforge-cli) | `ifcforge` command-line tool | ✅ |
| [`crates/ifcforge-step`](crates/ifcforge-step) | Streaming STEP Part 21 reader (editions 1–3) with schema validation; writer next | 🚧 |
| `crates/ifcforge-model` | Schema-driven runtime with an SDAI-style API | Next |
| `crates/ifcforge-geometry`, `viewer/` | Geometry engine and viewer | Planned |

## Getting started

Requires a recent stable [Rust](https://rustup.rs) toolchain.

```bash
# The buildingSMART schemas are not redistributed: download them once
# (all 34 known versions; see schemas/README.md).
./scripts/fetch-schemas.sh
# Optional: the buildingSMART certification datasets used by the Part 21
# tests (35 files, IFC2x3 to IFC4.3), also not redistributed.
./scripts/fetch-samples.sh

# Build and test
cargo test --workspace

# Compile a schema into the Schema IR
cargo run --release -p ifcforge-cli -- schema compile IFC4X3_ADD2 -o schemas/ir/IFC4X3_ADD2.json
cargo run --release -p ifcforge-cli -- schema info IFC4X3_ADD2

# Every known IFC version, from IFC 1.5.1 to the IFC 4.4 previews
cargo run --release -p ifcforge-cli -- schema list
cargo run --release -p ifcforge-cli -- schema compile-all

# Read a Part 21 file: header, statistics, validation, one instance
cargo run --release -p ifcforge-cli -- step info model.ifc
cargo run --release -p ifcforge-cli -- step check model.ifc
cargo run --release -p ifcforge-cli -- step get model.ifc '#42'
```

### The Schema IR

The Schema IR (JSON, versioned) is the contract shared by every ifcforge runtime and code generator, in any language. For each schema it contains:

- every type and entity, sorted by name, with numeric ids and all references resolved;
- for each entity, the complete **Part 21 attribute layout** (inherited attributes, redeclarations, derived `*` positions);
- inverse attributes linked to their forward attribute, flattened select types, enumeration items;
- WHERE rules, functions and global rules as syntax trees, ready for the EXPRESS interpreter;
- schemas that `USE FROM` / `REFERENCE FROM` other schemas compiled as their long form.

The compiler checks the schema as ISO 10303-11 requires: name resolution in declarations and in every expression (one declaration per scope, arity of calls, attribute references), unique attribute, enumeration and select item names, type specialization of redeclared attributes, inverse attributes, `UNIQUE`, supertype expressions, `SUBTYPE_CONSTRAINT` and `TOTAL_OVER`, aggregate bounds, constant evaluation (no cycles, no division by zero), generalized types only for parameters, and statement rules (`RETURN`, `ESCAPE`, `SKIP`, assignment targets). Expressions are type checked (operands, conditions, assignments and returned values); the check is conservative and leaves to evaluation whatever depends on run-time values. `SchemaIr::check_combination` tells whether a set of entity types forms a valid instance (Annex B: `ABSTRACT`, `ONEOF`, `AND`, `ANDOR`, `SUBTYPE_CONSTRAINT`, `TOTAL_OVER`), without expanding the exponential set of complex entity types. Part 21 layouts of every registered schema are cross-checked against an independent implementation and pinned by fingerprints in the tests. A Schema IR loaded from JSON is validated before use.

### Reading Part 21 files

`StepFile::open` reads a file once, in fixed-size chunks, from any `ByteSource` (a buffer, a file, or a browser blob). It parses the header and the edition 3 ANCHOR, REFERENCE and SIGNATURE sections and builds an index of 16 bytes per entity instance, stored in fixed pages so that it never over-allocates; instances are decoded only on request, by id or in file order. Strings are decoded with every control directive of ISO 10303-21 (`\S\`, `\PA\`–`\PI\` with ISO 8859-1 to 8859-9, `\X\`, `\X2\`, `\X4\`). Malformed input never panics: tolerant mode reports problems and reads what it can, strict mode rejects the file at the first error.

`validate` checks every instance against the compiled schema: known and instantiable types, complex instances (Annex B combinations, alphabetical order), attribute counts, `$` and `*`, value kinds, enumeration items, SELECT members and typed values, aggregate sizes, string and binary widths, and references to existing instances of a compatible type. WHERE rules, UNIQUE rules, inverse cardinalities and global rules need the EXPRESS evaluator and come next.

All 35 buildingSMART certification datasets (IFC2x3 TC1, IFC4 ADD2 TC1, IFC4.3 ADD2) read and validate in strict mode without any diagnostic. Measured on a synthetic IFC4 file of 1 GB (18 million instances) on an Apple silicon laptop: scan 2.3 s (about 420 MiB/s) with a peak of 290 MB, full validation about 120 MiB/s.

## License

ifcforge is **dual-licensed**:

- **Open source:** [GNU Affero General Public License v3.0 only](LICENSE) (`AGPL-3.0-only`).
  You can use, modify and redistribute it freely, provided that any software that includes it, or any network service built on it, is also released under the AGPL-3.0, with its complete source code.
- **Commercial:** if you want to use ifcforge in proprietary software, in a closed-source SaaS, or otherwise without the obligations of the AGPL, you need a **commercial license**. See [COMMERCIAL-LICENSE.md](COMMERCIAL-LICENSE.md).

```
SPDX-License-Identifier: AGPL-3.0-only
Copyright (C) 2026 Dino Pierro
```

## Contributing

Contributions are welcome! Before your first pull request can be merged you will be asked to sign the [Contributor License Agreement](CLA.md); a bot will guide you through it in the pull request. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Disclaimer

IFC, IDS, BCF and bSDD are standards of buildingSMART International. ifcforge is an independent project and is not affiliated with or endorsed by buildingSMART International.
