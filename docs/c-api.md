# The C API

The `ifcforge` library exposes the model runtime ([model.md](model.md)) through a C ABI, for any language that can call C, and through WebAssembly. The header is [`crates/ifcforge-ffi/include/ifcforge.h`](../crates/ifcforge-ffi/include/ifcforge.h), which documents every function.

## Building

```bash
cargo build --release -p ifcforge-ffi
# target/release/libifcforge.{dylib,so,a} or ifcforge.{dll,lib}
cargo build --release --target wasm32-unknown-unknown -p ifcforge-ffi
# target/wasm32-unknown-unknown/release/ifcforge.wasm
```

Release packages (`ifcforge-library-<version>-<system>`) contain the shared and static libraries, the header and the Python and .NET bindings.

## Example

```c
#include <stdio.h>
#include "ifcforge.h"

int main(void) {
    IfcSchemas *s = ifc_schemas_new("schemas");
    IfcModel *m = ifc_model_open(s, "house.ifc", 0, 0, NULL, NULL);
    if (!m) { fprintf(stderr, "%s\n", ifc_last_error()); return 1; }
    uint64_t walls[16];
    int64_t n = ifc_model_instances_of(m, "IfcWall", 1, walls, 16);
    for (int64_t i = 0; i < n && i < 16; i++) {
        char *name = NULL;
        if (ifc_model_get_string(m, walls[i], "Name", &name) == IFC_OK) {
            printf("#%llu %s\n", (unsigned long long)walls[i], name);
            ifc_string_free(name);
        }
    }
    if (n > 0) ifc_model_set_string(m, walls[0], "Name", "Renamed");
    char *report = ifc_model_validate_json(m, 1, 100, NULL, NULL);
    ifc_string_free(report);
    ifc_model_save(m, "house.ifcZIP", NULL, NULL);
    ifc_model_free(m);
    ifc_schemas_free(s);
    return 0;
}
```

## Conventions

- **Errors.** Functions returning `int32_t` give 0 or an `IFC_ERR_*` code; pointers are NULL, counts -1 and created ids 0 on error. `ifc_last_error()` and `ifc_last_error_code()` tell what went wrong, per thread.
- **Memory.** Strings the library returns are freed with `ifc_string_free`, bytes with `ifc_bytes_free`. Inputs are only borrowed for the call, except the buffer given to `ifc_model_open_buffer`, which the model takes over.
- **Checked handles.** Every handle, string and buffer the library gives out is recorded: a wrong pointer, a handle of another kind or a second free is refused with `IFC_ERR_ARGUMENT` (or ignored, for frees) instead of corrupting memory.
- **No unwinding.** An internal failure never crosses the boundary: it becomes `IFC_ERR_PANIC`.
- **Threads.** A schema library and the models opened with it must be used by one thread at a time; separate libraries may run in parallel.
- **Values** are JSON, described in the header: `null` for `$`, numbers, strings, arrays, `{"ref":12}`, `{"enum":"ITEM"}`, `{"type":"IFCLABEL","value":"a"}`, `{"binary":"1F","bits":5}`. When setting, the declared type supplies the rest, so a plain number, boolean or string is enough except for SELECT values. Typed getters and setters avoid JSON for strings, integers, reals and references.
- **Id lists** are written to caller buffers: `(uint64_t *out, size_t cap)` writes up to `cap` ids and returns how many there are.
- **Progress.** Opening, validating and writing take an `IfcProgress` callback (stage, done, total, detail, user). In WebAssembly, when the callback is NULL and `user` is not, the module calls the imported `ifcforge.progress` function with `user` as a token.

## Host files, spill stores and outputs

Hosts that cannot give a path, or should not hold a file in memory, give callbacks instead:

| Function | Callbacks | Use |
|---|---|---|
| `ifc_model_open_layers(s, paths, count, ...)`, `ifc_model_open_layers_reader(s, count, lens, read, users, ...)` | `IfcRead(user, offset, buf, len)` | IFC5 (IFCX) files as layers of one IFC4.3 model, the first the weakest; read streaming while the model is built ([IFCX](ifcx.md)) |
| `ifc_model_open_reader(s, size, read, user, ...)` | `IfcRead(user, offset, buf, len)` | read a file of any size a slice at a time: a browser `File`, a stream, a network range. Small reads come from blocks of 64 KiB kept in memory (a quarter of the memory budget, 1 to 32 MiB), so `read` is called a few thousand times, not once per instance |
| `ifc_detect_schema_reader(size, read, user)` | `IfcRead(user, offset, buf, len)` | the schema a file declares, read where needed: its header, or the directory at the end of an ifcZIP of any size |
| `ifc_schemas_set_spill(s, write, read, user)` | `IfcSpillWrite`, `IfcSpillRead` | where models opened or created from then on put what exceeds their budget (OPFS in a browser, a host file); NULL keeps temporary files |
| `ifc_model_write_to(m, format, write, user, progress, progress_user)` | `IfcWrite(user, data, len)` | stream the model in any format, 64 KiB at a time (`IFC_FORMAT_IFCX`: IFC5, see [IFCX](ifcx.md); opening IFCX gives an IFC4.3 model) |

