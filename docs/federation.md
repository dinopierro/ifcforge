# Federation

Federation merges several models of one project — architecture, structure, building services, landscaping — into one model, which can be shown, checked and saved as a single IFC file. What is the same in several models is written once, with the data of each, so the result has no duplicated storeys or elements (and clash detection on it finds no element clashing with its own copy).

It is the same everywhere: `ifcforge federate` in the console, *Open* or *Add* with several files in the [3D viewer](web.md#federate-several-models), `ifcforge_model::federate::federate` in Rust, `ifc_model_federate` in the [C API](c-api.md), and `federate` in the Python, .NET and JavaScript bindings.

## The base

The first model is the base. Its project, units, representation contexts and header are those of the result. Every other model is:

- migrated to the base's schema version when it has another one (an IFC2x3 model federated with an IFC4 base becomes IFC4, as [migration](model.md#migrating-between-schema-versions) does);
- converted to the base's units: lengths, areas and volumes, wherever they are (coordinates, profiles, property values, quantities), are scaled when the model is in feet or millimetres and the base in metres, for example;
- placed under the base's project. Its representation contexts are the base's of the same type (sub-contexts: same identifier and view); a context the base lacks is added to the base project with the base's coordinate system. When a model is georeferenced differently from the base (another `IfcMapConversion`: origin, rotation or height), it is brought into the base's coordinates through the two conversions: its absolute placements get the transformation from its project coordinates to the map and from the map to the base's, so every product stays where its file puts it on the map (the buildings and the infrastructure of the buildingSMART sample scene, rotated by 30° from each other, for example), and the report marks it `georeferenced`. The base's georeferencing is kept. A model georeferenced when the base is not, or the other way round, keeps its coordinates as the base's, with a note; linear placements follow their alignment curves, which are not moved.

## What is the same

**Spatial structure** (sites, buildings, storeys, spaces):

| Option | Merged when |
|---|---|
| `separate` | never: each model keeps its own sites, buildings and storeys under the one project |
| `globalid` (default) | they have the same `GlobalId` |
| `name` | the same `GlobalId`, or the same class and name under the same parent; storeys also at the same elevation (within the tolerance). A site or building that is the only one of its class under the same parent is the same even with another name, or none |

**Elements** (walls, doors, pipes, any product that is not spatial):

| Option | Merged when |
|---|---|
| `keep` | never: every element of every model is kept |
| `globalid` (default) | they have the same `GlobalId` |
| `position` | the same `GlobalId`, or the same class and name with the origin of their placement at the same place (within the tolerance) |
| `shape` | as `position`, or the same class and the same geometry, whatever their name and `GlobalId`: the bounds of their shapes in project coordinates the same (each face within the tolerance) and their volumes the same within 2 %. Openings are not cut for this comparison, since two models of one element may cut it differently. Needs the geometry engine: the console, the C API, the bindings and the viewer give it; in Rust, set `FederateOptions::shapes` to `ifcforge_geometry::federation_shapes()` |

Types (`IfcWallType`...) follow the elements. The tolerance is 0.01 m by default.

## What a merged object receives

An object that is the same as one already written is left out, and every reference to it goes to that one, which so receives its data:

- property and quantity sets it lacks;
- properties missing from a set of the same name: added to that set when only this object uses it, else to a copy of the set made for it alone;
- classifications, documents, groups, systems, zones and any other relationship;
- for a type, the property sets of the other model's type.

A relationship an object can have only once — its storey, its type, its material, its parent in the spatial structure, its placement — is kept from the model written first. What a merged object places keeps its place: when a storey (or a site, a building, an element) is merged with one that is not at the same place in its model's coordinates, the elements placed relative to it get a placement of their own relative to the one kept, so that they stay exactly where their own file puts them, and a note says so. Federation never moves geometry: what changes is only where a model's placements start from. What is then used by nothing (the geometry of a left-out duplicate, its styles, its placement, the placement a moved one had before) is not written, so the result has no resource that nothing roots (buildingSMART rule IFC106). An object decomposed in two models (a roof made of slabs in the architecture model and of beams in the structural one) is decomposed by one `IfcRelAggregates` holding the parts of both, as some entities allow only one (IFC2x3 `IfcRoof` WR1). A `GlobalId` written twice otherwise (two models that copied the same object without being the same object) gets a new value, so every `GlobalId` of the result is unique. Applications (`IfcApplication`) are merged by identifier.

## The report

Everything done is counted per model: spatial elements, elements and types merged, contexts merged and added, sets and properties added, relationships trimmed or dropped, instances left out, `GlobalId`s renewed, the length unit and whether it was converted, whether it was brought into the base's coordinates by its georeferencing, the schema it was migrated from; with examples of merged pairs and notes. As JSON (`--report`, and every API) the keys are `schema`, `spatial`, `elements`, `tolerance`, `instances`, `files` (`name`, `schema`, `migratedFrom`, `instances`, `lengthUnit` in metres, `converted`, `georeferenced`, `idOffset`, `spatialMerged`, `elementsMerged`, `typesMerged`, `contextsMerged`, `contextsAdded`, `setsAdded`, `propertiesAdded`, `relationsTrimmed`, `relationsDropped`, `instancesDropped`, `globalIdsRenewed`), `examples` and `warnings`.

## Correctness, speed and memory

The tests (`crates/ifcforge-model/tests/federate.rs`) federate the buildingSMART sample scene (architecture, structure, services), a model with itself, a model with a copy of it in other units and with other `GlobalId`s, and IFC2x3 with IFC4. Each result must reference only instances it contains, have unique `GlobalId`s, and break no rule of the schema or of the buildingSMART validation that its inputs did not already break.

Matching by shape meshes the elements once more: on the three Revit models it takes 4.3 s instead of 3.1 s, with a peak of 170 MB instead of 130 MB. A test writes the sample building again with every `GlobalId` and element name changed: by `position` nothing is merged, by `shape` every element with geometry is (`crates/ifcforge-geometry/tests/federate.rs`, which also checks that a storey merged with one 7 m away leaves its elements in place).

The four models of the Duplex project (IFC2x3: architecture in millimetres, electrical in feet, mechanical in metres, plumbing; 790,000 instances, 44 MB) federate by name and elevation in 1.9 s with a peak of 110 MB on an Apple silicon laptop; in the browser, reading, federating and meshing them takes about 5 s. Three Revit models of one building (IFC4, 560,000 instances) take 5.4 s.

Each model is read a slice at a time as when it is opened alone, and the result is written as Part 21 to a store that spills to disk (OPFS in browsers) beyond the memory budget; the indexes kept are proportional to the objects with a `GlobalId`.

## Usage

```bash
ifcforge federate arch.ifc struct.ifc mep.ifc -o project.ifc
ifcforge federate arch.ifc mep-2x3.ifc -o project.ifcZIP --spatial name --elements position --tolerance 0.005
ifcforge federate a.ifc b.ifc -o ab.ifc --spatial separate --elements keep --report ab.json --validate
```

```python
fed, report = ifcforge.federate([arch, struct, mep], spatial="name", names=["arch.ifc", "struct.ifc", "mep.ifc"])
```

```javascript
const { model, report } = ifc.federate([arch, struct, mep], { spatial: "name", elements: "globalid" });
```

```csharp
var fed = Model.Federate([arch, structure, mep], spatial: "name");
```

```c
const IfcModel *models[3] = {arch, structure, mep};
char *report = NULL;
IfcModel *fed = ifc_model_federate(models, 3, schemas, "{\"spatial\": \"name\"}", 0, NULL, NULL, &report);
```

The models given are not changed. The schemas of every model must be in the library (`IfcSchemas`), and, to federate models of different generations, those in between too (IFC2x3 and IFC4.3: also IFC4).
