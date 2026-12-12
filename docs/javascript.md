# ifcforge for JavaScript

This guide explains everything the JavaScript binding can do with an IFC file, in Node and in browsers: open it in any format, find and read every piece of information it holds, change it, create new data, validate it, save it in any format, and migrate it to another IFC version. Every Node example on this page is part of [`bindings/javascript/examples/tour.mjs`](../bindings/javascript/examples/tour.mjs), which runs on the buildingSMART samples on every change, so the code here works as written. The browser examples follow the [web application](web.md)'s converter (`web/convert.js`), which uses this binding.

The binding is one ES module, `ifcforge.mjs`, over the ifcforge WebAssembly module `ifcforge.wasm` (the C API compiled to wasm32), with no dependencies and TypeScript declarations in `ifcforge.d.ts`. The same functions exist in [Python](python.md), [.NET](dotnet.md) and [C](c-api.md).

- [Install](#install)
- [Concepts](#concepts)
- [Opening a file](#opening-a-file)
- [In the browser](#in-the-browser)
- [Model information and header](#model-information-and-header)
- [Finding instances](#finding-instances)
- [Reading attributes](#reading-attributes)
- [Values](#values)
- [Querying a model: recipes](#querying-a-model-recipes)
- [The schema as data](#the-schema-as-data)
- [Changing a model](#changing-a-model)
- [Creating a model from nothing](#creating-a-model-from-nothing)
- [Validating](#validating)
- [Writing](#writing)
- [Migrating to another IFC version](#migrating-to-another-ifc-version)
- [Large files](#large-files)
- [Errors](#errors)
- [Reference](#reference)

## Install

1. **The package.** Download `ifcforge-javascript-<version>.zip` from the [latest release](https://github.com/dinopierro/ifcforge/releases/latest): it holds `ifcforge.mjs`, `ifcforge.d.ts`, `ifcforge.wasm`, `package.json`, this guide and the examples. Use the folder as a local package (`npm install ./ifcforge-javascript-<version>`) or copy the files next to your code. Or build it: `cargo build --release --target wasm32-unknown-unknown -p ifcforge-ffi`, then copy `target/wasm32-unknown-unknown/release/ifcforge.wasm` next to `ifcforge.mjs`.
2. **Node** 18 or later; **browsers** with WebAssembly and ES modules (every current browser). Big files are opened in a Web Worker (see [In the browser](#in-the-browser)).
3. **The schemas.** The EXPRESS files are copyrighted by buildingSMART and are not distributed with ifcforge. The module holds no files: you give it the text of each schema it needs with `schemas.addText(id, text)`. `scripts/fetch-schemas.sh` downloads them into `schemas/`; in a browser, fetch them from where you host them, or from the pinned buildingSMART URL of `ifc.registry()` (the web application does this and checks the SHA-256).

Run the tour: `node bindings/javascript/examples/tour.mjs <repository> <output directory>`.

```js
import { load, ref, enumItem, typed, IfcError, openSpill, STEP, IFCXML, IFCZIP, IFCZIP_XML } from "ifcforge";

const ifc = await load(); // ifcforge.wasm next to ifcforge.mjs (or load(bytes), load(url))
console.log("ifcforge", ifc.version);
for (const entry of ifc.registry()) {
  if (entry.status === "current") console.log(entry.id, entry.file_schema, entry.release, entry.url);
}
console.log(ifc.detectSchema(SAMPLE)); // "IFC4_ADD2_TC1": a path (Node)
assert.equal(ifc.detectSchema(readFileSync(SAMPLE)), "IFC4_ADD2_TC1"); // or bytes
```

`load(source)` instantiates the module: with no argument, `ifcforge.wasm` next to `ifcforge.mjs`; or bytes (`ArrayBuffer`, `Uint8Array`), or a URL. Each `load` gives an independent instance: in a browser, call it in each worker. `ifc.registry()` returns one object per IFC version: `id` (the schema id to give `addText`), `file_schema` (the names a file can declare in `FILE_SCHEMA`), `release`, `status`, `file`, `url`, `sha256`, and for migrations `generation`, `generation_index` (oldest first) and `canonical`: a migration between generations needs the source, the target and the canonical schema of every generation in between. `ifc.detectSchema(source)` reads the header of a file (bytes, a path in Node, a File or Blob in a worker; inside an ifcZIP too) and returns the id of the schema it needs: load that one.

## Concepts

| Object | What it is |
|---|---|
| `ifc` | The loaded module: `version`, `registry()`, `detectSchema()`, `schemas()`, `open()`, `create()`, `migrationPreview()`. |
| `Schemas` (`ifc.schemas()`) | The EXPRESS schemas available, given with `addText`. Compiled when first needed, shared by every model opened with it. |
| `Model` | One IFC population: the instances of a file you opened, or of a new model. You read, change, validate, write and migrate it. |
| instance id | A number: the `#123` of the STEP file. Ids are stable while the model lives; new instances get new ids. |
| value | Plain JSON values: `null`, numbers, strings, arrays, and small objects for references (`{ref: 12}`), enumeration items (`{enum: "ELEMENT"}`) and typed values (`{type: "IFCLABEL", value: "a"}`). See [Values](#values). |
| `IfcError` | Every failure of the library: `code` (an `IFC_ERR_*` number) and `kind` (`io`, `read`, `schema`, `not found`, `decode`, `value`, `evaluation`, `argument`, `internal`). |

Rules that hold everywhere:

- Names of entities, attributes and types are not case-sensitive (`IfcWall`, `IFCWALL`).
- Nothing in the library is IFC-version specific: every registered IFC version (IFC2x3, IFC4, IFC4.3, and the earlier and intermediate releases) works the same way, driven by its schema.
- Every call is synchronous. Long work (opening, validating, writing, migrating) blocks the thread it runs on: in a browser, run it in a Web Worker and report progress with `postMessage`.
- **Free what you create.** WebAssembly memory is not garbage-collected: call `model.free()` and `schemas.free()` when you are done (a migrated model too). A wasm32 module has at most 4 GiB of memory, which never shrinks.
- A model never holds the whole file in memory unless you give it bytes: from a path, a File or a Blob, the file is indexed (about 20 bytes per instance) and each instance is decoded when you read it. See [Large files](#large-files).

## Opening a file

```js
const schemas = ifc.schemas();
function addSchema(id) {
  schemas.addText(id, readFileSync(path.join(ROOT, "schemas", `${id}.exp`), "utf8"));
}
addSchema(ifc.detectSchema(SAMPLE));
addSchema("IFC2X3_TC1"); // for the migrations below
addSchema("IFC4X3_ADD2");
```

`addText(id, text)` gives the EXPRESS text of registered schema `id` (`IFC2X3_TC1`, `IFC4_ADD2_TC1`, `IFC4X3_ADD2`...). Add every schema you will open, create or migrate to.

`ifc.open(source, schemas, options)` opens STEP, ifcXML or ifcZIP holding either, or IFC5 (IFCX, read into IFC4.3); the format and the schema are recognized from the content, not from the name. `ifc.openLayers(sources, schemas, options)` opens IFC5 (IFCX) files as layers of one model, the first the weakest.

```js
// From a path (Node), read a slice at a time while the model lives.
const model = ifc.open(SAMPLE, schemas);
console.log(model.count, "instances");

// With a memory budget and progress.
const progress = (stage, done, total, detail) =>
  process.stdout.write(total ? `\r${stage}: ${Math.floor((100 * done) / total)}%` : `\r${stage}: ${done}`);
ifc.open(SAMPLE, schemas, { memoryBudget: 64 << 20, progress }).free();

// From bytes (a Uint8Array or ArrayBuffer): copied once into the module.
const fromBytes = ifc.open(new Uint8Array(readFileSync(SAMPLE)), schemas);
fromBytes.free();

// From any reader: { size, read(offset, length) -> Uint8Array }.
const data = readFileSync(SAMPLE);
const reader = { size: data.length, read: (offset, length) => data.subarray(offset, offset + length) };
const fromReader = ifc.open(reader, schemas);
fromReader.free();

// Strict reading: any reading problem is an error.
const strict = ifc.open(SAMPLE, schemas, { strict: true });
assert.equal(strict.info.reading_errors, 0);
strict.free();

// Errors are IfcError, with the code and its kind.
try {
  ifc.open(path.join(OUT, "missing.ifc"), schemas);
} catch (e) {
  console.log(e instanceof IfcError, e.kind, e.code, e.message);
}
```

| Source | Read how |
|---|---|
| a path or `URL` (Node) | A slice at a time while the model lives; the file is closed by `free()`. |
| a `File` or `Blob` (browser worker) | A slice at a time with `FileReaderSync`, while the model lives. |
| `Uint8Array`, `ArrayBuffer`, `Buffer` | Copied once into the module's memory. |
| `{size, read(offset, length)}` | Your own reader, called synchronously while the model lives: an archive entry, a memory-mapped buffer, a cache. `read` returns a `Uint8Array` of up to `length` bytes. |

| Option | Meaning |
|---|---|
| `strict` | `false` (default): tolerant reading, problems are counted in `info.reading_errors` and `info.reading_warnings` and what can be read is read. `true`: the first reading problem is an error. |
| `memoryBudget` | Bytes for the structures that grow with the file and with your edits (index, decoded instances, edit log). `0`: no limit. What exceeds it goes to the spill device given with `schemas.setSpill` (see [Large files](#large-files)). |
| `progress(stage, done, total, detail)` | Called while working; `total` is 0 when unknown. |

Progress stages you will see:

| Operation | Stages |
|---|---|
| Opening | `reading`; `decompressing` for an ifcZIP whose entry is compressed; `transcoding ifcXML` for ifcXML |
| `validate` | `checking instances`, `indexing references`, `evaluating rules`, `comparing UNIQUE values`, `evaluating global rules` |
| `save`, `writeTo`, `toBlob` | `writing` (instances written of the total) |
| `migrate` | `converting instances` (the detail names the step, e.g. `IFC4 -> IFC2X3`), `reading`, `opening the result`, and the validation stages with `validate: true` |

## In the browser

A `File` from an `<input type="file">` or a drop is read a slice at a time, synchronously, which browsers allow only in a dedicated Web Worker. So the page hands the file to a worker, and the worker does all the work and posts back progress and results:

```js
// page.js
const worker = new Worker(new URL("./ifc-worker.js", import.meta.url), { type: "module" });
input.addEventListener("change", () => worker.postMessage({ file: input.files[0] }));
worker.onmessage = ({ data }) => {
  if (data.progress) bar.value = data.progress;
  if (data.result) {
    const url = URL.createObjectURL(data.result); // a Blob: offer it as a download
    link.href = url;
    link.download = "model.ifcZIP";
  }
};
```

```js
// ifc-worker.js
import { load, openSpill, IFCZIP } from "./ifcforge.mjs";

const ifc = await load();
onmessage = async ({ data: { file } }) => {
  const id = ifc.detectSchema(file); // reads the first MiB of the File
  const entry = ifc.registry().find((e) => e.id === id);
  const schemas = ifc.schemas();
  schemas.addText(id, await (await fetch(`schemas/${entry.file}`)).text());
  const spill = await openSpill(); // an OPFS file: data beyond the budget goes there
  schemas.setSpill(spill);
  const model = ifc.open(file, schemas, {
    memoryBudget: 256 << 20,
    progress: (stage, done, total) => total && postMessage({ progress: done / total }),
  });
  for (const wall of model.instancesOf("IfcWall")) model.set(wall, "Name", "checked");
  postMessage({ result: model.toBlob(IFCZIP) });
  model.free();
  schemas.free();
  await spill.close();
};
```

- `ifc.open(file)` in the main thread throws "a File or Blob is read synchronously, in a worker": move the work to a worker, or read the file to bytes first (only for small files).
- `toBlob(format)` builds the output a piece at a time into a `Blob`, which browsers can keep on disk; for very large outputs, `writeTo` to a [`FileSystemSyncAccessHandle`](https://developer.mozilla.org/en-US/docs/Web/API/FileSystemSyncAccessHandle) in OPFS.
- `openSpill()` in a worker opens a file in the origin private file system (OPFS); it fails outside a dedicated worker, where you can keep everything in memory (`setSpill(null)`).
- Where the schema text comes from is up to you: your own server, IndexedDB, the user. The web application downloads it from the buildingSMART URL in the registry and checks `sha256` with `crypto.subtle.digest`.

## Model information and header

```js
const info = model.info;
console.log(info.schema, info.format, info.instances); // IFC4 STEP (ISO 10303-21) 127
for (const record of info.header) console.log(record.name, JSON.stringify(record.params));
const fileName = info.header.find((r) => r.name === "FILE_NAME");
console.log("author:", fileName.params[2], "application:", fileName.params[5]);
assert.equal(model.schema, "IFC4");
```

```
FILE_DESCRIPTION [["ViewDefinition [ReferenceView_V1.2]"],"2;1"]
FILE_NAME ["building_element_configuration_wall.ifc","2011-12-12T22:18:35",["Architect"],["Test Office"],"IFC Engine DLL version 1.03 beta","RDF - Test Application - 0.10","The authorising person"]
FILE_SCHEMA [["IFC4"]]
```

`model.info` is computed on each access:

| Property | Content |
|---|---|
| `schema` | The schema name (`IFC2X3`, `IFC4`, `IFC4X3_ADD2`...); also `model.schema`. |
| `format` | `STEP (ISO 10303-21)`, `ifcXML (ISO 10303-28)`, `ifcZIP holding ...`, or `new`. |
| `instances` | The number of instances; also `model.count`. |
| `header` | The header records: `[{name: "FILE_DESCRIPTION", params: [...]}, {name: "FILE_NAME", ...}, {name: "FILE_SCHEMA", ...}]`, the parameters as [values](#values). |
| `sections` | The DATA sections (several in STEP edition 3). |
| `reading_errors`, `reading_warnings`, `transcoding_errors` | Problems met while reading (tolerant mode). |
| `read_only`, `in_transaction` | The access state. |

`FILE_NAME` parameters are, in order: name, time stamp, authors (array), organizations (array), preprocessor version, originating system, authorization. Change the header with `setHeader` (see [The header](#the-header)).

## Finding instances

```js
console.log(model.count); // every instance
const ids = model.ids(); // numbers, in file order
assert.ok(model.contains(ids[0]) && !model.contains(999999));
const walls = model.instancesOf("IfcWall"); // IfcWall and its subtypes
const exact = model.instancesOf("IfcWall", false); // IfcWall only
const elements = model.instancesOf("IfcBuildingElement"); // any abstract supertype
const wall = walls[0];
console.log(model.entityName(wall)); // "IfcWall"
assert.ok(model.isKindOf(wall, "IfcProduct") && !model.isKindOf(wall, "IfcSpace"));

// A census of the model.
const census = new Map();
for (const id of ids) {
  const name = model.entityName(id);
  census.set(name, (census.get(name) ?? 0) + 1);
}
for (const [name, n] of [...census].sort((a, b) => b[1] - a[1]).slice(0, 5)) {
  console.log(String(n).padStart(6), name);
}
```

| Member | Returns |
|---|---|
| `count` | The number of instances. |
| `ids()` | Every id, in file order (new instances at the end). |
| `contains(id)` | Whether the instance exists. |
| `instancesOf(entity, subtypes = true)` | The ids of the instances of `entity`; with `false`, of that entity only. Any entity works, abstract ones included (`IfcElement`, `IfcProduct`, `IfcRoot`...). An unknown entity name throws. |
| `entityName(id)` | The entity of an instance (`IfcWall`); `A+B` for a complex instance. |
| `isKindOf(id, entity)` | Whether the instance is an `entity` or one of its subtypes. |

`instancesOf` reads only the index: it is fast on any file size.

## Reading attributes

```js
// Every explicit attribute at once.
const inst = model.instance(wall);
console.log(inst.id, inst.type);
for (const [name, value] of Object.entries(inst.attributes)) console.log(`  ${name} =`, JSON.stringify(value));

// One attribute: explicit, derived or inverse.
console.log(model.get(wall, "Name")); // "Wall for Test Example"
console.log(model.get(wall, "ObjectPlacement")); // { ref: 46 }
console.log(model.get(wall, "PredefinedType")); // null ($)
console.log(model.get(wall, "IsDefinedBy")); // inverse: [ { ref: 60 } ]
console.log(model.get(wall, "IfcRoot.Name")); // qualified by the declaring entity

// Values as they come back.
const placementOfWall = model.get(wall, "ObjectPlacement").ref;
const relative = model.get(placementOfWall, "RelativePlacement").ref;
const location = model.get(relative, "Location").ref;
console.log(model.get(location, "Coordinates")); // [ 0, 0, 0 ]
console.log(model.get(location, "Dim")); // 3: a derived attribute, evaluated

// Aggregates element by element.
const defines = model.get(wall, "IsDefinedBy")[0].ref;
console.log(model.aggregateLength(defines, "RelatedObjects"), model.aggregateGet(defines, "RelatedObjects", 0));

// Who references an instance.
console.log(model.usedIn(wall)); // every referencing instance
console.log(model.usedIn(wall, "IfcRelContainedInSpatialStructure.RelatedElements"));

// Unknown names are errors, not null.
assert.throws(() => model.get(wall, "Nmae"), (e) => e.kind === "value");
```

```
45 IfcWall
  GlobalId = "3ZYW59sxj8lei475l7EhLU"
  OwnerHistory = {"ref":2}
  Name = "Wall for Test Example"
  Description = "Description of Wall"
  ObjectType = null
  ObjectPlacement = {"ref":46}
  Representation = {"ref":48}
  Tag = null
  PredefinedType = null
```

- `instance(id)` gives `{id, type, attributes}` with every **explicit** attribute in schema order, inherited ones first.
- `get(id, name)` gives **any** attribute:
  - **explicit** attributes, as stored;
  - **derived** attributes (`DERIVE`: `IfcCartesianPoint.Dim`, `IfcSIUnit.Dimensions`...), evaluated with the EXPRESS functions of the schema;
  - **inverse** attributes (`INVERSE`: `IsDefinedBy`, `ContainedInStructure`, `IsDecomposedBy`, `HasOpenings`, `HasAssociations`, `IsTypedBy`...), found from the references of the whole file. This is how you navigate from an element to its relationships.
- `"ENTITY.Name"` names the attribute of a given supertype.
- An attribute name that the entity does not have throws (`kind === "value"`), never a silent `null`.
- `aggregateLength` (0 when unset) and `aggregateGet(id, name, index)` read one element of a list without building the whole list.
- `usedIn(id)` lists the instances that reference `id` through any attribute; `usedIn(id, "ENTITY.attribute")` only through that attribute (SDAI `USEDIN`).

## Values

| In the file | In JavaScript | Notes |
|---|---|---|
| `$` (unset) | `null` | |
| `*` (derived in a subtype) | `{derived: true}` | Read only. |
| `12` (INTEGER), `1.5` (REAL) | `12`, `1.5` | Both are numbers: a REAL `0.` reads as `0`. The declared type tells them apart. |
| `'text'` (STRING) | `"text"` | Decoded to Unicode. |
| `.ELEMENT.` (enumeration) | `{enum: "ELEMENT"}` | |
| `.T.`, `.F.`, `.U.` (BOOLEAN, LOGICAL) | `{enum: "T"}`, `{enum: "F"}`, `{enum: "U"}` | |
| `#12` (reference) | `{ref: 12}` | |
| `(1.,2.,3.)` (LIST, SET, BAG, ARRAY) | `[1, 2, 3]` | Nested arrays for lists of lists. |
| `IFCLABEL('a')` (a typed value in a SELECT) | `{type: "IFCLABEL", value: "a"}` | The type name comes back in upper case. |
| BINARY | `{binary: "1F", bits: 5}` | |

This function tells what any value is:

```js
function describe(v) {
  if (v === null) return "unset ($)";
  if (typeof v === "number") return `number ${v}`; // integers and reals alike
  if (typeof v === "string") return `string ${JSON.stringify(v)}`;
  if (Array.isArray(v)) return "list of " + v.map(describe).join(", ");
  if ("ref" in v) return `instance #${v.ref} (${model.entityName(v.ref)})`;
  if ("enum" in v) return `enumeration item ${v.enum}`; // also .T. .F. .U.
  if ("type" in v) return `${v.type} value ${describe(v.value)}`;
  if ("binary" in v) return `binary ${v.binary} (${v.bits} bits)`;
  if (v.derived) return "derived (*)";
  return JSON.stringify(v);
}
```

```
Reference -> IFCIDENTIFIER value string ""
AcousticRating -> IFCLABEL value string ""
FireRating -> IFCLABEL value string ""
```

When you only want the data, this helper turns BOOLEAN and LOGICAL items into `true`, `false` and `null`, other enumeration items into strings, and typed values into their content:

```js
function plain(v) {
  if (Array.isArray(v)) return v.map(plain);
  if (v && typeof v === "object") {
    if ("enum" in v) return { T: true, F: false, U: null }[v.enum] ?? v.enum;
    if ("type" in v) return plain(v.value);
  }
  return v;
}
```

When **setting** values, the declared type of the attribute fills in what is missing, so most values are given plainly (see [Changing a model](#changing-a-model)).

## Querying a model: recipes

IFC keeps most information in relationship instances (`IfcRel...`). The inverse attributes lead from an object to its relationships, and the relationship's attributes lead to the other side. This helper gives the ids in a reference or an array of references:

```js
const refs = (value) =>
  value == null ? [] : Array.isArray(value) ? value.filter((x) => x && "ref" in x).map((x) => x.ref) : "ref" in value ? [value.ref] : [];
```

### The spatial structure

Project, site, building, storeys and spaces are decomposed with `IfcRelAggregates` (`IsDecomposedBy` → `RelatedObjects`); elements are placed in a spatial element with `IfcRelContainedInSpatialStructure` (`ContainsElements` → `RelatedElements`).

```js
function tree(id, depth = 0) {
  console.log(`${"  ".repeat(depth)}#${id} ${model.entityName(id)} ${JSON.stringify(model.get(id, "Name"))}`);
  for (const rel of refs(model.get(id, "IsDecomposedBy"))) {
    for (const child of refs(model.get(rel, "RelatedObjects"))) tree(child, depth + 1);
  }
  if (model.isKindOf(id, "IfcSpatialStructureElement")) {
    for (const rel of refs(model.get(id, "ContainsElements"))) {
      for (const e of refs(model.get(rel, "RelatedElements"))) console.log(`${"  ".repeat(depth + 1)}#${e} ${model.entityName(e)}`);
    }
  }
}
for (const project of model.instancesOf("IfcProject")) tree(project);

// Where an element is: its storey (or other spatial element).
const container = (element) => {
  const [rel] = refs(model.get(element, "ContainedInStructure"));
  return rel === undefined ? null : model.get(rel, "RelatingStructure").ref;
};
```

```
#1 IfcProject "Default Project"
  #31 IfcSite "Default Site"
    #34 IfcBuilding "Default Building"
      #38 IfcBuildingStorey "Default Building Storey"
        #45 IfcWall
        #102 IfcWindow
```

In IFC4.3, `IfcSpatialStructureElement` also covers facilities (bridges, roads, railways) and their parts; the same code walks them.

### Property sets and quantities

Properties are attached with `IfcRelDefinesByProperties` (`IsDefinedBy` → `RelatingPropertyDefinition`), which points to an `IfcPropertySet` (`HasProperties`) or an `IfcElementQuantity` (`Quantities`).

```js
function propertySets(obj) {
  const result = {};
  for (const rel of refs(model.get(obj, "IsDefinedBy"))) {
    if (!model.isKindOf(rel, "IfcRelDefinesByProperties")) continue;
    // A reference, or (IFC4 and later) a typed set of references.
    const definition = model.get(rel, "RelatingPropertyDefinition");
    for (const pset of refs(definition?.type ? definition.value : definition)) {
      const values = {};
      if (model.isKindOf(pset, "IfcPropertySet")) {
        for (const p of refs(model.get(pset, "HasProperties"))) {
          if (model.isKindOf(p, "IfcPropertySingleValue")) values[model.get(p, "Name")] = plain(model.get(p, "NominalValue"));
        }
      } else if (model.isKindOf(pset, "IfcElementQuantity")) {
        for (const q of refs(model.get(pset, "Quantities"))) {
          const a = model.instance(q).attributes;
          values[a.Name] = Object.entries(a).find(([k]) => k.endsWith("Value"))[1];
        }
      }
      result[model.get(pset, "Name")] = values;
    }
  }
  return result;
}
for (const [name, values] of Object.entries(propertySets(wall))) console.log(name, values);
```

```
Pset_WallCommon {
  Reference: '', AcousticRating: '', FireRating: '', Combustible: false, SurfaceSpreadOfFlame: '',
  ThermalTransmittance: 0.24, IsExternal: true, ExtendToStructure: false, LoadBearing: false, Compartmentation: false
}
```

`RelatingPropertyDefinition` is a reference in most files; in IFC4 and later it may be a set of property sets (`IfcPropertySetDefinitionSet`, read as `{type: "IFCPROPERTYSETDEFINITIONSET", value: [refs]}`), which the code above handles. Other property kinds (`IfcPropertyEnumeratedValue.EnumerationValues`, `IfcPropertyBoundedValue.UpperBoundValue`/`LowerBoundValue`, `IfcPropertyListValue.ListValues`, `IfcPropertyTableValue`, `IfcComplexProperty.HasProperties`) are read by their attributes. Type objects carry property sets in `HasPropertySets`.

### Types, materials, openings, placements

```js
for (const rel of refs(model.get(wall, "IsTypedBy"))) console.log("type:", model.get(model.get(rel, "RelatingType").ref, "Name"));
for (const rel of refs(model.get(wall, "HasAssociations"))) {
  if (model.isKindOf(rel, "IfcRelAssociatesMaterial")) console.log("material:", model.entityName(model.get(rel, "RelatingMaterial").ref));
}
for (const rel of refs(model.get(wall, "HasOpenings"))) {
  const opening = model.get(rel, "RelatedOpeningElement").ref;
  for (const fill of refs(model.get(opening, "HasFillings"))) {
    const filler = model.get(fill, "RelatedBuildingElement").ref;
    console.log("opening filled by", model.entityName(filler), model.get(filler, "Name"));
  }
}

// The absolute position of a placement (translations only).
function origin(placement) {
  let [x, y, z] = [0, 0, 0];
  while (placement != null) {
    const rel = model.get(placement, "RelativePlacement").ref;
    const p = model.get(model.get(rel, "Location").ref, "Coordinates");
    [x, y, z] = [x + p[0], y + p[1], z + (p[2] ?? 0)];
    placement = model.get(placement, "PlacementRelTo")?.ref ?? null;
  }
  return [x, y, z];
}
console.log("wall origin:", origin(model.get(wall, "ObjectPlacement").ref));
```

- **Type**: `IsTypedBy` (IFC4 and later) → `IfcRelDefinesByType.RelatingType`; in IFC2x3 the `IfcRelDefinesByType` is among `IsDefinedBy`.
- **Material**: `HasAssociations` → `IfcRelAssociatesMaterial.RelatingMaterial`: an `IfcMaterial`, a layer set usage, a profile set, a constituent set or a list; follow their attributes. Classifications are `IfcRelAssociatesClassification` in the same list.
- **Openings**: `HasOpenings` → `IfcRelVoidsElement.RelatedOpeningElement` → `HasFillings` → `IfcRelFillsElement.RelatedBuildingElement`.
- **Placement**: a chain of `IfcLocalPlacement`; a full transformation also uses `Axis` and `RefDirection`.
- **Shape**: `Representation` → `IfcProductDefinitionShape.Representations` → `IfcShapeRepresentation` (`RepresentationIdentifier`, `RepresentationType`, `Items`). ifcforge reads every geometric entity as data; it does not compute meshes.

### Finding instances by value

```js
const byGuid = new Map(model.instancesOf("IfcRoot").map((i) => [model.get(i, "GlobalId"), i]));
assert.equal(byGuid.get(model.get(wall, "GlobalId")), wall);
const named = model.instancesOf("IfcProduct").filter((i) => (model.get(i, "Name") ?? "").includes("Wall"));
const external = model.instancesOf("IfcElement").filter((i) => propertySets(i).Pset_WallCommon?.IsExternal === true);
```

There is no query language: combine `instancesOf` with `get` and array methods. Build a `Map` once when you look up many values. `instancesOf` is answered from the index; each `get` decodes one instance (cached), and inverse attributes use a reverse index built once.

## The schema as data

```js
for (const a of model.attributes("IfcWall")) {
  console.log(a.index, a.name, a.kind, a.type, a.optional ? "OPTIONAL" : "");
}
const wallInfo = model.entityInfo("IfcWall");
console.log(wallInfo.supertypes, wallInfo.subtypes, wallInfo.abstract, wallInfo.where_rules);
console.log(model.typeInfo("IfcWallTypeEnum").items);
console.log(model.typeInfo("IfcValue")); // select: members
console.log(model.typeInfo("IfcLabel")); // defined: underlying STRING(255)
const schemaInfo = model.schemaInfo();
console.log(schemaInfo.name, schemaInfo.entities.length, "entities", schemaInfo.types.length, "types");
for (const rule of schemaInfo.global_rules) console.log("rule", rule.name, "on", rule.entities);
```

```
0 GlobalId explicit IfcGloballyUniqueId
1 OwnerHistory explicit IfcOwnerHistory OPTIONAL
...
null ContainedInStructure inverse SET [0:1] OF IfcRelContainedInSpatialStructure FOR RelatedElements OPTIONAL
[ 'IfcBuildingElement' ] [ 'IfcWallElementedCase', 'IfcWallStandardCase' ] false [ 'CorrectPredefinedType', 'CorrectTypeAssigned' ]
[ 'MOVABLE', 'PARAPET', 'PARTITIONING', 'PLUMBINGWALL', 'SHEAR', 'SOLIDWALL', 'STANDARD', 'POLYGONAL', 'ELEMENTEDWALL', 'USERDEFINED', 'NOTDEFINED' ]
IFC4 776 entities 397 types
rule IfcRepresentationContextSameWCS on [ 'IfcGeometricRepresentationContext' ]
rule IfcSingleProjectInstance on [ 'IfcProject' ]
```

| Member | Returns |
|---|---|
| `attributes(entity)` | Every attribute, inherited ones included: `name`, `entity` (where declared), `kind` (`explicit`, `derived`, `inverse`), `index` (position in the STEP record, `null` for derived and inverse), `type`, `optional`. |
| `entityInfo(entity)` | `name`, `abstract`, `supertypes`, `subtypes`, `attributes`, `where_rules`, `unique_rules` (`label`, `attributes`). |
| `typeInfo(name)` | `kind`: `defined` with `underlying`, `enumeration` with `items`, `select` with `members`; and `where_rules`. |
| `schemaInfo()` | `name`, `entities`, `types`, `global_rules` (`name`, `entities`, `where_rules`). |

## Changing a model

Every change is checked against the schema when you make it: types, enumeration items, SELECT members, the entity of referenced instances. Rules that involve several instances are checked by [validation](#validating), so that a model can be built step by step. Changes are an overlay on the file that was read: unchanged instances are written back byte for byte.

### Setting attributes

```js
model.set(wall, "Name", "Wall W-01"); // IfcLabel: a string
model.set(wall, "Description", null); // null unsets ($)
model.unset(wall, "Tag");
model.set(wall, "PredefinedType", "SOLIDWALL"); // an enumeration: a string...
model.set(wall, "PredefinedType", enumItem("SOLIDWALL")); // ...or { enum: ... }
assert.deepEqual(model.get(wall, "PredefinedType"), { enum: "SOLIDWALL" });
```

| Declared type | Give | Example |
|---|---|---|
| STRING and its defined types (`IfcLabel`, `IfcText`, `IfcIdentifier`, `IfcGloballyUniqueId`...) | a string | `"Wall W-01"` |
| INTEGER, REAL, NUMBER and their defined types | a number | `3000` |
| BOOLEAN, LOGICAL | `true`, `false`; or `enumItem("U")` | `true` |
| an enumeration | the item as a string, or `enumItem(item)` | `"SOLIDWALL"` |
| an entity, or a SELECT of entities | `ref(id)` | `ref(46)` |
| a SELECT with defined types (`IfcValue`...) | `typed(type, value)` | `typed("IfcLabel", "REI 60")` |
| LIST, SET, BAG, ARRAY | an array | `[ref(1), ref(2)]`, `[0, 0, 1]` |
| BINARY | `{binary: "1F", bits: 5}` | |
| anything optional | `null` to unset | |

`ref`, `enumItem` and `typed` build `{ref: id}`, `{enum: item}` and `{type, value}` (`enum` is a reserved word in JavaScript, hence `enumItem`). A number given for a REAL attribute is written as a REAL (`3000.`) even when it is an integer in JavaScript.

What is refused, with the message you get:

```js
for (const [attribute, value] of [
  ["Name", 12], // not a string
  ["PredefinedType", "ROUND"], // not an item of IfcWallTypeEnum
  ["GlobalId", "short"], // IfcGloballyUniqueId is 22 characters
  ["ObjectPlacement", ref(wall)], // an IfcWall is not an IfcObjectPlacement
  ["IsDefinedBy", []], // inverse attributes follow the relationships
]) {
  try {
    model.set(wall, attribute, value);
  } catch (e) {
    console.log("refused:", e.message);
  }
}
```

```
refused: value: Name: expected a STRING, found an integer
refused: value: PredefinedType: '.ROUND.' is not an item of IfcWallTypeEnum
refused: value: GlobalId: string of 5 characters, width 22
refused: value: ObjectPlacement: #45 is IfcWall, not IfcObjectPlacement
refused: value: IsDefinedBy is not an explicit attribute of IfcWall
```

Derived and inverse attributes cannot be set: an inverse attribute changes when you change the relationship that points to the object.

### Creating instances

```js
const point = model.create("IfcCartesianPoint", { Coordinates: [1000, 0, 0] });
const axis = model.create("IfcAxis2Placement3D", { Location: ref(point) });
const placement = model.create("IfcLocalPlacement", {
  PlacementRelTo: model.get(wall, "ObjectPlacement"),
  RelativePlacement: ref(axis),
});
const owner = model.get(wall, "OwnerHistory");
const column = model.create("IfcColumn", {
  GlobalId: newGuid(),
  OwnerHistory: owner,
  Name: "C-01",
  ObjectPlacement: ref(placement),
  PredefinedType: "COLUMN",
});
const beam = model.create("IfcBeam", { GlobalId: newGuid(), Name: "B-01" });
```

`create(entity, attributes)` returns the new id; attributes you leave out are unset. Abstract entities cannot be instantiated. A value read with `get` can be passed back as it is.

Objects derived from `IfcRoot` need a `GlobalId`: 128 bits in IFC's base 64 alphabet, 22 characters:

```js
import { randomBytes } from "node:crypto";

function newGuid() {
  const chars = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_$";
  let n = BigInt("0x" + randomBytes(16).toString("hex")); // crypto.getRandomValues in browsers
  const out = [];
  for (let i = 0; i < 22; i++) {
    out.push(chars[Number(n & 63n)]);
    n >>= 6n;
  }
  return out.reverse().join("");
}
```

In a browser, the 16 random bytes come from `crypto.getRandomValues(new Uint8Array(16))`.

### Adding a property set

```js
const height = model.create("IfcPropertySingleValue", { Name: "Height", NominalValue: typed("IfcPositiveLengthMeasure", 3000) });
const fire = model.create("IfcPropertySingleValue", { Name: "FireRating", NominalValue: typed("IfcLabel", "REI 60") });
const loadBearing = model.create("IfcPropertySingleValue", { Name: "LoadBearing", NominalValue: typed("IfcBoolean", true) });
const pset = model.create("IfcPropertySet", {
  GlobalId: newGuid(),
  OwnerHistory: owner,
  Name: "Pset_ColumnCommon",
  HasProperties: [ref(height), ref(fire), ref(loadBearing)],
});
model.create("IfcRelDefinesByProperties", {
  GlobalId: newGuid(),
  OwnerHistory: owner,
  RelatedObjects: [ref(column)],
  RelatingPropertyDefinition: ref(pset),
});
console.log(propertySets(column)); // { Pset_ColumnCommon: { Height: 3000, FireRating: 'REI 60', LoadBearing: true } }
```

`NominalValue` is an `IfcValue`, a SELECT of many defined types: `typed` says which one. To change one property later, `set` its `NominalValue`; to add one, create it and `aggregateAdd` it to `HasProperties`.

### Lists, sets and arrays

```js
const [contained] = refs(model.get(wall, "ContainedInStructure"));
model.aggregateAdd(contained, "RelatedElements", ref(column));
model.aggregateAdd(contained, "RelatedElements", ref(beam));
model.aggregateInsert(pset, "HasProperties", 0, ref(fire)); // before index 0
model.aggregateRemove(pset, "HasProperties", 0);
model.aggregateSet(point, "Coordinates", 1, 250); // replace one element
assert.deepEqual(model.get(point, "Coordinates"), [1000, 250, 0]);
```

Each element is checked against the element type; size bounds are left to validation, so an aggregate can be built one element at a time. Indices start at 0. To replace a whole list, `set` it.

### Deleting

```js
model.delete(beam);
assert.ok(!refs(model.get(contained, "RelatedElements")).includes(beam));
```

`delete(id)` removes the instance and every reference to it (SDAI): attributes that referenced it become unset and aggregates lose the element. Delete what only the deleted object used (its placement, shape, property sets) yourself if you want it gone; validation tells you what a deletion left incomplete.

### Transactions and read-only access

```js
const before = model.count;
model.begin();
model.create("IfcCartesianPoint", { Coordinates: [0, 0] });
model.commit();
assert.equal(model.count, before + 1);
model.begin();
try {
  model.set(column, "Name", "temporary");
  throw new Error("cancel");
} catch {
  model.rollback();
}
assert.equal(model.get(column, "Name"), "C-01");

model.readOnly = true;
assert.throws(() => model.set(wall, "Name", "x")); // value: the model is open for reading only
model.readOnly = false;
```

Without a transaction each change is final. Between `begin()` and `commit()`, `rollback()` undoes every change, creations and deletions included. `readOnly = true` refuses every change.

### The header

```js
const header = model.info.header;
for (const record of header) {
  if (record.name === "FILE_NAME") {
    record.params[2] = ["Jane Designer"]; // author
    record.params[3] = ["Example Office"]; // organization
  }
}
model.setHeader(header);
```

`setHeader` replaces every header record; `FILE_SCHEMA` must stay the schema of the model.

## Creating a model from nothing

`ifc.create(schemas, schema)` starts an empty model of any registered schema (its schema text must have been added). This builds a valid IFC4.3 project with units, a geometric context, site, building, storey and three walls:

```js
const m = ifc.create(schemas, "IFC4X3_ADD2");
const pt = (...xyz) => ref(m.create("IfcCartesianPoint", { Coordinates: xyz }));
const dir = (...xyz) => ref(m.create("IfcDirection", { DirectionRatios: xyz }));
const place = (relativeTo = null, x = 0) =>
  m.create("IfcLocalPlacement", {
    ...(relativeTo ? { PlacementRelTo: ref(relativeTo) } : {}),
    RelativePlacement: ref(m.create("IfcAxis2Placement3D", { Location: pt(x, 0, 0) })),
  });
const org = m.create("IfcOrganization", { Name: "Example Office" });
const ownerHistory = ref(
  m.create("IfcOwnerHistory", {
    OwningUser: ref(m.create("IfcPersonAndOrganization", { ThePerson: ref(m.create("IfcPerson", { FamilyName: "Designer" })), TheOrganization: ref(org) })),
    OwningApplication: ref(
      m.create("IfcApplication", { ApplicationDeveloper: ref(org), Version: "1.0", ApplicationFullName: "ifcforge tour", ApplicationIdentifier: "tour" }),
    ),
    CreationDate: 1765324800, // seconds since 1970 (IfcTimeStamp)
  }),
);
const rooted = (name, more) => ({ GlobalId: newGuid(), OwnerHistory: ownerHistory, Name: name, ...more });
const units = [
  ["LENGTHUNIT", "MILLI", "METRE"],
  ["AREAUNIT", null, "SQUARE_METRE"],
  ["VOLUMEUNIT", null, "CUBIC_METRE"],
  ["PLANEANGLEUNIT", null, "RADIAN"],
].map(([UnitType, Prefix, Name]) => ref(m.create("IfcSIUnit", { UnitType, Prefix, Name })));
const context = m.create("IfcGeometricRepresentationContext", {
  ContextType: "Model",
  CoordinateSpaceDimension: 3,
  Precision: 1e-5,
  // Axis and RefDirection go together.
  WorldCoordinateSystem: ref(m.create("IfcAxis2Placement3D", { Location: pt(0, 0, 0), Axis: dir(0, 0, 1), RefDirection: dir(1, 0, 0) })),
});
const project = m.create(
  "IfcProject",
  rooted("Tour project", { RepresentationContexts: [ref(context)], UnitsInContext: ref(m.create("IfcUnitAssignment", { Units: units })) }),
);
const sitePlace = place();
const site = m.create("IfcSite", rooted("Site", { ObjectPlacement: ref(sitePlace), CompositionType: "ELEMENT" }));
const buildingPlace = place(sitePlace);
const building = m.create("IfcBuilding", rooted("Building", { ObjectPlacement: ref(buildingPlace), CompositionType: "ELEMENT" }));
const storeyPlace = place(buildingPlace);
const storey = m.create("IfcBuildingStorey", rooted("Ground floor", { ObjectPlacement: ref(storeyPlace), CompositionType: "ELEMENT", Elevation: 0 }));
for (const [parent, child] of [[project, site], [site, building], [building, storey]]) {
  m.create("IfcRelAggregates", rooted(null, { RelatingObject: ref(parent), RelatedObjects: [ref(child)] }));
}
const newWalls = [0, 1, 2].map((i) =>
  ref(m.create("IfcWall", rooted(`W-0${i + 1}`, { ObjectPlacement: ref(place(storeyPlace, 5000 * i)), PredefinedType: "STANDARD" }))),
);
m.create("IfcRelContainedInSpatialStructure", rooted(null, { RelatedElements: newWalls, RelatingStructure: ref(storey) }));
assert.equal(m.validate().valid, true);
m.save(path.join(OUT, "tour-new.ifc"));
m.free();
```

The new model gets a header with the current time stamp and `ifcforge <version>` as the originating system. Validation names any rule a new model still breaks, with the instance: for example `IfcAxis2Placement3D.AxisAndRefDirProvision` when only one of `Axis` and `RefDirection` is given, or `IfcOwnerHistory.CorrectChangeAction` when a `ChangeAction` comes without a `LastModifiedDate`.

## Authoring: one call per building block

`model.author` creates the project structure, extruded solids, meshes, elements with placement, shape and containment, openings, colours, property sets and georeferencing in one call each. Lengths are in metres, and the same calls work on IFC2X3, IFC4 and IFC4.3. Every operation is described in [authoring](authoring.md).

```js
const model = ifc.create(schemas, "IFC4X3_ADD2");
const a = model.author;
const { storeys } = a.project({ name: "House", unit: "mm" });
const body = a.extrusion({ profile: { rectangle: [5, 0.3] }, depth: 3 });
const wall = a.element({ entity: "IfcWall", items: [body.item], predefinedType: "SOLIDWALL" });
const hole = a.extrusion({ profile: { rectangle: [1, 0.5] }, depth: 2 });
a.opening({ host: wall.element, items: [hole.item], placement: { location: [0, 0, 0.9] } });
a.georeference({ crs: 25832, latitude: 45.0703, longitude: 7.6869 });

const mesh = model.mesh(wall.element, { coordinates: "project" }); // one triangle mesh, metres
const cut = ifc.meshBoolean(mesh, otherMesh, "difference");        // also "union", "intersection"
console.log(ifc.crs.toMap("EPSG:25832", 45.0703, 7.6869), ifc.crs.find(45.0703, 7.6869).utm);
```

## Validating

```js
let report = model.validate(); // instances against the schema, and every rule
console.log("valid:", report.valid, report.instances.checked, "instances,", report.rules.evaluations, "rule evaluations");
model.validate({ rules: false }); // types, bounds, references only

model.set(column, "GlobalId", null); // mandatory attribute unset
const bad = model.create("IfcDirection", { DirectionRatios: [0, 0, 0] }); // a WHERE rule fails
report = model.validate({ maxItems: 20, progress: () => {} });
for (const d of report.instances.diagnostics) console.log(d.severity, `#${d.instance}`, d.message);
for (const f of report.rules.failures) console.log(f.kind, f.rule, f.message);
assert.equal(model.validateInstance(bad).rules.violations, 1); // one instance alone
```

```
valid: true 137 instances, 546 rule evaluations
error #139 IFCCOLUMN.GlobalId: '$' for an attribute that is not OPTIONAL
WHERE rules MagnitudeGreaterZero #147: IfcDirection.MagnitudeGreaterZero is violated
```

`validate({rules = true, maxItems = 1000, progress})` checks the model as it is now, edits included:

- **instances against the schema**: every attribute's type, enumeration items, SELECT members, aggregate sizes and uniqueness, references to existing instances of the right entity, mandatory attributes;
- **rules** (when `rules` is true): every WHERE rule of entities and types, UNIQUE rules, inverse cardinalities, derived attributes and bounds that depend on values, and every global rule, with the schema's own EXPRESS functions.

| Property | Content |
|---|---|
| `valid` | `true` when there is no error and no rule is violated. |
| `instances` | `checked`, `errors`, `warnings`, `unknown_types`, `diagnostics`: `[{severity, instance, message}]`. |
| `rules` | `instances`, `evaluations`, `violations`, `unknown`, `errors`, `not_evaluated`, `failures`: `[{kind, rule, declared_in, instance, attribute, outcome, detail, message}]`; `null` without rules. |

`maxItems` limits the diagnostics and failures listed (the counts are complete). `validateInstance(id)` checks one instance alone (UNIQUE and global rules need the whole model).

## Writing

```js
// To a file (Node): the format is given, STEP by default.
model.save(path.join(OUT, "tour.ifc"));
model.save(path.join(OUT, "tour.ifcXML"), IFCXML);
model.save(path.join(OUT, "tour.ifcZIP"), IFCZIP, { progress: () => {} });

// In memory, any format (prefer writeTo or toBlob for large models).
const step = model.toBytes(); // STEP
const xml = model.toBytes(IFCXML);
const zipped = model.toBytes(IFCZIP);
const zippedXml = model.toBytes(IFCZIP_XML); // ifcZIP holding ifcXML
const blob = model.toBlob(IFCZIP); // a Blob, built a piece at a time

// Streamed, a piece at a time, to any sink.
const fd = openSync(path.join(OUT, "tour-streamed.ifcZIP"), "w");
model.writeTo(IFCZIP, (chunk) => writeSync(fd, chunk));
closeSync(fd);
const pieces = [];
model.writeTo(STEP, (chunk) => pieces.push(chunk)); // each chunk is a Uint8Array of its own
```

| Format | Constant | What is written |
|---|---|---|
| STEP (ISO 10303-21) | `STEP` | Unchanged instances byte for byte, changed ones encoded; the header. |
| ifcXML (ISO 10303-28) | `IFCXML` | The encoding of the schema, the official namespace. |
| ifcZIP holding STEP | `IFCZIP` | One DEFLATE-compressed entry. |
| ifcZIP holding ifcXML | `IFCZIP_XML` | |
| IFC5 (IFCX, alpha) | `IFCX` | The objects, their data and meshes as [IFCX](ifcx.md); migrate the model to IFC4.3 first. Opening IFCX gives an IFC4.3 model. |

- `save(path, format = STEP, {progress})` writes a file in Node, streamed. **The format is not taken from the extension**: pass it.
- `writeTo(format, sink, {progress})` calls `sink(chunk)` with each piece, synchronously: a file descriptor, an array, a `FileSystemSyncAccessHandle`. Nothing is held whole in memory.
- `toBlob(format, {progress})` builds a `Blob` from the pieces: the way to offer a download in a browser.
- `toBytes(format)` holds the whole output in the module's memory and in yours: fine for small models.

ifcXML numbers instances in document order: reading an ifcXML file back gives ids `1, 2, 3...`, every reference kept. See [coverage](coverage.md) for every format detail.

## Geometry

```javascript
const scene = ifc.open("house.ifc", schemas);
const where = scene.location();
const g = where.georeference;
console.log(where.units.lengthName, where.coordinates, g.crs.name);
console.log(g.eastings.toFixed(3), g.northings.toFixed(3), g.rotation.toFixed(6), g.scale);

const shapes = scene.geometry();
const triangles = shapes.reduce((n, s) => n + s.pieces.reduce((k, p) => k + p.indices.length / 3, 0), 0);
console.log(shapes.length, "products,", triangles, "triangles");

const [wall] = scene.geometry(scene.instancesOf("IfcWall").slice(0, 1));
const m = wall.placement; // 16 numbers by column: product -> map coordinates
const [x, y, z] = wall.pieces[0].positions;
console.log(scene.entityName(wall.product), wall.pieces[0].color);
console.log([
  m[0] * x + m[4] * y + m[8] * z + m[12],
  m[1] * x + m[5] * y + m[9] * z + m[13],
  m[2] * x + m[6] * y + m[10] * z + m[14],
].map((v) => +v.toFixed(3)));

// A product at a time, as it is meshed: for viewers and large models.
const sizes = [];
scene.streamGeometry((s) => sizes.push(s.pieces.reduce((n, p) => n + p.indices.length / 3, 0)));
console.log(sizes.length, "products streamed,", sizes.reduce((a, b) => a + b, 0), "triangles");

const fd = openSync(path.join(OUT, "scene.glb"), "w");
scene.writeGeometryTo(GEOMETRY_GLB, (chunk) => writeSync(fd, chunk));
closeSync(fd);
const obj = scene.geometryBytes(GEOMETRY_OBJ, { coordinates: "project", tolerance: 0.005 });
assert.equal(obj[0], "#".charCodeAt(0));
const local = scene.geometry(null, { coordinates: "project", openings: false });
assert.equal(local.length, shapes.length);
scene.free();
```

```
MILLIMETRE map EPSG:32760
729013.349 9063992.685 1.047198 0.001
17 products, 1106 triangles
IfcWall [ 1, 1, 1, 1 ]
[ 729012.792, 9064001.32, 4.476 ]
11 products streamed, 1106 triangles
```

`location(options)` gives the units, `coordinates` (`"map"` when the results are in map coordinates), `georeference` (`method`, `crs` with `name`, `geodeticDatum`, `verticalDatum`, `mapProjection`, `mapZone`, `wkt`...; `eastings`, `northings`, `orthogonalHeight`, `rotation` in radians, `scale`, `toMap`, `notes`), `site` and `trueNorth`.

`geometry(ids, options)` meshes the products given (every product when `ids` is `null`): each shape has `product`, `placement` (16 numbers by column, from the product's coordinates to the output ones, ready for a WebGL or three.js matrix), `pieces` (`item`, `color` as [r, g, b, a] or `null`, `texture` or `null`, `positions` [x, y, z, ...] in metres, `uv` [s, t, ...] when textured, `indices` [i, j, k, ...]), `lines`, `texts` and `lights` (see [drawings](geometry.md#drawings)) and `errors`. Every product is listed, those with neither a body nor a drawing with `placement` `null` and no pieces (17 here, 11 with a body). Ask in batches to bound memory, or use `streamGeometry(onShape, options)`, which calls `onShape` with each product that has a body or a drawing as it is meshed, one engine for the whole model and one product in memory at a time, with `placement` a `Float64Array`, `positions` a `Float32Array`, `uv` a `Float32Array` or `null` (with `repeat`, [s, t], when textured) and `indices` a `Uint32Array`, ready for WebGL (`geometryParser` reads the same binary stream from any source). `texture(id, options)` gives a texture's image (PNG or JPEG bytes, ready for `createImageBitmap`; image files are not read in the browser). `geometryBytes(format, options)` and `writeGeometryTo(format, sink, options)` give every product as GLB (`GEOMETRY_GLB`, for any glTF viewer) or OBJ (`GEOMETRY_OBJ`); `options.progress` counts products.

Options: `coordinates` (`"map"` or `"project"`), `tolerance` (metres, default 0.001), `angle` (radians, default 0.2), `openings` (default `true`), `spaces` (default `false`), `drawings` (lines, texts and lights; default `true`). What is read, and how map coordinates are computed, is in [geometry](geometry.md).

## Migrating to another IFC version

```js
const migration = model.migrate("IFC2X3", { validate: true });
report = migration.report;
console.log(report.source_schema, "->", report.target_schema, report.verdict);
for (const s of report.steps) console.log(s.from, "->", s.to, s.instances_written, "written");
for (const c of report.changes.filter((c) => c.loss)) console.log(c.kind, c.entity, c.attribute ?? "", c.count, c.examples);
console.log("valid after migration:", report.validation.valid);
writeFileSync(path.join(OUT, "tour-2x3.migration.html"), migration.html);
migration.model.save(path.join(OUT, "tour-2x3.ifc"));
migration.model.free();

const newer = model.migrate("IFC4X3", { memoryBudget: 64 << 20 });
assert.equal(newer.model.schema, "IFC4X3_ADD2");
newer.model.free();

for (const c of ifc.migrationPreview(schemas, "IFC4", "IFC2X3").slice(0, 5)) {
  console.log(c.kind, c.entity, c.attribute ?? "", c.loss ? "LOSS" : "");
}
```

```
IFC4 -> IFC2X3 lossy
IFC4 -> IFC2X3 132 written
entity_dropped IfcRelDeclares  2 [ 109, 111 ]
entity_dropped IfcProjectLibrary  1 [ 110 ]
attribute_dropped IfcColumn PredefinedType 1 [ 139 ]
attribute_dropped IfcWall PredefinedType 1 [ 45 ]
transformed IfcMaterialConstituentSet  1 [ 96 ]
valid after migration: true
```

`migrate(target, {tables = true, memoryBudget = 0, validate = false, progress})` returns `{model, report, html}`; the original model is unchanged, and the new model must be freed too. `target` is `"IFC2X2"`, `"IFC2X3"`, `"IFC4"`, `"IFC4X3"`, `"IFC4X4"`, a registry id or a `FILE_SCHEMA` name; the schema texts along the way must have been added. The report: `source_schema`, `target_schema`, `verdict` (`unchanged`, `lossless`, `lossy`), `losses`, `invalidating`, `steps` (`instances_read`, `instances_written`, `instances_created`, `instances_dropped`), `changes` (`kind`, `loss`, `entity`, `attribute`, `from`, `to`, `count`, `examples`, `step`, `explanation`) and `validation`; `html` is a self-contained page to show or save. `ifc.migrationPreview(schemas, source, target)` lists the changes from the schemas alone. See [the model runtime](model.md#migrating-between-schema-versions).

## Federating models

```javascript
const { model, report } = ifc.federate([arch, structure, mep], {
  spatial: "name",          // "separate", "globalid" (default) or "name"
  elements: "globalid",     // "keep", "globalid" (default), "position" or "shape"
  tolerance: 0.01,          // metres, for "name" elevations and "position"
  names: ["arch.ifc", "structure.ifc", "mep.ifc"],
});
console.log(report.files.map((f) => `${f.name}: ${f.elementsMerged} elements merged`));
model.free();
```

`ifc.federate(models, options)` merges models of one project into a new model, the first being the base, and returns `{model, report}`; the models given are unchanged and may be freed. The schemas of every model, and those of the generations in between, must be in their `Schemas`. Progress reports `matching`, `matching elements` and `merging data` per model. See [federation](federation.md) for what is merged and the keys of the report. The [viewer](web.md#federate-several-models) uses it.

## Large files

```js
const spill = await openSpill(); // a temporary file in Node, an OPFS file in a browser worker
schemas.setSpill(spill);
const m = ifc.open(SCENE, schemas, { memoryBudget: 1 << 20 }); // read a slice at a time
for (const w of m.instancesOf("IfcWall")) m.set(w, "Name", "renamed");
const out = openSync(path.join(OUT, "tour-large.ifcZIP"), "w");
m.writeTo(IFCZIP, (chunk) => writeSync(out, chunk));
closeSync(out);
m.free();
schemas.setSpill(null);
await spill.close();
```

- Open big files from a path (Node) or a `File`/`Blob` (worker), never from bytes: the file is read a slice at a time and never copied into the module's memory.
- `memoryBudget` caps the memory of the index, the decoded instances and the edits; beyond it, data goes to the spill device given with `schemas.setSpill`, for the models opened or created afterwards. Without a device, everything stays in memory.
- `openSpill(name)` gives a device: a temporary file in Node, an OPFS file in a browser worker; `close()` removes it. Your own device is `{write(offset, bytes), read(offset, bytes)}`, both synchronous, `read` filling the whole `Uint8Array` it is given.
- Write with `writeTo`, `toBlob` or `save`, which stream; avoid `toBytes`.
- A wasm32 module can never use more than 4 GiB, and its memory never shrinks: for large files always set a budget (the [web application](web.md) suggests 512 MiB). The memory figures measured on large files are in [the model runtime](model.md#measurements).

## Errors

Every failure of the library throws `IfcError`:

| `code` | `kind` | When |
|---|---|---|
| 1 | `io` | A file cannot be opened, read or written. |
| 2 | `read` | The content cannot be read (not STEP, ifcXML or ifcZIP; in strict mode, any reading problem). |
| 3 | `schema` | The schema is unknown or its text was not added; an entity or type name the schema does not have. |
| 4 | `not found` | No instance with that id. |
| 5 | `decode` | An instance of the file cannot be decoded. |
| 6 | `value` | A value does not fit; an attribute the entity does not have; a change to a read-only model; a transaction misuse. |
| 7 | `evaluation` | A derived or inverse attribute cannot be evaluated. |
| 8 | `argument` | A wrong argument. |
| 9 | `internal` | A bug of ifcforge: please report it. |

Misuse of the binding itself (a `File` opened outside a worker, a path in a browser, an unknown source) throws a plain `Error` or `TypeError`. The library never crashes on bad input.

## Reference

Module exports:

| Name | Description |
|---|---|
| `load(source?)` | Loads the WebAssembly module; returns `ifc`. |
| `openSpill(name?)` | A spill device (temporary file in Node, OPFS in a worker). |
| `ref(id)`, `enumItem(item)`, `typed(type, value)` | Value builders. |
| `STEP`, `IFCXML`, `IFCZIP`, `IFCZIP_XML`, `IFCX` | Output formats. |
| `IfcError` | The error (`code`, `kind`). |

`ifc`: `version`, `registry()`, `detectSchema(source)`, `schemas()`, `open(source, schemas, {strict, memoryBudget, progress})`, `create(schemas, schema, {memoryBudget})`, `migrationPreview(schemas, source, target, {tables})`, `meshBoolean(a, b, op = "difference")`, `crs` (`info(crs)`, `find(latitude, longitude, {allUnits, limit})`, `toLatLon(crs, easting, northing)`, `toMap(crs, latitude, longitude)`, `mapConversion(crs, latitude, longitude, {height, trueNorth, unit})`).

`Schemas`: `addText(id, express)`, `setSpill(device)`, `free()`.

`Model`:

| Member | Description |
|---|---|
| `info`, `schema`, `setHeader(records)` | Information and header. |
| `count`, `ids()`, `contains(id)` | Instances. |
| `instancesOf(entity, subtypes = true)`, `entityName(id)`, `isKindOf(id, entity)` | Finding instances. |
| `instance(id)`, `get(id, attribute)`, `usedIn(id, role = "")` | Reading. |
| `aggregateLength`, `aggregateGet`, `aggregateAdd`, `aggregateInsert`, `aggregateSet`, `aggregateRemove` | Aggregates element by element. |
| `set(id, attribute, value)`, `unset(id, attribute)` | Changing attributes. |
| `create(entity, attributes = {})`, `delete(id)` | Creating and deleting. |
| `begin()`, `commit()`, `rollback()`, `readOnly` | Transactions and access. |
| `attributes(entity)`, `entityInfo(entity)`, `typeInfo(name)`, `schemaInfo()` | The schema as data. |
| `validate({rules, maxItems, progress})`, `validateInstance(id, {maxItems})` | Validation. |
| `save(path, format = STEP, {progress})`, `toBytes(format = STEP)`, `toBlob(format = STEP, {progress})`, `writeTo(format, sink, {progress})` | Writing. |
| `migrate(target, {tables, memoryBudget, validate, progress})` | Migration, returning `{model, report, html}`. |
| `author`: `project`, `spatial`, `extrusion`, `mesh`, `element`, `opening`, `fill`, `color`, `properties`, `georeference`; geometry: `box`, `cylinder`, `cone`, `sphere`, `pyramid`, `revolution`, `sweep`, `pipe`, `polyline`, `circle`, `nurbsCurve`, `compositeCurve`, `nurbsSurface`, `brep`, `advancedBrep`, `transform`, `boolean`, `halfSpace`, `clip`, `instance`, `tessellate`, `measure`, `itemMesh`; `run(op, args)` | High-level authoring ([authoring](authoring.md)). |
| `mesh(product, options)` | A product's shape as one triangle mesh. |
| `location(options)`, `geometry(ids, options)`, `geometryBytes(format = GEOMETRY_GLB, options)`, `writeGeometryTo(format, sink, options)`, `streamGeometry(onShape, options)`, `texture(id, options)` | Geometry: georeferencing, shapes, GLB and OBJ, texture images. |
| `free()` | Freeing. |