Callbacks return 0 for success. In WebAssembly a NULL callback with a non-zero `user` calls the imports `ifcforge.read`, `ifcforge.spill_write`, `ifcforge.spill_read` and `ifcforge.write` with `user` as a token, as for progress.

## SDAI operations

- `ifc_model_delete` removes an instance and every reference to it.
- `ifc_model_begin`, `ifc_model_commit`, `ifc_model_rollback`: transactions; `ifc_model_set_read_only`: refuse every change.
- `ifc_model_aggregate_len`, `_get_json`, `_add_json`, `_insert_json`, `_set_json`, `_remove`: aggregate elements, indices from 0.
- `ifc_model_validate_instance_json`: one instance.
- `ifc_model_schema_json`, `ifc_model_entity_info_json`, `ifc_model_type_info_json`: the schema as data.
- `ifc_model_new(s, schema, memory_budget)`: an empty model.

## Migration between schema versions

- `ifc_model_migrate(m, s, target, tables, memory_budget, validate, progress, user, &report_json, &report_html)`: a new model, `m` converted to `target` (a registry id, a `FILE_SCHEMA` name, or `IFC2X2`, `IFC2X3`, `IFC4`, `IFC4X3`, `IFC4X4`), and the report of every change as JSON and HTML (either may be NULL). `tables` uses the built-in tables between IFC generations; `validate` adds the validation of the result to the report. Progress reports `converting instances` for each step.
- `ifc_model_federate(models, count, s, options, memory_budget, progress, user, &report_json)`: a new model, the `count` models of one project merged into one, the first being the base. `options` is JSON (NULL: the defaults): `spatial` (`separate`, `globalid`, `name`), `elements` (`keep`, `globalid`, `position`, `shape`), `tolerance` (metres), `names` (for the report). See [Federation](federation.md). Progress reports `matching`, `matching elements` and `merging data` for each model.
- `ifc_migration_preview_json(s, from, to, tables)`: the changes a migration makes, from the schemas alone.

The schemas of the source, the target and the generations in between must be available to `s` (a schema directory, or `ifc_schemas_add_text`).

## Geometry

`ifc_model_geometry_write` and `ifc_model_geometry_write_to` write every product's geometry as GLB (`IFC_GEOMETRY_GLB`) or OBJ (`IFC_GEOMETRY_OBJ`), in memory or streamed, with progress stage `"geometry"`. `ifc_model_geometry_stream` streams every product's shape in a compact binary format, a product at a time, for viewers and large models; the format is described in the header. `ifc_model_geometry_json` gives the shapes of chosen products (or all of them) as JSON, to be drawn or processed by the host in batches. `ifc_model_location_json` gives the units, the georeferencing and the site. `ifc_model_texture` gives the image (PNG or JPEG) of a texture named by a piece. Each takes options as JSON or NULL: `{"coordinates": "map" | "project", "tolerance": 0.001, "angle": 0.2, "openings": true, "spaces": false, "drawings": true, "textureDir": "<folder>"}`. See [geometry](geometry.md).

## Authoring, meshes and coordinate reference systems

- `ifc_model_author_json(m, op, args)` runs a high-level authoring operation (`project`, `spatial`, `extrusion`, `mesh`, `element`, `opening`, `fill`, `color`, `properties`, `georeference`, `setup`, and the [geometry operations](authoring.md#geometry-from-primitives): primitives, sweeps, curves, NURBS, breps, transforms, instances, Booleans, clipping, measures) with its arguments as JSON, and returns the ids it created. Lengths are in metres. See [authoring](authoring.md).
- `ifc_model_mesh_json(m, product, options)` gives a product's shape as one triangle mesh: `{"positions", "indices", "closed", "volume", "area"}`.
- `ifc_mesh_boolean_json(a, b, op)` gives `a op b` of two such meshes (`difference`, `union`, `intersection`).
- `ifc_crs_json(op, args)` gives the coordinate reference systems of the EPSG Dataset: `info`, `find`, `toLatLon`, `toMap`, `mapConversion` (see [crs](crs.md)).

## WebAssembly

The same functions are exported by `ifcforge.wasm`; its only imports are the optional host functions above (`progress`, `read`, `spill_write`, `spill_read`, `write`). Hosts place inputs in the module's memory with `ifc_alloc` and free them with `ifc_dealloc`; `ifc_model_open_buffer` opens a file placed this way without copying it. The JavaScript binding ([bindings.md](bindings.md)) does all of this.

## Tests

`scripts/test-c-api.sh` builds the library, compiles [`tests/c/api_test.c`](../crates/ifcforge-ffi/tests/c/api_test.c) with `-Wall -Wextra -Werror -pedantic`, runs it on a sample (every function, every format, host reads, spill stores and outputs, wrong handles and arguments; on Windows with clang and the import library) and checks that the header declares exactly the exported functions.
