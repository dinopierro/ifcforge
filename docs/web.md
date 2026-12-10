# ifcforge web application

The web application reads, validates and converts IFC files (STEP `.ifc`, `.ifcXML`, `.ifcZIP`) in the browser, with the same engine and the same reports as the [console application](console.md). The file never leaves the computer: a WebAssembly module reads it in the browser, a slice at a time, so files of several gigabytes can be checked without loading them whole.

## Open it

- **Online**: <https://dinopierro.github.io/ifcforge/>, always the latest release. It works on computers, tablets and phones (iPhone and iPad included).
- **On your computer**: download `ifcforge-<version>-web.zip` from the [latest release](https://github.com/dinopierro/ifcforge/releases/latest), extract it, and serve the folder over HTTP (browsers do not run WebAssembly workers from `file://` pages). For example, with Python:

  ```bash
  cd ifcforge-0.2.0-web
  python3 -m http.server 8000
  ```

  then open <http://localhost:8000>. Any static web server works.
- **From source**: `scripts/build-web.sh` builds the module and the page into `target/web`; serve that folder the same way.

Supported browsers: current Chrome, Edge, Firefox and Safari (WebAssembly, Web Workers, `FileReaderSync`; the Origin Private File System for spilling to storage).

## Use it

1. **File**: drop the file on the page, or choose it.
2. **Options**:
   - *Memory budget (MiB)*: memory for the structures that grow with the file; the rest is written to the browser's private storage (OPFS) and read back when needed. Leave it empty for no limit. A WebAssembly module cannot use more than 4 GiB, so for large files set a budget (for example 512).
   - *Schema file*: an EXPRESS file to validate against instead of the schema the file declares (for STEP files of other schemas).
   - *Evaluate the rules of the schema*: WHERE, UNIQUE, inverse, global rules and derived attributes. Clear it to only read the file and check the instances.
   - *Strict reading*: stop at the first deviation from ISO 10303-21.
3. **Check the file**. Every step appears as it starts, and the page is never still while the check runs:
   - a spinner and the total elapsed time next to the *Progress* title;
   - for each step, a bar with the percentage, the amount done and the total, the elapsed time, the speed and the estimated time left when the total is known; an animated sliding bar when it is not;
   - under the bar, what the step is doing right now (the ZIP entry, the pass of the transcoder or of the reference index, the global rule being evaluated, where the schema is downloaded from);
   - the steps: loading and starting the engine, identifying the file, downloading the schema (or reading it from the browser cache), preparing browser storage, decompressing, compiling the schema, transcoding ifcXML, reading, checking instances, evaluating rules (with indexing references nested in it), comparing UNIQUE values, evaluating global rules, locating lines, building the report, freeing browser storage.

   The clocks tick in the page even while the engine is busy inside a step. With *reduce motion* set in the operating system, the bars and spinners pulse gently instead of moving.
4. **Result**: the verdict, the full report in the page, and buttons to open it in a tab or download it as HTML and JSON (`<file name>.report.html`, `<file name>.report.json`), identical in content to the console's.

## Convert a file

The *Convert* tab (or the page address ending in `#convert`) converts the file instead of checking it:

- *Output format*: IFC (STEP), ifcXML, ifcZIP holding STEP or ifcXML.
- *Schema version*: keep the file's, or migrate it to IFC2x3, IFC4 or IFC4.3. Every instance is converted, and a report lists every change: what was renamed, what changed type, and what could not be carried over (see [the model runtime](model.md#migrating-between-schema-versions)).
- *Validate the result*: the schema and its rules, on the converted model.
- *Memory budget*: as for checking; data beyond it is spilled to the browser's private storage.

The progress shows every step as for a check (loading the engine, downloading the schemas, reading, converting instances, opening the converted model, validating, writing, saving the result). The result is written to a file of the browser's private storage, never held whole in memory, and the page offers it for download (`<name>.<schema>.<format>`), with the migration report in the page and as HTML and JSON downloads.

The conversion runs the module of the JavaScript binding (`ifcforge.mjs`, `ifcforge.wasm`) in a module worker (`convert.js`).

The first time a schema is needed, the page downloads it from its pinned buildingSMART URL on GitHub and keeps it in the browser cache; the module checks its SHA-256 before using it. Nothing else is sent anywhere.

## How it works

- `index.html`, `app.js` and `style.css` are the page; `worker.js` runs the module in a Web Worker so that the page stays responsive.
- `ifcforge_web.wasm` is built from `tools/ifcforge-web` for `wasm32-unknown-unknown`, without any binding generator. The worker gives it the file (read synchronously with `FileReaderSync`), a clock, a progress callback and, when the browser allows it, one OPFS file (`createSyncAccessHandle`) in which all spilled data lives; the file is deleted after each check.
- The report is produced by the same code as the console application (`crates/ifcforge-check`); only the platform field differs (`web (WebAssembly)`).
