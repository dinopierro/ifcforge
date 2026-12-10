ifcforge 0.2.0 adds the model runtime: open, navigate, edit, validate and write IFC models from Rust, C, Python, .NET and JavaScript, within a memory budget. The console and web checking tools of 0.1 are unchanged, apart from the fixes below.

## New in 0.2.0

- **Model runtime** (`ifcforge-model`), in the style of SDAI (ISO 10303-22): extents of entities with or without subtypes, every attribute by name (explicit, derived and evaluated, inverse and resolved), `USEDIN`, attribute descriptions, creating, changing and deleting instances with every value checked against the schema, and validation of the edited model with every rule. Edits are an overlay on the file that was read, kept in a log that spills beyond the budget, so models of any size can be edited in a fixed amount of memory. See [the model runtime](https://github.com/dinopierro/ifcforge/blob/main/docs/model.md).
- **Writers**: STEP (ISO 10303-21, unchanged instances copied byte for byte), ifcXML (ISO 10303-28, the IFC4 and the IFC2x3 encodings) and ifcZIP, with ifcforge's own DEFLATE compressor (smaller output than `gzip -6` at a similar speed). Every writer streams: saving a 450 MiB model peaks at about 33 MB.
- **C API** (`ifcforge.h`, shared and static libraries) and the same functions in **WebAssembly** (`ifcforge.wasm`): checked handles, errors with codes and messages, values as JSON, progress callbacks. See [the C API](https://github.com/dinopierro/ifcforge/blob/main/docs/c-api.md).
- **SDAI operations**: deleting an instance removes every reference to it, transactions (`begin`, `commit`, `rollback`), read-only access, aggregate elements (get, add, insert, set, remove), validation of one instance, and the schema as data (entities, types, rules).
- **Host files and stores**: the C API reads files through host callbacks a slice at a time, spills to a host store (OPFS in browsers) and streams its output; the JavaScript binding opens a browser `File` or `Blob` of any size without copying it into WebAssembly memory.
- **`ifcforge convert`**: converts between STEP, ifcXML and ifcZIP, and between schema versions, within a memory budget, with progress and optional validation. See [the console application](https://github.com/dinopierro/ifcforge/blob/main/docs/console.md#convert-a-file).
- **Migration between schema versions**: any model to IFC2x3, IFC4 or IFC4.3 (and between releases of a generation), in the console (`ifcforge convert --schema`), the web application (*Convert*), the C API and every binding. Every instance is converted using the two schemas and built-in tables between generations (renames, defaults, fallbacks, tessellated geometry as faceted breps, dates, material and profile properties...), and a report in HTML and JSON lists every change by entity and attribute, says what was lost or changed type, and gives the validation of the result. Every buildingSMART sample migrates to every generation into a valid model. `ifcforge schema diff` shows the changes between two schemas. See [the model runtime](https://github.com/dinopierro/ifcforge/blob/main/docs/model.md#migrating-between-schema-versions).
- **Web conversion**: the web application converts between STEP, ifcXML and ifcZIP and between schema versions, writing the result to browser storage and offering it for download.
- **Coverage of the official versions**: for IFC2x3, IFC4 and IFC4.3, every entity, attribute, enumeration item and SELECT member is written and read back with no difference in STEP, ifcXML (both encodings) and ifcZIP, and the same holds for the 27 other releases a file can name; the tests check it on every change. See [coverage](https://github.com/dinopierro/ifcforge/blob/main/docs/coverage.md).
- **Bindings** for Python (3.8+, ctypes), .NET (10) and JavaScript (Node 18+ and browsers), without dependencies, tested on Linux, macOS and Windows. Each has a complete guide, with an example for every operation, run on every change: [Python](https://github.com/dinopierro/ifcforge/blob/main/docs/python.md), [.NET](https://github.com/dinopierro/ifcforge/blob/main/docs/dotnet.md), [JavaScript](https://github.com/dinopierro/ifcforge/blob/main/docs/javascript.md). See also [the bindings](https://github.com/dinopierro/ifcforge/blob/main/docs/bindings.md).

## Fixed in 0.2.0

- ifcZIP and other DEFLATE data: a stored (uncompressed) block followed by another block could be read wrongly, ending the content early. Archives written by some tools with several stored blocks are now read completely.
- ifcXML: lists of lists whose rows are written as elements (`seq-` names, or rows of entity instances) are read, and the schema is recognized from any namespace of the form `.../IFC/RELEASE/<schema>`. A typed SELECT value holding references (`IfcPropertySetDefinitionSet` of IFC4 and IFC4.3) is read.
- Reading an attribute that the entity does not have is an error, not an unset value, so a misspelled name is noticed.

## The checking tools

- Read IFC files in every exchange format: STEP physical files (ISO 10303-21, editions 1 to 3), ifcXML (ISO 10303-28, IFC2x2/IFC2x3 and IFC4/IFC4.3 encodings) and ifcZIP (stored or DEFLATE, ZIP64). Any other STEP file is read too, and validated against its EXPRESS schema when given.
- Identify the exact schema release among every published IFC version (IFC 1.5.1 to the IFC 4.4 previews) and download its EXPRESS text from a pinned URL, verified by SHA-256.
- Validate every instance against the schema and evaluate every rule: WHERE, UNIQUE, inverse cardinalities, unique aggregate elements, derived attributes, bounds depending on values, global rules.
- Work within a memory budget: the structures that grow with the file spill to temporary files (OPFS in the browser), with the same results at any budget.
- Show live progress of every step, never a still screen: percentage, amounts, speed and time left when the total is known, an animated indicator when it is not, and what is being done right now. Write a detailed report (HTML and JSON): everything read, the schema, every check performed or not applicable with the reason, every rule of the schema, the problems with their lines, and the verdict.

## Downloads

| File | System |
|---|---|
| `ifcforge-<version>-macos-universal.tar.gz` | macOS 11 or later, Apple silicon and Intel |
| `ifcforge-<version>-linux-x86_64.tar.gz` | Linux x86-64 (static, any distribution) |
| `ifcforge-<version>-linux-aarch64.tar.gz` | Linux ARM64 (static, any distribution) |
| `ifcforge-<version>-windows-x86_64.zip` | Windows 10 or later, x64 |
| `ifcforge-<version>-web.zip` | The web application, to serve from any static web server |
| `ifcforge-library-<version>-<system>.tar.gz` / `.zip` | The C library (shared and static) for the same systems, with `ifcforge.h` and the Python and .NET bindings |
| `ifcforge-javascript-<version>.zip` | The JavaScript package with `ifcforge.wasm` |
| `SHA256SUMS.txt` | Checksums of the files above |

The IFC schemas are copyrighted by buildingSMART and are not included: they are downloaded on first use (`curl` is required for the console application) or can be placed in a local folder for offline use.

## Documentation

- [Model runtime](https://github.com/dinopierro/ifcforge/blob/main/docs/model.md)
- [C API](https://github.com/dinopierro/ifcforge/blob/main/docs/c-api.md)
- [Bindings](https://github.com/dinopierro/ifcforge/blob/main/docs/bindings.md)
- [Console application](https://github.com/dinopierro/ifcforge/blob/main/docs/console.md)
- [Web application](https://github.com/dinopierro/ifcforge/blob/main/docs/web.md)
- [The report](https://github.com/dinopierro/ifcforge/blob/main/docs/report.md)
- [Formats](https://github.com/dinopierro/ifcforge/blob/main/docs/formats.md)
- [Testing files on every platform](https://github.com/dinopierro/ifcforge/blob/main/docs/testing.md)

The macOS binary is not notarized: if macOS blocks it, run `xattr -d com.apple.quarantine ifcforge` once.
