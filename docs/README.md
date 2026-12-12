# ifcforge documentation

| Page | Contents |
|---|---|
| [Console application](console.md) | Install and use `ifcforge check`, `ifcforge convert`, `ifcforge federate`, `ifcforge geometry` and `ifcforge crs` on macOS, Windows and Linux: options, memory budget, schemas, conversion and migration, exit status. |
| [Web application](web.md) | Check, convert and view in 3D files in the browser (WebAssembly), federate several models and save them as one: open, use, host it yourself. |
| [Federation](federation.md) | Several models of one project merged into one: the base, what is the same, what merged objects receive, the report, measurements. |
| [Geometry](geometry.md) | The geometry engine: what is read, georeferencing and map coordinates, options, GLB and OBJ outputs, verification. |
| [Coordinate reference systems](crs.md) | The EPSG Dataset built in: which CRS to use at a place, map coordinates and latitude/longitude, the `IfcMapConversion` of a site, how it is verified against PROJ. |
| [The report](report.md) | What the HTML and JSON reports contain: verdict, checks, rules, buildingSMART rules, geometry, what was read, problems. |
| [buildingSMART rules](rules.md) | The normative rules of the buildingSMART Validation Service, run natively: how, in the report, conformance of every rule. |
| [Coverage](coverage.md) | What is read, written, validated and migrated for IFC2x3, IFC4 and IFC4.3 (and the other releases), how it is verified, and the limits of the formats. |
| [Authoring](authoring.md) | High-level authoring from every language: project structure, elements, extrusions, meshes, openings, colours, property sets, georeferencing; mesh Booleans; coordinate reference systems. |
| [Model runtime](model.md) | Open, navigate, edit, validate, write and migrate models (Rust): API, migration between schema versions, measurements. |
| [C API](c-api.md) | The `ifcforge.h` library for any language, and as WebAssembly. |
| [Bindings](bindings.md) | Python, .NET and JavaScript packages. |
| [Python](python.md), [.NET](dotnet.md), [JavaScript](javascript.md) | Complete guides to reading, querying, editing and writing IFC with each binding. |
| [IFC5 (IFCX)](ifcx.md) | The JSON format of IFC5 (alpha): how any IFC model is written as IFCX, and how IFCX files and layers are read into IFC models. |
| [Formats](formats.md) | How STEP (ISO 10303-21), ifcXML (ISO 10303-28) and ifcZIP files are read and written, and which schema is used. |
| [Versions and releases](releasing.md) | How versions are numbered (Semantic Versioning) and how a release is published. |
| [Testing files](testing.md) | Checking files on every platform and with different memory budgets, comparing reports, automated tests. |
