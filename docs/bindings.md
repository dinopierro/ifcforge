# Bindings: Python, .NET, JavaScript

The bindings wrap the C API ([c-api.md](c-api.md)) without dependencies. They share its behaviour: values as JSON (dictionaries, `JsonNode`, objects), errors with the `IFC_ERR_*` code and its kind (`io`, `read`, `schema`, `not found`, `decode`, `value`, `evaluation`, `argument`, `internal`), progress callbacks, and the same formats.

| | Python | .NET | JavaScript |
|---|---|---|---|
| Source | [`bindings/python`](../bindings/python) | [`bindings/dotnet`](../bindings/dotnet) | [`bindings/javascript`](../bindings/javascript) |
| Requires | Python 3.8+ (ctypes) | .NET 10 | Node 18+ or a browser |
| Library | `libifcforge` (shared) | `libifcforge` (shared) | `ifcforge.wasm` |

**Complete guides**, with an example for every operation (opening, reading, querying, editing, creating, validating, writing, migrating, geometry, large files): [Python](python.md), [.NET](dotnet.md), [JavaScript](javascript.md). Their examples are the tours in `bindings/*/examples`, run by `scripts/test-bindings.sh`.

The shared library is found through the `IFCFORGE_LIBRARY` environment variable (a path), then next to the package (Python) or in the usual library paths. `scripts/test-bindings.sh` builds the library and runs the tests of every binding.

## Python

```python
import ifcforge

schemas = ifcforge.Schemas("schemas")
with ifcforge.Model.open("house.ifc", schemas, memory_budget=256 << 20,
                         progress=lambda stage, done, total, detail: print(stage, done, total)) as model:
    for wall in model.instances_of("IfcWall"):
        print(wall, model.get(wall, "Name"), model.get(wall, "ContainedInStructure"))
    point = model.create("IfcCartesianPoint", Coordinates=[0.0, 0.0, 0.0])
    model.set(wall, "Name", "Renamed")
    print(model.validate()["valid"])
    model.save("house.ifcZIP")
```

`Model.from_bytes`, `Model.from_file(fileobj)` (any binary file object, read a slice at a time), `Model.new(schemas, "IFC4X3_ADD2", memory_budget)`, `to_bytes(ifcforge.IFCXML)`, `write_to(file_or_function, format, progress)` (streamed), `used_in`, `attributes`, `instance`, `info` and `set_header` complete the API; `ifcforge.ref`, `enum` and `typed` build values.

`model.migrate("IFC2X3", validate=True)` returns `(migrated_model, report)`: the model converted to another schema version and the report of every change (`report["verdict"]`, `report["changes"]`, `report["html"]`). `ifcforge.migration_preview(schemas, "IFC4", "IFC2X3")` lists the changes from the schemas alone.

The SDAI operations: `delete` (removes the references too), `aggregate_len`/`_get`/`_add`/`_insert`/`_set`/`_remove`, `read_only`, `begin`/`commit`/`rollback` or `with model.transaction():` (rolled back on an exception), `validate_instance`, `schema_info`, `entity_info`, `type_info`. `schemas.set_spill(device)` takes any object with `write(offset, data)` and `read(offset, size)`.

## .NET

```csharp
using Ifcforge;
using System.Text.Json.Nodes;

using var schemas = new Schemas("schemas");
using var model = Model.Open("house.ifc", schemas, progress: (s, d, t, x) => Console.WriteLine($"{s} {d}/{t}"));
foreach (var wall in model.InstancesOf("IfcWall"))
    Console.WriteLine($"{wall} {model.Get(wall, "Name")}");
ulong point = model.Create("IfcCartesianPoint", new JsonObject { ["Coordinates"] = new JsonArray(0.0, 0.0, 0.0) });
model.Set(point, "Coordinates", new JsonArray(1.0, 2.0, 3.0));
var report = model.Validate();
model.Save("house.ifcZIP");
```

`model.Migrate("IFC4X3", validate: true)` returns a `Migration` with the converted `Model`, the `Report` (JSON) and its `Html`; `Ifc.MigrationPreview(schemas, "IFC4", "IFC2X3")` lists the changes from the schemas alone.

