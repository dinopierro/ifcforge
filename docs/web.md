# ifcforge web application

The web application reads, validates, converts and shows in 3D IFC files (STEP `.ifc`, `.ifcXML`, `.ifcZIP`, and IFC5 `.ifcx`) in the browser, with the same engine and the same reports as the [console application](console.md). The file never leaves the computer: a WebAssembly module reads it in the browser, a slice at a time, so files of several gigabytes can be checked without loading them whole.

## Open it

- **Online**: <https://dinopierro.github.io/ifcforge/>, always the latest release. It works on computers, tablets and phones (iPhone and iPad included).
- **On your computer**: download `ifcforge-<version>-web.zip` from the [latest release](https://github.com/dinopierro/ifcforge/releases/latest), extract it, and serve the folder over HTTP (browsers do not run WebAssembly workers from `file://` pages). For example, with Python:

  ```bash
  cd ifcforge-0.6.0-web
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
   - *Run the buildingSMART rules*: the normative rules of the buildingSMART Validation Service, on IFC2x3, IFC4 and IFC4.3 files (see [the rules](rules.md)).
   - *Mesh the geometry*: the body of every product, for the geometry section of the report (items not converted, open or inside-out solids, repairs; see [the report](report.md#geometry)).
   - *Strict reading*: stop at the first deviation from ISO 10303-21.
3. **Check the file**. Every step appears as it starts, and the page is never still while the check runs:
   - a spinner and the total elapsed time next to the *Progress* title;
   - for each step, a bar with the percentage, the amount done and the total, the elapsed time, the speed and the estimated time left when the total is known; an animated sliding bar when it is not;
   - under the bar, what the step is doing right now (the ZIP entry, the pass of the transcoder or of the reference index, the global rule being evaluated, where the schema is downloaded from);
   - the steps: loading and starting the engine, identifying the file, downloading the schema (or reading it from the browser cache), preparing browser storage, decompressing, compiling the schema, transcoding ifcXML, reading, checking instances, evaluating rules (with indexing references nested in it), comparing UNIQUE values, evaluating global rules, locating lines, running the buildingSMART rules, meshing the geometry, building the report, freeing browser storage.

   The clocks tick in the page even while the engine is busy inside a step. With *reduce motion* set in the operating system, the bars and spinners pulse gently instead of moving.
4. **Result**: the verdict, the full report in the page, and buttons to open it in a tab or download it as HTML and JSON (`<file name>.report.html`, `<file name>.report.json`), identical in content to the console's.

## Convert a file

The *Convert* tab (or the page address ending in `#convert`) converts the file instead of checking it:

- *Output format*: IFC (STEP), ifcXML, ifcZIP holding STEP or ifcXML, or IFC5 (IFCX, alpha), for which models of earlier versions are migrated to IFC4.3 first (see [IFC5 (IFCX)](ifcx.md)). An `.ifcx` file can be converted to any of them, and to any version.
- *Schema version*: keep the file's, or migrate it to any registered version: the current ones (IFC2x3, IFC4, IFC4.3), the earlier releases back to IFC 1.5.1, and the candidates, previews (IFC4.4) and extensions. The schema is downloaded from buildingSMART the first time. Every instance is converted, and a report lists every change: what was renamed, what changed type, and what could not be carried over (see [the model runtime](model.md#migrating-between-schema-versions)).
- *Validate the result*: the schema and its rules, on the converted model.
- *Memory budget*: as for checking; data beyond it is spilled to the browser's private storage.

The progress shows every step as for a check (loading the engine, downloading the schemas, reading, converting instances, opening the converted model, validating, writing, saving the result). The result is written to a file of the browser's private storage, never held whole in memory, and the page offers it for download (`<name>.<schema>.<format>`), with the migration report in the page and as HTML and JSON downloads.

The conversion runs the module of the JavaScript binding (`ifcforge.mjs`, `ifcforge.wasm`) in a module worker (`convert.js`).

The first time a schema is needed, the page downloads it from its pinned buildingSMART URL on GitHub and keeps it in the browser cache; the module checks its SHA-256 before using it. Nothing else is sent anywhere.

## View a file in 3D

*View in 3D* (`view.html`) shows the model with the [geometry engine](geometry.md). Open a file with *Open*, or drop it on the page: STEP, ifcXML, ifcZIP or IFC5 (IFCX, read into an IFC4.3 model as described in [IFCX](ifcx.md)). Several files chosen or dropped together are [federated](#federate-several-models) into one model; several IFC5 (IFCX) files are layers of one model instead, the first the weakest. For an IFCX model, *Schema* gives IFC5 and the IFCX version, and *Read as* the IFC4.3 schema it was read into.

The view uses map coordinates when the file is georeferenced: the conversion to its CRS (offsets, rotation, scale) is applied to every product. *Options* on the first screen offer:

- project coordinates instead;
- whether openings are cut;
- whether spaces and zones are shown;
- whether annotations, texts and lights are shown;
- a memory budget;
- the background colour: by default it follows the light or dark theme; a chosen colour is kept in the browser for the next visits.

`view.html?src=<address>` opens a file from an address. The file must be on the same site as the viewer, or its site must allow it (CORS). The other parameters are:

- `background` (a CSS colour, `%23` for `#`, or hex digits alone: `background=1e293b`);
- `coordinates` (`map` or `project`);
- `renderer` (`webgpu` or `webgl2`).

Products appear as they are meshed, with a status line counting them. Annotations, grids, dimensions and hatching are drawn as lines and filled areas, texts in their own plane (on top of the model, as drawings are), and each positional, spot or goniometric light as a small yellow cross.

**Moving around**

| Action | Mouse | Touch |
|---|---|---|
| Orbit | drag | drag with one finger |
| Pan | right-drag or shift-drag | move two fingers together |
| Zoom | scroll | pinch |

The view turns about the point of the scene where the drag starts, and zooms to and from the point under the pointer (between the two fingers for a pinch), so that a model kilometres long — a road, a railway — is explored from any of its parts. On the void, it is the nearest surface within 48 pixels, else the point of a visible product nearest to the pointer: always a point of the scene, never the empty space or the centre of the model. Panning moves that point with the pointer.
| Select a product | click | tap |
| Centre on a point | double-click | double-tap |

**Keys**

| Key | Effect |
|---|---|
| F | Fit the selection, or what is shown, in view |
| T | View from above |
| H | Hide the selection |
| I | Show only the selection |
| A | Show everything |
| Esc | Clear the selection |
| O | Open other files |

**The Details panel** shows, at the top, everything about the selected product:

- its name, entity, type, predefined and object type, description, tag and GlobalId;
- where it is in the model: project, site, building, storey, and the element or opening it belongs to (a door is in its opening, in its wall, on its storey);
- its properties and quantities, set by set, with the units of the project: its own sets and those of its type (marked *type*), the occurrence's winning over the type's of the same name. Single, enumerated, bounded, list, table, reference and complex properties are all shown;
- its materials: a material, a list, a layer set with each layer's material and thickness, a profile set or a constituent set, from the element or else from its type;
- its classifications and documents;
- its appearance: every colour and transparency the file gives it, each with the way to it — the style of a geometry item (`IfcStyledItem`, or the face colours of a tessellation, in mapped items and Boolean operands too) or the representation of its material, or the surface style named as the material when the file links none (marked so) — and which one the viewer draws;
- what it holds and relates, gathered: the elements and spaces of a storey, the openings of a wall, the occurrences of a type, the elements made of a material;
- every attribute, the attributes of its type, and every relationship that refers to it, with the instances on the other side.

Every reference is a link: the type, a storey of the path, a material or a layer, a property set, a classification, a relationship, an attribute's value. Following it opens that instance's details in the same panel, selecting it in the scene when it is a product shown there; *Back* and the way followed, at the top, go back up. So a wall leads to its material, the material to every wall made of it, a wall to its storey, the storey to its spaces.

Then the **spatial structure**, as a tree: the project, its sites, buildings, storeys (by elevation) and spaces, and under each what it contains, grouped by class (*IfcWall 24*), with the parts of an element under it. Nodes are read when opened, so a storey of 50,000 elements costs nothing until it is opened. Clicking a node opens its details and selects it in the scene; selecting a product in the scene opens the tree down to it and marks it. *Show only* on a spatial element or a class shows only what is under it (a storey, the doors of a storey); *Show all* shows everything again. The tree of a federated model is the merged structure.

Then:

- the federation, when several models are shown: per model, what was merged (spatial elements, elements, types), the data added to merged objects (sets and properties), the length unit and its conversion, the schema it was converted from, the `GlobalId`s renewed, and the notes;
- the model: schema, instance, product and triangle counts, the lines, texts and lights drawn, the renderer (WebGPU or WebGL2), the origin of the view, the loading time;
- the location: units, coordinates, CRS and datum, eastings, northings, height, rotation, scale, and the site;
- a checkbox per entity, to show or hide every product of that entity;
- the problems met while meshing (click one to select its product).

Clicking a product also shows the clicked point in map coordinates (E, N, H) at the bottom left, or in project coordinates.

**Federate several models**

Choose or drop several files of one project (architecture, structure, services...) at once, or add models to the scene with *Add* (or by dropping them on the scene): the viewer asks how to [federate](federation.md) them, then shows one model.

- *Models*: the first is the base, whose project, units and coordinate system are kept; *Make base* puts another first, *Remove* leaves one out. The others are converted to the base's schema version and length unit.
- *Spatial structure*: keep each model's own sites, buildings and storeys; merge those with the same `GlobalId`; or also those with the same name (storeys at the same elevation).
- *Elements*: keep them all; merge those with the same `GlobalId`; or also those with the same class and name at the same place, within a distance (0.01 m by default); or also those with the same class and geometry — the same place and size, whatever their name and `GlobalId`.

What is the same in several models is shown and written once, with the data of each. The panel, the entities, hiding and the Details work on the federated model as on a file. *Save as* saves the model shown — federated or not — in the format and IFC version chosen: IFC (STEP), ifcXML, ifcZIP holding either, or IFC5 (IFCX), and any registered version, from IFC 1.5.1 to the IFC4.4 previews. Another version migrates every instance, as the converter does, and the status line tells what could not be carried over; IFC5 takes the classes of IFC4.3, so an earlier model is migrated to IFC4.3. The file is written in the browser's private storage (OPFS) and downloaded, and never leaves the device. The four Duplex models (790,000 instances in IFC2x3, in three different units) are read, federated and meshed in about 5 s.

**How it works**

- A module worker (`view-worker.js`) opens the file a slice at a time and streams the geometry a product at a time (`streamGeometry`). The selected product is read in the same worker by `describe.js`, with the model API of the JavaScript binding (`instance`, `usedIn`, `isKindOf`) and no IFC version in the code: what a schema lacks is never found. Every list is capped (50 items, 300 relationships), so a selection takes a few tens of milliseconds even on a storey of thousands of elements. It places each product in the scene's coordinates, minus an origin rounded to 100 m so that 32-bit positions keep millimetre precision, and packs products into batches of up to a million vertices.
- The page (`view.js`) uploads each batch to the GPU and keeps no copy. It draws with WebGPU (`render-gpu.js`) where the browser has it, and with WebGL2 (`render-gl.js`) otherwise; `view.html?renderer=webgl2` asks for WebGL2. Both are written for ifcforge, with no other library, and draw the same way:
  - flat shading, with 4× multisampling; the face normal comes from positions relative to the eye, so surfaces stay smooth however close the camera is;
  - transparent materials drawn after opaque ones;
  - lines drawn in front of the faces they lie on;
  - textures, a batch per texture, from the images held in the file (blobs and pixels; image files beside the model cannot be read by the page and keep their colour, listed among the problems);
  - a state per product (hidden, shown, selected) that the GPU reads, so hiding and highlighting change one byte a product;
  - an offscreen pass that turns a click into a product and a point.
- WebGPU keeps depth reversed in a 32-bit float buffer (1 at the near plane, 0 at infinity), so faces a few millimetres apart stay apart at any distance, even in large models. It reads the picked pixel back without stalling the page.
- Texts are drawn on a 2D canvas above the scene: each one is mapped onto its plane (projected origin and axes), and texts smaller than 4 pixels on screen are skipped. A text with no size is drawn 0.25 m high.
- The page needs WebGPU or WebGL2; current browsers on computers, tablets and phones have at least WebGL2.

## Put the viewer on any web page

The viewer is also a component for any site: two lines of HTML show an IFC file in 3D on a page.

```html
<script src="https://dinopierro.github.io/ifcforge/embed.js"></script>
<ifc-viewer src="models/house.ifc" background="#ffffff" style="height: 480px"></ifc-viewer>
```

`embed.js` defines the `<ifc-viewer>` element. The element shows the viewer (`view.html`, next to `embed.js`) in an iframe with a smaller bar: Fit, Top, Hide, Isolate, Show all, Details and Full screen. The page downloads the file at `src` and hands it to the viewer.

- A file of the same site as the page needs nothing more. The download uses the page's own address and cookies, so the file may be private to the visitors of that site.
- A file of another site is shown only when that site allows it, with the `Access-Control-Allow-Origin` header (CORS).
- The file is read in the visitor's browser with WebAssembly and is sent to no server, ifcforge's included.

| Attribute | |
|---|---|
| `src` | The IFC file (STEP, ifcXML or ifcZIP), relative to the page. Changing it opens the new file. |
| `background` | The scene's background, any CSS colour (`#ffffff`, `white`, `rgb(30 41 59)`). The snippet always decides it, whatever the theme of the visitor's system, and changing it changes the view at once. Default: white. |
| `name` | The name shown in the bar. Default: the last part of `src`. |
| `coordinates` | `map` (default: real-world position when the file is georeferenced) or `project`. |
| `details` | Present: the Details panel is open at the start. |
| `renderer` | `webgpu` or `webgl2`. Default: WebGPU where the browser has it. |
| `viewer` | The address of `view.html`, for a viewer hosted elsewhere. |

The element's size is set like any block's (CSS `height`, `width`); its default height is 480 pixels. On a narrow screen *Details* opens the panel in the lower half of the frame, or over the whole scene under the bar when the frame is shorter than 520 pixels; *Details* again shows the scene.

While the file loads, a card in the middle of the viewer shows one progress bar for the whole load: the download, the engine and the schema, then the meshing, with the stage and the count of products meshed. If the file cannot be shown, the card says why. The full viewer (`view.html`) shows the same card.

From a script:

```js
const viewer = document.querySelector("ifc-viewer");
viewer.addEventListener("ifc-loaded", (e) => console.log(e.detail.schema, e.detail.instances));
viewer.addEventListener("ifc-error", (e) => console.error(e.detail.message));
viewer.open(fileFromAnInput);            // a File or Blob the page already has
viewer.setAttribute("background", "#1e293b");
```

**Hosting it yourself.** Serve the files of `target/web` (see below) on your own site and load `embed.js` from there: the element uses the `view.html` next to the script, and nothing is fetched from GitHub.

**Without a script.** An iframe works too, when the file can be fetched from the viewer's site:

```html
<iframe src="https://dinopierro.github.io/ifcforge/view.html?embed=1&src=https%3A%2F%2Fexample.com%2Fhouse.ifc&background=ffffff"
        allow="fullscreen" style="width: 100%; height: 480px; border: 0"></iframe>
```

The building on the [home page](https://dinopierro.github.io/ifcforge/) and the [embedding page](https://dinopierro.github.io/ifcforge/embed.html) (`web/demo.ifc`) is written by `scripts/make-demo.py` with the [authoring API](authoring.md#geometry-from-primitives): ten storeys, 1,157 products in 800 KB, meshed in a fraction of a second, because windows, columns and trees are mapped copies of one definition each.

Under the viewer on the home page, *Address of an IFC file* shows any other model: type its address and choose *Load*. The address goes in the page's link as `?model=`, so `https://dinopierro.github.io/ifcforge/?model=https://example.com/model.ifc` opens straight on that model. A file of another site is shown only when that site allows it (CORS); GitHub's raw files do. A link under the field opens a larger model, the Acerno viaduct (IFC4X3, 33 MB) from the public test files of [web-ifc](https://github.com/ThatOpen/engine_web-ifc).

## How it works

- `index.html`, `app.js` and `style.css` are the page; `worker.js` runs the module in a Web Worker so that the page stays responsive. `convert.js` (conversion) and `view-worker.js` (the viewer) share `engine.js`, which loads the module of the JavaScript binding and downloads the schemas.
- `ifcforge_web.wasm` is built from `tools/ifcforge-web` for `wasm32-unknown-unknown`, without any binding generator. The worker gives it the file (read synchronously with `FileReaderSync`), a clock, a progress callback and, when the browser allows it, one OPFS file (`createSyncAccessHandle`) in which all spilled data lives; the file is deleted after each check.
- The report is produced by the same code as the console application (`crates/ifcforge-check`); only the platform field differs (`web (WebAssembly)`).
