ifcforge 0.7.0 turns the web application into a library of models kept in the browser: each model is a card with a picture of it, viewed in 3D, checked with its report or saved in another format or IFC version from there; models are federated from the library and the result is kept beside them; the settings are kept too, and a separate page puts the viewer on any site. Conversion from IFC4 and IFC4.3 to IFC2x3 now gives valid files for CSG primitives, swept disks and transparent styles. Version 0.6.3 checks zones and systems in the buildingSMART rule GRP001, which the validation service leaves unchecked. Version 0.6.2 fixes federation: merging several models no longer leaves unused placements behind, and an object decomposed in two models is decomposed once. Version 0.6.1 fixes three things in the 3D viewer: models cut by a plane when the camera came close, surfaces covered with dots up close, and glass drawn opaque when the file keeps its style without linking it. Version 0.6.0 converts models between every IFC version, from IFC 1.5.1 to the IFC4.4 previews, so that the result meets what the target version requires, standard property sets included; it writes and reads IFC5 (IFCX), the JSON format of the IFC5 alpha; federation places models georeferenced differently; and the 3D viewer saves the model shown in any format and version.

## New in 0.7.0

- **A library of models in the web application**: the first page keeps IFC models in the browser (IndexedDB, for that site only, never uploaded), across visits and offline. Each model is a card with a picture of the model (taken by the viewer, with a transparent ground that suits the light and dark themes), its format, IFC version, figures (size, products, triangles) and the verdict of its last check; from there it is viewed in 3D, checked with the report, or saved in another format or IFC version, in a sheet on the side. A + button adds files, the sample building or a new federation; files can also be dropped anywhere on the page. See [the web application](https://github.com/dinopierro/ifcforge/blob/main/docs/web.md#the-library).
- **Federated models**: models selected in the library are federated in the viewer, and *Keep in the library* adds the result to the *Federated* page, with the names of its models, to view, check or save like any model.
- **Settings**: the theme, the viewer's options (coordinates, openings, spaces, annotations, background), the options of the check and of the conversion, and the memory budget, kept in the browser.
- **The viewer on any site**: the *Embed* page shows a model from a link and writes the two lines of HTML that put the same viewer on another site.
- **One look for every page**: a bar with the pages and the theme, light and dark themes, cards, panels and sheets, in plain CSS with no library.

## Fixed in 0.7.0

- **Conversion to IFC2x3**: a CSG representation with primitives (blocks, cylinders, cones, spheres) as items, valid in IFC4 but not in IFC2x3 (`IfcShapeRepresentationTypes`), now wraps each in an `IfcCsgSolid` and becomes a *SolidModel* representation; a swept disk with no start or end parameter, mandatory in IFC2x3, takes the whole directrix; a transparent surface shading becomes a rendering, which keeps its transparency. The office building of the examples converted to IFC2x3 had 36 schema errors and 96 rule failures; it now has none, with the same geometry and colours. See [migrating between schema versions](https://github.com/dinopierro/ifcforge/blob/main/docs/model.md#migrating-between-schema-versions).
- **Kept conversions**: a converted file kept in the library could stop opening after the next conversion, which wrote to the same place in the browser's private storage; files written by the application are now copied before they join the library.

## In 0.6.3

### Fixed in 0.6.3

- **GRP001 on zones and systems**: the buildingSMART rule GRP001 (a group must not contain itself) fails in the validation service on every subtype of `IfcGroup` (`IfcZone`, `IfcSystem`, `IfcDistributionSystem`...), so it checks none of them and the report said the rule could not be fully run on any model with zones or systems. ifcforge now checks every group, as the fix proposed upstream does ([issue 570](https://github.com/buildingSMART/ifc-gherkin-rules/issues/570), [pull request 563](https://github.com/buildingSMART/ifc-gherkin-rules/pull/563)), and the rule's note names the subtypes checked. See [rules](https://github.com/buildingSMART/ifc-gherkin-rules) and [the deviations of ifcforge](https://github.com/dinopierro/ifcforge/blob/main/docs/rules.md).
- **Console guide**: examples of conversion to and from IFC5 (IFCX).

## In 0.6.2

### Fixed in 0.6.2

- **Federation warnings**: when a model was brought into the base's coordinates, or placed under a storey merged by name, its placements got new ones but the old ones stayed in the file, used by nothing; a placement replaced twice also left the one in between. The buildingSMART rule IFC106 reported each of them (152 warnings on the buildingSMART sample scene federated by name, 692 in IFC2x3). They are no longer written.
- **An object decomposed twice**: an object in two models with parts in each (a roof made of slabs in the architecture model and of beams in the structural one) ended up with two `IfcRelAggregates`, which IFC2x3 forbids for a roof (`IfcRoof` WR1). It now has one, with the parts of both. See [federation](https://github.com/dinopierro/ifcforge/blob/main/docs/federation.md).

## In 0.6.1

### Fixed in 0.6.1

- **Models cut by a plane up close**: zooming brings the camera up to 2 mm from a surface, but the near plane of the view never came closer than 1 cm, so a surface that close was cut away and the model looked sliced. The near plane now comes as close as the camera can.
- **Dotted surfaces up close**: the shading of each pixel was computed from positions in the model's coordinates, too large for the 32-bit precision of graphics cards when seen from close by; walls and roofs looked covered with dots. It is now computed from positions relative to the camera, and surfaces stay smooth at any distance, in WebGPU and WebGL.
- **Glass drawn opaque**: some exports (Revit, for curtain wall panels) keep a material's surface style, with its transparency, without linking it to the material or to the geometry. A material that nothing styles now takes the colour of the surface style of the same name, when every style of that name gives the same one; the Details panel says the colour was found by name. The glazed panels of a curtain wall are drawn as transparent glass instead of opaque grey. See [geometry](https://github.com/dinopierro/ifcforge/blob/main/docs/geometry.md).

## In 0.6.0

### New in 0.6.0

- **Conversion between every IFC version**: IFC2x2 (with IFC 1.5.1, 2.0 and 2x) and IFC4.4 join IFC2x3, IFC4 and IFC4.3, up and down. The result meets what the target version requires, not only its schema: from IFC2x3 to IFC4, door and window styles become types, generic distribution elements the entity their type names, material lists constituent sets; from IFC4 to IFC4.3, what IFC4.3 deprecates (buildingSMART rule IFC102) goes into the attributes and property sets that replace it; down to IFC2x3, styles are grouped in one assignment, a currency becomes its enumeration item again, nested ports are connected to their elements and a placement shared by several products is copied for each; down to IFC2x, surface styles, port connections and decompositions follow IFC2x. An enumeration item the target lacks becomes `USERDEFINED` with the item kept. The four Duplex models (IFC2x3, 790,000 instances) convert to IFC4, IFC4.3 and IFC2x and back with no schema error and no rule failure their source does not have. See [migrating between schema versions](https://github.com/dinopierro/ifcforge/blob/main/docs/model.md#migrating-between-schema-versions).
- **Standard property sets follow the version written**, in both directions between IFC2x3, IFC4 and IFC4.3, as the property set definitions of the buildingSMART rules (PSE001) say: renamed properties take their new name, a value whose type changed takes the new type when it meets that type's rules, and properties or sets no longer standard move to sets named without `Pset_`. A converted model has the PSE001 results of its source.
- **IFC5 (IFCX)**: any model written as IFCX — the object tree, classes, attributes, properties and quantities in SI units, placements, meshes from the geometry engine, types, materials, colours and classifications — and IFCX files read back, several of them as layers of one model, as an IFC4.3 model. `ifcforge check` and the web application check an IFCX file as IFC4.3. Reading streams the file: a 425 MB file converts with 139 MB of memory. In the console (`convert` to and from `.ifcx`), the C API, the bindings and the web application. See [IFC5 (IFCX)](https://github.com/dinopierro/ifcforge/blob/main/docs/ifcx.md).
- **Federation of models georeferenced differently**: a model whose map conversion differs from the base's (another origin, rotation or height) is brought into the base's coordinates; matching by place and by shape compares there too. The ten models of the buildingSMART sample scene, whose buildings are rotated by 30 degrees from the infrastructure, now fit together.
- **Viewer**: *Save as* writes the model shown in any format (STEP, ifcXML, ifcZIP, IFCX) and any IFC version; orbit about the point where the drag starts and zoom to the point under the pointer or between the fingers, so long models (roads, railways) stay usable. See [the web application](https://github.com/dinopierro/ifcforge/blob/main/docs/web.md#view-a-file-in-3d).
- **buildingSMART rules**: MPD001 now runs fully. PSE001 reads the 63 rows of the IFC2x3 and IFC4 property set definitions that the validation service itself cannot read (Pset_BeamCommon, Pset_RoofCommon and others), and its note names them; the fix has been proposed upstream.

### Fixed in 0.6.0

- `ifcforge check` on large files: the caches of the rules and of the evaluator are bounded by the memory budget, and rule results beyond `--max` are counted, not kept. A 182 MB IFC4.3 file checked with a 256 MB budget peaked at 893 MB and now at 268 MB, in the same time.
- Strings were copied unchecked into a narrower type of the target version; a label over 255 characters now becomes a text.

## In 0.5

ifcforge 0.5.0 federated models: several IFC files of one project merged into one model, shown in the 3D viewer and saved as a single IFC file; 0.5.1 fixed the download progress of the viewer.

### Fixed in 0.5.1

- The 3D viewer and `<ifc-viewer>` showed the download of a model from an address at up to 500% (the demo model of the home page, for example): a server that compresses the transfer announces the compressed size, and the bytes counted are those decompressed. The size is now taken as unknown in that case, and the progress shows the MiB received.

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