`Model.FromStream(stream)` reads any seekable `Stream` a slice at a time, `WriteTo(stream, format, progress)` streams the model, `Schemas.SetSpill(stream)` puts what exceeds the budget in any seekable stream. The SDAI operations are `Delete`, `AggregateLength`/`Get`/`Add`/`Insert`/`Set`/`Remove`, `ReadOnly`, `Begin`/`Commit`/`Rollback`, `ValidateInstance`, `SchemaInfo`, `EntityInfo`, `TypeInfo`.

Errors are `IfcException` (`Code`, `Kind`). Handles are released by `Dispose` or by the finalizer. The tests are a console program: `dotnet run --project bindings/dotnet/Ifcforge.Tests -- <repository>`.

## JavaScript

```js
import { load, ref, typed, IFCZIP } from "ifcforge";

const ifc = await load();                          // ifcforge.wasm next to the module
const bytes = new Uint8Array(await (await fetch("house.ifc")).arrayBuffer());
const schemas = ifc.schemas();
const id = ifc.detectSchema(bytes);                // "IFC4_ADD2_TC1"...
schemas.addText(id, await (await fetch(`schemas/${id}.exp`)).text());
const model = ifc.open(bytes, schemas, { progress: (stage, done, total) => console.log(stage, done, total) });
for (const wall of model.instancesOf("IfcWall")) console.log(wall, model.get(wall, "Name"));
model.set(model.instancesOf("IfcWall")[0], "Name", "Renamed");
const zipped = model.toBytes(IFCZIP);
model.free();
```

`ifc.open` takes bytes, a `File` or `Blob`, a path (Node) or `{size, read(offset, length)}`. Files, Blobs and paths are read a slice at a time and never copied whole into the module's memory, so models larger than the 4 GiB of WebAssembly memory open within their budget; Blobs are read with `FileReaderSync`, so in a worker:

```js
// worker.js
import { load, openSpill, IFCZIP } from "ifcforge";
const ifc = await load();
onmessage = async ({ data: file }) => {           // a File from <input type="file">
  const schemas = ifc.schemas();
  schemas.addText(ifc.detectSchema(file), expressText);
  const spill = await openSpill();                // an OPFS file
  schemas.setSpill(spill);
  const model = ifc.open(file, schemas, { memoryBudget: 256 << 20, progress: (s, d, t) => postMessage({ s, d, t }) });
  // ... edit ...
  postMessage(model.toBlob(IFCZIP, { progress: (s, d, t) => postMessage({ s, d, t }) }));
  model.free();
  await spill.close();
};
```

Measured in Node on an Apple silicon laptop, opening a file by path, setting 20,000 names and saving as ifcZIP with an `openSpill()` store: a 55 MiB file (147,600 instances) opens in 0.11 s, is edited in 0.3 s and saved in 1.4 s; a 450 MiB file (237,200 instances) in 0.45 s, 0.3 s and 10.8 s. The process peaks at 166 MB and 176 MB respectively, of which 96 MB are Node, the module and the compiled schema with an empty model: the file is never held in memory.

`model.migrate("IFC2X3", { validate: true, progress })` returns `{ model, report, html }`: the model converted to another schema version and the report of every change; `ifc.migrationPreview(schemas, "IFC4", "IFC2X3")` lists the changes from the schemas alone.

`openSpill()` gives an OPFS file in a browser worker and a temporary file in Node. `writeTo(format, sink, { progress })` streams the model, `toBlob` builds a Blob from the pieces, `save(path)` writes a file in Node. The SDAI operations are `delete`, `aggregateLength`/`Get`/`Add`/`Insert`/`Set`/`Remove`, `readOnly`, `begin`/`commit`/`rollback`, `validateInstance`, `schemaInfo`, `entityInfo`, `typeInfo`.

The module runs in Node and in browsers (a worker keeps the page responsive). Ids are plain numbers. Objects hold memory of the module until `free()` is called. Type declarations are in `ifcforge.d.ts`. The schemas are copyrighted by buildingSMART and are not bundled: give their texts with `addText` (the registry gives their pinned URLs and SHA-256).
