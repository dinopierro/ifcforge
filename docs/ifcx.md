# IFC5 (IFCX)

IFC5 is the next generation of IFC, in development at buildingSMART ([IFC5-development](https://github.com/buildingSMART/IFC5-development)). Its file format, IFCX, is JSON and is not based on EXPRESS. It is still an alpha (`ifcx_alpha`): the format, the schemas and the examples change, so what ifcforge writes and reads follows the published alpha schemas and the buildingSMART examples, and will follow their changes.

ifcforge converts **any IFC model to IFCX** and **IFCX to any IFC version**: in the console (`convert`), in the web converter and viewer, in the C API and in the Python, .NET and JavaScript bindings. The crate is `ifcforge-ifcx`.

## The format

A file is a header (`id`, `ifcxVersion`, `dataVersion`, `author`, `timestamp`), the schemas it imports (by URI) and declares, and a list of nodes:

```json
{ "path": "979fc9ff-61c8-47d8-9280-131984bfcf28",
  "children": { "Ground_floor": "..." },
  "inherits": { "TypeProduct": "..." },
  "attributes": { "bsi::ifc::class": { "code": "IfcProject", "uri": "..." },
                  "bsi::ifc::prop::Name": "Project" } }
```

- `children` names the nodes below this one: the tree of the project.
- `inherits` names nodes whose children and attributes this one takes: a type, a material, a colour.
- `attributes` are namespaced values, each described by a schema (`dataType`: `Real`, `Integer`, `Boolean`, `String`, `Array`, `Object`...).

Several files are **layers**: the nodes of a later layer add to those with the same path in earlier ones and win where both say something; a `null` deletes what an earlier layer said.

## Writing

`ifcforge convert model.ifc model.ifcx` (or `--format ifcx`); in the web converter, the output format "IFC5 (IFCX, alpha)"; in the C API and the bindings, the format `IFC_FORMAT_IFCX` (`ifcforge.IFCX`, `IfcFormat.Ifcx`, `IFCX`).

The IFC5 classes follow IFC4.3, so the console and the web converter migrate models of earlier versions to IFC4.3 first (with the migration report); with the C API and the bindings, migrate the model first (`migrate("IFC4X3_ADD2")`) for the IFC4.3 class names. IFC4.3 and IFC4.4 models are written as they are.

| IFC | IFCX |
|---|---|
| The project, spatial elements and elements, through `IfcRelAggregates`, `IfcRelContainedInSpatialStructure` and `IfcRelNests` | One node per object, `children` by name; the path is the UUID of the `GlobalId`. Products that the structure does not reach go under the project. A root node holds the project. |
| The entity | `bsi::ifc::class`: the entity and its buildingSMART URI (`https://identifier.buildingsmart.org/uri/buildingsmart/ifc/4.3/class/IfcWall`) |
| Attributes of simple type (`Name`, `Description`, `PredefinedType`...) and the properties and quantities of the property sets, the type's included | `bsi::ifc::prop::<Name>`, in SI units (metres, square and cubic metres, radians, kilograms); a complex property as `Complex.Name`; latitudes and longitudes in decimal degrees. A name met again keeps its first value. |
| The placement | `usd::xformop`, relative to the parent node |
| The body geometry | A `Body` child per colour holding `usd::usdgeom::mesh` (triangles, metres, the coordinates of the product), openings cut; spaces are invisible |
| Colours | A node with `bsi::ifc::presentation::diffuseColor` and `opacity`, inherited by the bodies as `style` |
| The type (`IfcRelDefinesByType`) | A node of its own, inherited as `TypeProduct` |
| Materials (layer, profile and constituent sets included) | A node per material with `bsi::ifc::material`, inherited as `material` |
| Classification references | `<system>::class`: code and URI |

The file imports the buildingSMART schemas `ifc@v5a`, `prop@v5a` and the OpenUSD `usd@v1` from `ifcx.dev`; every other attribute it writes has a schema in the file, so it validates. The output opens in the [IFC5 viewer of buildingSMART](https://ifc5.technical.buildingsmart.org/viewer/), which shows the tree, the geometry with its colours, the class, the properties with their units, the material and the inherited type data.

Memory: the model is written an object at a time, its geometry meshed by the geometry engine with its bounded caches.

## Reading

`ifcforge convert model.ifcx model.ifc` (any output format, `--schema` for any other IFC version), with `--layer more.ifcx` (repeatable) for layers over the first file; the web converter and the viewer open `.ifcx` files; in the C API and the bindings, opening IFCX bytes or a file gives an IFC4.3 model.

Layers: several IFCX files make one model, the first the weakest, a later one adding to and overriding the earlier ones (`null` deletes). In the console, `--layer`; in the viewer, choosing or dropping several `.ifcx` files together (models of other formats are federated instead); in the C API, `ifc_model_open_layers` (paths) and `ifc_model_open_layers_reader` (files of the host read through a callback); in the bindings, `Model.open_layers` (Python), `Model.OpenLayers` (.NET) and `ifc.openLayers` (JavaScript).

The viewer says which schema a model comes from: for IFCX, *Schema* gives IFC5 with the version the header declares (`ifcx_alpha`) and *Read as* the IFC4.3 schema it was read into.

| IFCX | IFC |
|---|---|
| A node with `bsi::ifc::class` | An object of that entity: the project, a spatial element aggregated in the one above, an element contained in the nearest spatial element or, below another element, a part of it (`IfcRelAggregates`). A class the schema lacks: the entity of its longest known prefix with the rest as predefined type (`IfcSlabFLOOR`), else an `IfcBuildingElementProxy` with the class in `ObjectType`. Types, groups and other non-products are not created; what is below them goes to the object above. |
| The path, a UUID | The `GlobalId` |
| `usd::xformop` composed down the tree | The `IfcLocalPlacement` relative to the IFC parent; what a placement cannot hold (a scale, a mirror) is applied to the meshes |
| `usd::usdgeom::mesh` of the nodes below an object that are not objects | `IfcTriangulatedFaceSet` items of its `Body` (`faceVertexCounts` polygons as fans): only the children named `Body` when it has some, without space boundaries and, for an element, without what is invisible (the void of a window) |
| `diffuseColor`, `opacity` | An `IfcSurfaceStyle` on the item |
| `bsi::ifc::prop::<Name>` | The naming attribute when the entity has it (`Name`, `Description`, `ObjectType`, `LongName`, `Tag`, `PredefinedType`, `ElementType`), else a property of the set `Properties`; a quantity kind gives the measure type (`IfcLengthMeasure`...) |
| `bsi::ifc::material` | An `IfcMaterial` (one per code) and `IfcRelAssociatesMaterial` |
| `<system>::class` | An `IfcClassificationReference` of an `IfcClassification` named after the system |
| Other attributes of simple values (`nlsfb::...`, `customdata::...`) | A property set named after their namespace; an object's members as `name.member`. Arrays are not carried over (counted). |

Imports are not fetched: the value descriptions in the files are enough. Inheritance goes 64 steps deep at most and ignores cycles; the tree 256 levels.

Memory: each layer is read once, streaming, through a window of 64 KiB (`scan.rs`, its own JSON reader): of each attribute value only its place in the file is kept, and values are read back from the file one node at a time while the model is built. Memory then grows with the number of nodes, not with the size of their values (meshes above all); the model built spills beyond its budget as any other. A 425 MB IFCX file converts to IFC4.3 with 139 MB of peak memory (592 MB when the file was kept as text), in the same time.

## Checking

IFCX is not based on EXPRESS: `ifcforge check model.ifcx` and the web checker convert it to IFC4.3 first (as `convert` does), then check the converted model — schema, rules, buildingSMART rules and geometry. The report says so: its input gives the format (`IFC5 (IFCX ifcx_alpha)`) and `converted`, the note that the checks are those of the model converted to IFC4.3, with the objects, proxies and meshes read; the console prints it as `converted`, the web page after the verdict. `--schema` does not apply.

## Tests

`crates/ifcforge-ifcx/tests/write.rs`:

- writes every sample of `samples.tsv` as IFCX and checks it: JSON, every child and inherited node exists, every attribute has a schema and its value matches it, the meshes and matrices are well formed;
- checks the identity and the structure of the IFC4.3 building sample (paths equal to the `GlobalId`s, as in the buildingSMART conversion of the same scene, classes, bodies, colours, materials);
- reads IFCX written from samples back into IFC4.3 models that validate (instances and rules), with every product in the same place (bounding boxes within 1 mm), names, properties and materials;
- with `IFCFORGE_IFCX_EXAMPLES=<folder>`, reads the buildingSMART IFC5 examples found there (they are not part of the repository); `IFCFORGE_IFCX_OUT=<folder>` keeps the written files.

The buildingSMART examples `hello-wall`, `arch` (the same building as the sample) and `geo` convert to IFC4.3 models that pass the schema, its rules, the buildingSMART rules (except the industry-practice warning GRF003 on the missing CRS, as in the examples themselves) and the geometry check. The geometry written for the building sample matches the buildingSMART IFCX of the same scene within 2 mm.
