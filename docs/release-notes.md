ifcforge 0.5.1 fixes the download progress of the 3D viewer, which could show more than 100%. Version 0.5.0 federates models: several IFC files of one project — architecture, structure, services — merged into one model, shown in the 3D viewer and saved as a single IFC file, with what is the same in several models — by `GlobalId`, name, place or geometry — written once with the data of each; the viewer also shows the spatial structure as a tree.

## Fixed in 0.5.1

- The 3D viewer and `<ifc-viewer>` showed the download of a model from an address at up to 500% (the demo model of the home page, for example): a server that compresses the transfer announces the compressed size, and the bytes counted are those decompressed. The size is now taken as unknown in that case, and the progress shows the MiB received.

## In 0.5.0

### New in 0.5.0

- **Federation**: several models of one project merged into one. The first model is the base: its project, units and coordinate system are kept, and the others are migrated to its schema version and converted to its length unit (an IFC2x3 model in feet with an IFC4 base in metres, for example). The spatial structure is kept apart per model, merged by `GlobalId`, or also by name (storeys at the same elevation); elements are all kept, merged by `GlobalId`, or also by class, name and place, or also by class and geometry (the same bounds and volume, whatever their name and `GlobalId`). What a merged storey places stays where its file puts it, even when the models' coordinates differ. An object present in several models is written once and receives the data of each: its property sets, the properties missing from a set, classifications, documents and other relationships; a `GlobalId` written twice otherwise gets a new one. The result references only what it contains and breaks no rule its inputs did not already break. The four Duplex models (790,000 instances, three different units) federate in 1.9 s. See [federation](https://github.com/dinopierro/ifcforge/blob/main/docs/federation.md).
- **In the viewer**: choose or drop several files to see them federated, or add models to the scene with *Add*; a dialog asks which is the base and how to merge the spatial structure and the elements. The Details panel reports what was merged per model, and *Save IFC* saves the model shown as one IFC file, written in the browser. See [federate several models](https://github.com/dinopierro/ifcforge/blob/main/docs/web.md#federate-several-models).
- **The spatial structure in the viewer**: a tree of the project, sites, buildings, storeys and spaces, with what each contains grouped by class. Clicking a node opens its details and selects it; selecting a product in the scene opens the tree down to it; *Show only* shows a storey, a space or a class of elements alone. See [the Details panel](https://github.com/dinopierro/ifcforge/blob/main/docs/web.md#view-a-file-in-3d).
- **Everywhere**: `ifcforge federate` in the console, `ifc_model_federate` in the C API, and `federate` in Python, .NET and JavaScript.

## New in 0.4.2

- **Everything about the selected product** in the Details panel of the viewer, at the top: where it is in the model (project, site, building, storey, and the wall and opening a door or window fills); its property and quantity sets with the units of the project, its own and its type's; its materials, down to each layer of a layer set with its thickness; its type, classifications and documents; its appearance — every colour and transparency, with the way to it through the geometry or the material, and which one is drawn; every attribute; what it holds and relates, gathered (the elements and spaces of a storey, the openings of a wall, the occurrences of a type, the elements made of a material); and every relationship that refers to it. Every reference is a link that opens that instance's details in the same panel, with *Back* and the way followed: a wall leads to its material, the material to every wall made of it, the wall to its storey, the storey to its spaces. The same code reads IFC2x3, IFC4 and IFC4.3. A selection takes a few tens of milliseconds on a 13 MB Revit model. See [the web application](https://github.com/dinopierro/ifcforge/blob/main/docs/web.md#view-a-file-in-3d).

### Fixed in 0.4.2

- An ifcZIP larger than 1 MiB could not be opened in the 3D viewer, in the conversion page or from JavaScript with a `File`, a `Blob` or a reader: the schema was looked for in the first MiB only, and the directory of a ZIP archive is at its end. `ifc_detect_schema_reader` (C API) reads a host file where needed, and `detectSchema` uses it.
- A compressed ifcZIP or an ifcXML file was read back from the decompressed data one instance at a time with no cache: in a browser, where that data is in an OPFS file, a 14 MB ifcZIP took minutes to show. Reads now come from blocks kept in memory, and the same file shows in 5 s, as fast as the plain file.
- The home page on a phone: the last of the tabs under the example (Coverage) was cut off; they now go on a second line.
- `<ifc-viewer>` on a phone: *Details* opened the panel at the top of the frame, over a strip of the scene, with empty space under it. The panel now sits in the lower half of the frame, or covers the scene under the bar when the frame is short (the home page's), and *Details* again shows the scene.

## New in 0.4.1

- **Any model on the home page**: under the viewer of the [home page](https://dinopierro.github.io/ifcforge/), *Address of an IFC file* shows the model at that address. The address goes in the page's link (`?model=`), so the link opens straight on that model and can be shared. A link opens a larger model, the Acerno viaduct (IFC4X3, 33 MB, from the public test files of [web-ifc](https://github.com/ThatOpen/engine_web-ifc)). A file of another site is shown when that site allows it (CORS), as GitHub's raw files do.

### Fixed in 0.4.1

- `<ifc-viewer>`: a download that failed before the viewer was ready left the loading card waiting for ever; the reason is now shown in the card. A download that failed later left a "Downloading" note under the card.

## In 0.4.0

### New in 0.4.0

- **Authoring** (`ifcforge-author`): one call each for the project structure, storeys and spaces, elements with their placement, shape and containment, openings and their fillings, colours, property sets and georeferencing. The same calls write valid IFC2x3, IFC4 and IFC4.3 models: what differs between versions is read from the schema. Lengths are in metres. See [authoring](https://github.com/dinopierro/ifcforge/blob/main/docs/authoring.md).
- **Geometry from primitives**: blocks, cylinders, cones, spheres and pyramids; extrusions, revolutions, sweeps along a curve and pipes; polylines, circles and arcs, NURBS curves and composite curves as profiles and paths; NURBS surfaces, advanced breps with shared edges, faceted breps with holes; moved and scaled copies, mapped instances, Booleans, half spaces and clipping; the volume, area, bounds and mesh of any item. Each is written as the exact IFC entity, with sampled stand-ins and a note where IFC2x3 lacks it. See [geometry from primitives](https://github.com/dinopierro/ifcforge/blob/main/docs/authoring.md#geometry-from-primitives).
- **Mesh Booleans and coordinate reference systems in every binding**: the exact Booleans that cut openings, on any two triangle meshes, and the EPSG functions of `ifcforge crs`, from C, Python, .NET and JavaScript.
- **The viewer on any web page**: two lines of HTML show an IFC file in 3D on any site with the `<ifc-viewer>` element. The snippet decides the background colour; the file is read in the visitor's browser and sent to no server. See [put the viewer on any web page](https://github.com/dinopierro/ifcforge/blob/main/docs/web.md#put-the-viewer-on-any-web-page) and the [embedding page](https://dinopierro.github.io/ifcforge/embed.html).
- **Viewer**: a loading card in the middle with one progress bar for the download, the reading and the meshing, and the reason when a file cannot be shown; a background colour option; full screen; `view.html?src=` opens a file from an address. The home page shows a ten-storey demo building written with the authoring API: 1,157 products in 800 KB, shown in about a third of a second.

## In 0.3

ifcforge 0.3.0 added the geometry engine, a 3D viewer, the buildingSMART validation rules run natively and the coordinate reference systems of the EPSG Dataset; 0.3.1 made the viewer work on phones and tablets. Everything runs in the console, in the browser (WebAssembly) and from Rust, C, Python, .NET and JavaScript, within a memory budget.

### New in 0.3.0

- **Geometry engine** (`ifcforge-geometry`), written from scratch: every geometric entity of IFC2x3, IFC4 and IFC4.3 is meshed or drawn: swept solids, sections, faceted and advanced breps (B-spline and NURBS surfaces), tessellations, surfaces, constructive solid geometry, every profile and curve, IFC4.3 alignments (clothoids, spirals, gradient and cant), placements of any depth, colours and textures. Openings are cut with exact Booleans. Products are meshed one at a time within the memory budget, in map coordinates when the file is georeferenced. Compared product by product with IfcOpenShell on 371 public files (54,975 products), 99.4% agree in bounds, area and volume, and every difference left was traced to the source data. See [geometry](https://github.com/dinopierro/ifcforge/blob/main/docs/geometry.md) and [coverage](https://github.com/dinopierro/ifcforge/blob/main/docs/coverage.md).
- **Drawings**: annotations, grids, dimensions, texts, fill areas with hatching and tiles, IFC2x3 annotation occurrences and symbols, and the five kinds of light source, as lines, texts and lights beside the meshes.
- **Exports**: GLB (glTF 2.0, with line primitives, text nodes and `KHR_lights_punctual` lights), OBJ, a compact binary stream for viewers, and shapes as JSON: `ifcforge geometry`, the C API and every binding. See [the console application](https://github.com/dinopierro/ifcforge/blob/main/docs/console.md).
- **3D viewer** in the web application (*View in 3D*), written for ifcforge with no other library: WebGPU where the browser has it, WebGL2 otherwise. Products appear as they are meshed; select, hide, isolate, show by entity, read every attribute and the clicked point in map coordinates; annotations and texts are drawn in their plane. A 73 MB model of 1.76 million triangles opens in about 8 s and turns at 60 frames a second. It works on computers, tablets and phones. See [the web application](https://github.com/dinopierro/ifcforge/blob/main/docs/web.md#view-a-file-in-3d).
- **buildingSMART validation rules**: the 97 enabled rules of the buildingSMART Validation Service (`ifc-gherkin-rules`, MIT) run natively, with no Python and no network access, and give the validation service's outcome on all 753 of its test files. They are part of `ifcforge check` and of the web application, with a `buildingsmart` section in the report. See [the rules](https://github.com/dinopierro/ifcforge/blob/main/docs/rules.md).
- **Geometry in the report**: `ifcforge check` meshes every product and reports what could not be converted, open meshes, solids without volume or facing inward, and the repairs made.
- **Coordinate reference systems** (`ifcforge-crs`): the EPSG codes usable at a place, conversion between latitude/longitude and map coordinates, and the `IfcMapConversion` that places a model at a site, from an embedded subset of the EPSG Dataset; projections within 0.2 mm and datum transformations within 0.1 mm of PROJ. `ifcforge crs find`, `info`, `to-latlon`, `to-map` and `map-conversion`. See [coordinate reference systems](https://github.com/dinopierro/ifcforge/blob/main/docs/crs.md).
- **Georeferencing**: `IfcMapConversion`, `IfcMapConversionScaled` and `IfcRigidOperation`, and the `ePset_MapConversion` and `ePset_ProjectedCRS` property sets of IFC2x3 files, give every result in map coordinates; `ifcforge geometry --info` and `location()` in every binding show the georeferencing found.

### Fixed in 0.3.0

- A model opened from a host file (a browser `File` in the web application) read each instance back with its own call to the host: meshing a large model in the browser took minutes. Reads now come from blocks kept in memory, and the same model opens about 45 times faster.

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

- [Authoring](https://github.com/dinopierro/ifcforge/blob/main/docs/authoring.md)
- [Geometry](https://github.com/dinopierro/ifcforge/blob/main/docs/geometry.md)
- [buildingSMART rules](https://github.com/dinopierro/ifcforge/blob/main/docs/rules.md)
- [Coordinate reference systems](https://github.com/dinopierro/ifcforge/blob/main/docs/crs.md)
- [Model runtime](https://github.com/dinopierro/ifcforge/blob/main/docs/model.md)
- [C API](https://github.com/dinopierro/ifcforge/blob/main/docs/c-api.md)
- [Bindings](https://github.com/dinopierro/ifcforge/blob/main/docs/bindings.md)
- [Console application](https://github.com/dinopierro/ifcforge/blob/main/docs/console.md)
- [Web application](https://github.com/dinopierro/ifcforge/blob/main/docs/web.md)
- [The report](https://github.com/dinopierro/ifcforge/blob/main/docs/report.md)
- [Formats](https://github.com/dinopierro/ifcforge/blob/main/docs/formats.md)
- [Testing files on every platform](https://github.com/dinopierro/ifcforge/blob/main/docs/testing.md)

The macOS binary is not notarized: if macOS blocks it, run `xattr -d com.apple.quarantine ifcforge` once.
