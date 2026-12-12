# ifcforge

Open-source SDK and toolset for openBIM, built on the buildingSMART standards. Its purpose: **view, check, convert and federate IFC files**, in every version and exchange format, on any device and within a memory budget, from the console, the browser or your own code. All four are covered today, end to end; IDS checking, BCF issue management and bSDD integration come next.

> ⚠️ **Status: early development.** APIs are not stable yet.

## View, check, convert and federate IFC files now

The tools read, validate, convert, federate and show IFC files in every exchange format (STEP `.ifc`, `.ifcXML`, `.ifcZIP`, and IFC5 `.ifcx`, checked as IFC4.3), within a memory budget you choose, showing the progress of each step, and write a detailed report of everything read and checked:

- **Console application** for macOS, Windows and Linux: download it from the [latest release](https://github.com/dinopierro/ifcforge/releases/latest) and run `ifcforge check model.ifc`, or `ifcforge convert model.ifc model.ifcZIP` to convert between STEP, ifcXML, ifcZIP and IFC5 (IFCX), and between every IFC version from IFC 1.5.1 to IFC4.4 with a report of what changed (`--schema IFC4`), the result meeting what the target version requires, standard property sets included; `ifcforge federate` merges several models of one project into one. See [docs/console.md](docs/console.md).
- **Web application** (WebAssembly): **[open it now](https://dinopierro.github.io/ifcforge/)**, on a computer, tablet or phone. A library of your models, kept in the browser and never uploaded: view each in 3D, check it with the report, save it in another format or IFC version, and federate the models of one project. The [viewer alone](https://dinopierro.github.io/ifcforge/embed.html) shows a model from a link and goes on any site with two lines of HTML. See [docs/web.md](docs/web.md).

Both produce the same [report](docs/report.md) (HTML and JSON): the exact schema release, every check performed or not applicable and why, every rule of the schema, the problems with their lines, and the verdict. [docs/testing.md](docs/testing.md) explains how to check files on every platform and with different memory budgets; [docs/formats.md](docs/formats.md) how each format is read.

## Use it from your code

The same engine opens, navigates, edits, validates and writes IFC models from Rust, C, Python, .NET and JavaScript (WebAssembly), with an API in the style of SDAI (ISO 10303-22), within a memory budget:

```python
import ifcforge
schemas = ifcforge.Schemas("schemas")
with ifcforge.Model.open("house.ifc", schemas) as model:
    wall = model.instances_of("IfcWall")[0]
    print(model.get(wall, "Name"), model.get(wall, "ContainedInStructure"))
    model.set(wall, "Name", "Renamed")
    print(model.validate()["valid"])
    model.save("house.ifcZIP")
```

See [docs/model.md](docs/model.md) (the runtime and its measurements), [docs/c-api.md](docs/c-api.md) and [docs/bindings.md](docs/bindings.md), with complete guides for [Python](docs/python.md), [.NET](docs/dotnet.md) and [JavaScript](docs/javascript.md). [docs/coverage.md](docs/coverage.md) states what is read, written, validated and migrated for IFC2x3, IFC4 and IFC4.3, and how it is verified.

## Goals

ifcforge aims to cover the openBIM standards published by [buildingSMART International](https://www.buildingsmart.org/):

| Standard | Scope | Status |
|---|---|---|
| **IFC 2x3 / IFC 4 / IFC 4.3** (ISO 16739-1:2024) | Parse, author, validate STEP (`.ifc`), XML (`.ifcXML`) and zipped (`.ifcZIP`) models | Reading, validation, editing and writing; conversion between every version ✅ |
| **Validation Service rules** | The normative rules of the buildingSMART Validation Service (`ifc-gherkin-rules`) | Run natively ✅ ([rules](docs/rules.md)) |
| **IDS 1.0** | Information Delivery Specification: author and check requirements | Planned |
| **BCF 2.1 / 3.0** | BIM Collaboration Format: file-based (`.bcfzip`) and BCF API | Planned |
| **bSDD** | buildingSMART Data Dictionary: lookup and classification | Planned |
| **MVD** | Model View Definitions: conformance checking | Planned |
| **IFC5** | Next-generation IFC (in development at buildingSMART): IFCX, JSON, alpha | Writing from any IFC version and reading into IFC4.3, streaming, layers included; checked as IFC4.3 ✅ ([IFCX](docs/ifcx.md)) |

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
| [`crates/ifcforge-step`](crates/ifcforge-step) | Streaming STEP Part 21 reader (editions 1–3) and writer, schema validation, ZIP and DEFLATE | ✅ |
| [`crates/ifcforge-eval`](crates/ifcforge-eval) | EXPRESS evaluator: functions, derived and inverse attributes, and every rule of a schema (WHERE, UNIQUE, inverse cardinalities, global rules) | ✅ |
| [`crates/ifcforge-check`](crates/ifcforge-check) | Reading and validation of a file in any format (STEP, ifcXML, ifcZIP) with progress and the detailed report | ✅ |
| [`tools/ifcforge-web`](tools/ifcforge-web), [`web/`](web) | WebAssembly module and page of the web application | ✅ |
| [`crates/ifcforge-model`](crates/ifcforge-model) | Schema-driven runtime with an SDAI-style API: navigate, edit, validate, migrate between schema versions, federate models, write STEP, ifcXML and ifcZIP ([docs](docs/model.md)) | ✅ |
| [`crates/ifcforge-ffi`](crates/ifcforge-ffi) | C API (`ifcforge.h`) and WebAssembly module of the runtime ([docs](docs/c-api.md)) | ✅ |
| [`bindings/`](bindings) | Python, .NET and JavaScript bindings ([docs](docs/bindings.md)) | ✅ |
| [`crates/ifcforge-geometry`](crates/ifcforge-geometry) | Geometry engine: placements and georeferencing, curves, profiles, solids, Booleans, alignments, GLB and OBJ ([docs](docs/geometry.md)) | ✅ |
| [`crates/ifcforge-rules`](crates/ifcforge-rules) | The buildingSMART Validation Service rules, run natively ([docs](docs/rules.md)) | ✅ |
| [`crates/ifcforge-crs`](crates/ifcforge-crs) | Coordinate reference systems: the EPSG Dataset, map projections, datum transformations, georeferencing of a site ([docs](docs/crs.md)) | ✅ |
| `viewer/` | WebGPU viewer | Planned |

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

# Read and validate a file in any format, with the detailed report
cargo run --release -p ifcforge-cli -- check model.ifczip --memory 256

# Build the web application into target/web
./scripts/build-web.sh

# The C library, its test, and the tests of the Python, .NET and JavaScript bindings
cargo build --release -p ifcforge-ffi
./scripts/test-c-api.sh
./scripts/test-bindings.sh

# Lower-level tools on Part 21 files: header, statistics, validation, one instance
cargo run --release -p ifcforge-cli -- step info model.ifc
cargo run --release -p ifcforge-cli -- step check model.ifc
cargo run --release -p ifcforge-cli -- step check model.ifc --rules   # also the schema's rules
cargo run --release -p ifcforge-cli -- step check model.ifc --rules --memory 256   # indexes within ~256 MiB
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

`validate` checks every instance against the compiled schema: known and instantiable types, complex instances (Annex B combinations, alphabetical order), attribute counts, `$` and `*`, value kinds, enumeration items, SELECT members and typed values, aggregate sizes, string and binary widths, references to existing instances of a compatible type, and edition 3 references (instances and values declared in the REFERENCE section, `#NAME` and `@NAME` constants of the schema). The rules of the schema are checked by `ifcforge-eval` (below).

#### Memory budget

`ReadOptions::memory_budget` bounds the memory of the index: pages beyond the budget are written to a spill store and read back through a small cache of 4 KiB blocks, so lookups stay exact. The store is a temporary file by default where there is a file system; in a browser, the host provides one (for example over an OPFS file) through `ReadOptions::spill`. The order of instances by id, needed when a file's ids are not ascending, is sorted within the same budget (sorted runs spilled and merged). A spill store is a closure, so a host can capture whatever it needs (an OPFS handle, a directory). `RuleOptions::memory_budget` does the same for the structures of the rules that grow with the population: three quarters for the reverse reference index, built a window of instances at a time when it does not fit; an eighth for the UNIQUE hashes, sorted within the budget; an eighth for the extents of global rules, and a global rule whose extents do not fit is reported as not evaluable instead of exceeding it. The command line splits `--memory <MiB>` between reader and rules. On the synthetic 1 GB file with every rule checked, the peak goes from 512 MB without a budget to 332 MB with `--memory 256` (rules about 35% slower) and 125 MB with `--memory 64` (about 2.5 times slower); outside the budgeted structures the reader and the evaluator need about 50 MB. Results are identical with or without a budget, as the tests check on every sample with everything spilled.

All 35 buildingSMART certification datasets (IFC2x3 TC1, IFC4 ADD2 TC1, IFC4.3 ADD2) read and validate in strict mode without any diagnostic. Measured on a synthetic IFC4 file of 1 GB (18 million instances) on an Apple silicon laptop: scan 2.3 s (about 420 MiB/s) with a peak of 290 MB, full validation about 135 MiB/s.

### Checking the rules of a schema

`ifcforge-eval` runs EXPRESS on a population read by `ifcforge-step`: every expression and statement of ISO 10303-11 (three-valued logic, aggregates and their operators, `QUERY`, intervals, `LIKE`, entity constructors and `||`, `ALIAS`, `CASE`, `REPEAT` with `WHILE`/`UNTIL`, `ESCAPE`/`SKIP`, `VAR` parameters), the built-in functions and procedures of clause 15 (`TYPEOF`, `USEDIN`, `ROLESOF`, `SIZEOF`, `NVL`, `VALUE_UNIQUE`, `HIINDEX`, …), derived attributes (including redeclarations written as `*`) and inverse attributes. `check_rules` checks, in one pass over the file:

- the WHERE rules of every entity and of every defined type, through alias chains, selects and aggregates;
- the UNIQUE rules of entities, across all instances of the entity and its subtypes;
- the cardinality of inverse attributes (`SET [1:?]`, `SET [0:1]`, single-valued), honouring redeclarations;
- the uniqueness of the elements of `SET` and `... OF UNIQUE` aggregates;
- global rules (`RULE ... FOR`), on the extents of their entities;
- the values of derived attributes against their declared types: type rules, aggregate sizes, string widths and unique elements (an `ARRAY [0:n]` built by a function must have its `n + 1` elements);
- aggregate bounds of explicit attributes that depend on other values (`LIST [1:SELF\IfcVoxelData.GridSize]`); fixed bounds are already checked when the file is validated.

A rule is violated only when it evaluates to FALSE (UNKNOWN satisfies it, and a UNIQUE rule ignores instances with an indeterminate value); a rule that cannot be evaluated is reported separately. As ISO 10303-11 prescribes, a reference to an attribute that the instance does not have (a group or select value of another type than the rule expects) is indeterminate, so `FALSE AND ?` is still FALSE. Instances of other files (edition 3 REFERENCE section) and external values are indeterminate; `#NAME` and `@NAME` are the values of the schema constants. Evaluation is bounded in steps and in stack, so a looping or deeply recursive function ends with an error and never hangs or overflows, also on small WebAssembly stacks.

Instances are decoded on demand through a small cache. Inverse attributes, `USEDIN` and `ROLESOF` use a reverse reference index built on first use from the raw bytes, without decoding: 4 bytes per instance and 5 per reference, with the attribute holding each reference so that most inverse attributes are resolved without reading the referencing instances. Entity instances built in functions are shared by reference, as in EXPRESS: an attribute assigned through one variable is seen through every variable and aggregate holding the instance, while aggregates and other values are copied on assignment; instances of the file are never changed (assigning an attribute of one works on a local copy). Functions cannot change the population, so the results of recent calls are remembered (4,096 slots; small arguments without instances built in functions, results copied on every use) and a call repeated with the same arguments is not evaluated again. UNIQUE rules keep 8 bytes per instance (a keyed 32-bit hash of the values and the position); instances whose hashes match are compared value by value at the end.

Every rule holds on the 35 certification datasets (about 522,000 evaluations). Every rule, function and derived attribute of all 34 registered schemas is also run on generated populations (one instance of each instantiable entity in three variants, with values of the declared types, plus complex instances of the valid `AND`/`ANDOR` combinations; no published IFC schema allows any, so in IFC every complex instance is invalid, and complex instances are tested on a dedicated schema): none fails because of the evaluator; the only failures come from the arbitrary data (reference cycles, indices out of range). Targeted mutations of the IFC4 and IFC4.3 datasets are all detected, 1,040 of 1,040: zero directions, negative lengths, parallel axes, wrong representation types, user-defined types without a name, wrong units, mixed dimensions, self-aggregation, wrong type objects, ratios out of range, duplicate GlobalIds, a second project, repeated set elements, an object typed twice. On the synthetic 1 GB IFC4 file: 112 million rule evaluations in about 48 s (21 MiB/s), with a peak of 505 MB without a memory budget.

## License

ifcforge is **dual-licensed**:

- **Open source:** [GNU Affero General Public License v3.0 only](LICENSE) (`AGPL-3.0-only`).
  You can use, modify and redistribute it freely, provided that any software that includes it, or any network service built on it, is also released under the AGPL-3.0, with its complete source code.
- **Commercial:** if you want to use ifcforge in proprietary software, in a closed-source SaaS, or otherwise without the obligations of the AGPL, you need a **commercial license**. See [COMMERCIAL-LICENSE.md](COMMERCIAL-LICENSE.md).

```
SPDX-License-Identifier: AGPL-3.0-only
Copyright (C) 2026 Dino Pierro
```

### Third-party data

- `crates/ifcforge-rules/gherkin`: the rules of [ifc-gherkin-rules](https://github.com/buildingSMART/ifc-gherkin-rules) by buildingSMART International, MIT license.
- `crates/ifcforge-crs/data`: a subset of the EPSG Geodetic Parameter Dataset, owned by IOGP and used under the [EPSG terms of use](https://epsg.org/terms-of-use.html), which apply to anyone who receives it ([notice](crates/ifcforge-crs/NOTICE.md)).

## Contributing

Contributions are welcome! Before your first pull request can be merged you will be asked to sign the [Contributor License Agreement](CLA.md); a bot will guide you through it in the pull request. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Disclaimer

IFC, IDS, BCF and bSDD are standards of buildingSMART International. ifcforge is an independent project and is not affiliated with or endorsed by buildingSMART International.
