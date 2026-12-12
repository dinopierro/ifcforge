# The model runtime

`ifcforge-model` opens, navigates, edits, validates and writes IFC models, and any other population of an EXPRESS schema, with an API in the style of SDAI (ISO 10303-22). The C API and every binding are built on it.

```rust
use ifcforge_model::{Model, OpenOptions, SchemaLibrary, Value};

let mut schemas = SchemaLibrary::new("schemas");          // <id>.exp files
let mut model = Model::open("house.ifc", &mut schemas, OpenOptions::default())?;
let wall = model.instances_of("IfcWall", true)?[0];
println!("{:?}", model.get(wall, "Name")?);
model.set(wall, "Name", Value::String("Renamed".into()))?;
let report = model.validate(true)?;
model.save("house.ifcZIP")?;
```

## Opening

| Function | Reads |
|---|---|
| `Model::open(path, &mut schemas, options)` | STEP (`.ifc`, editions 1 to 3), ifcXML (both encodings), ifcZIP (stored or DEFLATE, ZIP64); the format is detected from the content |
| `Model::open_source(source, ...)` | the same from any `ByteSource` (memory, file, browser blob) |
| `Model::new(schema)`, `Model::new_with(schema, options)` | an empty model with a FILE_DESCRIPTION, FILE_NAME and FILE_SCHEMA header (`new_with`: with a budget and a spill store) |

`SchemaLibrary` finds the schema a file declares among the registered IFC versions, reads `<dir>/<id>.exp`, checks its SHA-256 and compiles it once. Texts can also be given directly (`add_text`), which is what the web hosts do.

`OpenOptions` holds:

- `strict`: reject the file at the first error of ISO 10303-21, instead of reading what is possible and reporting the rest;
- `memory_budget`: the bytes the model may use for the structures that grow with the file (the index, the edits, the rules);
- `spill`: where to put what exceeds the budget (a temporary file by default, OPFS in a browser);
- `progress`: a callback with the stage, the work done, the total and a detail;
- `read_only`: refuse every change (see below).

## Navigating

| Function | Gives |
|---|---|
| `len`, `ids`, `contains` | instances, in file order |
| `instances_of(entity, subtypes)` | the extent of an entity, with or without subtypes |
| `entity_name`, `entities`, `is_kind_of` | the type of an instance (complex instances: `A+B`) |
| `attributes(entity)` | every attribute: explicit, derived and inverse, with its declaring entity, Part 21 index, type and optionality |
| `get(id, name)` | any attribute: explicit, derived (evaluated) or inverse (resolved); `ENTITY.name` selects a redeclared or ambiguous one |
| `query()` | a session that keeps the reverse reference index between calls: `get`, `used_in(id, role)` |
| `instance(id)` | the decoded instance |

## Editing

| Function | Does |
|---|---|
| `set(id, name, value)` | sets an explicit attribute, checked against its declared type: kind, enumeration items, SELECT members, aggregate sizes, widths, references to instances of a compatible type |
| `unset(id, name)` | `$` (a mandatory attribute left unset is reported by validation, so a model can be built step by step) |
| `create(entity, &[(name, value)])` | a new instance, by attribute name (missing ones are `$`, derived ones `*`) |
| `create_positional`, `create_complex` | by Part 21 position; complex instances (Annex B combinations are checked) |
| `replace(id, body)` | a whole instance |
| `delete(id)` | removes an instance and every reference to it, as SDAI does: an attribute naming it becomes `$`, an aggregate loses the element (validation then reports a mandatory attribute left unset or an aggregate below its lower bound) |
| `aggregate_len`, `aggregate_get`, `aggregate_add`, `aggregate_insert`, `aggregate_set`, `aggregate_remove` | one element of an aggregate attribute (indices from 0); the element is checked against the element type, sizes are left to validation |
| `set_header(header)` | the Part 21 header |

Edits are an overlay on the file that was read: the original stays untouched and indexed, and each new or changed instance is kept as encoded Part 21 text in an append-only log, which spills beyond an eighth of the budget. A model opened from a file of any size can therefore be edited within a fixed amount of memory.

### Transactions and read-only access

`begin()` starts a transaction; `commit()` keeps its changes and `rollback()` undoes every one (values, created and deleted instances, the header), restoring the model exactly as it was. Only the first state of each changed instance is remembered, so a transaction costs memory in proportion to the instances it touches, not to the changes.

A model opened with `read_only` (or after `set_read_only(true)`) refuses every change with an error, which suits shared viewers and checking tools.

## The schema as data

`schema_entity_names`, `schema_type_names`, `entity_info(name)` (abstract, supertypes, subtypes, every attribute, WHERE and UNIQUE rules), `type_info(name)` (defined types with their underlying type, enumeration items, SELECT members through `BASED_ON` extensions, WHERE rules) and `global_rules` describe the schema of the model, for user interfaces and generic tools.

## Validating

`validate(rules)` checks every instance against the schema and, with `rules`, every rule of the schema (WHERE, UNIQUE, inverse cardinalities, unique aggregate elements, derived attribute values, bounds depending on values, global rules): the same checks as the `check` tool, on the edited model. `validate_with` reports progress. `validate_instance(id)` checks one instance (its values, the WHERE rules of its entity and types, its inverse cardinalities), which suits checking an edit as it is made.

## Writing

| Function | Writes |
|---|---|
| `write_step(out)` | ISO 10303-21; unchanged instances are copied byte for byte from the file |
| `xml::write_ifcxml(model, out)` | ISO 10303-28: the IFC4 encoding (attributes) for IFC4 and later, the IFC2x3 encoding (`iso_10303_28`, `uos`) for earlier schemas; `write_ifcxml_with` chooses |
| `zipped::write_ifczip(model, out, entry, inner)` | a ZIP archive holding STEP or ifcXML, compressed with ifcforge's own DEFLATE (dynamic Huffman, lazy matching; ZIP64 for large files) |
| `save(path)` | by extension: `.ifcXML`/`.xml`, `.ifcZIP`/`.zip`, anything else STEP |

Every writer streams: nothing of the size of the model is built in memory. `set_write_progress` reports the instances written and their total while any writer runs. Each written file reads back with the same instances, which the tests check on every sample in every format.

## Migrating between schema versions

`migrate::migrate(&model, target, provide, &options)` converts a model to another schema version and returns the new model with a `MigrationReport`; the source model is not changed. `target` is a registry id (`migrate::target_entry` also accepts `IFC2X2`, `IFC2X3`, `IFC4`, `IFC4X3`, `IFC4X4` and `FILE_SCHEMA` names), and `provide` gives the compiled schema of a registry id (`|id| library.by_id(id)`).

Every instance is converted from the two schemas, keeping its id:

- **Entities** keep their name when the target has it; otherwise a rule of the migration table applies (renamed, built-in conversion, inlined, fallback to a kind of element), else the nearest supertype that can be instantiated (generalized: the specific type is lost and its name is kept in `ObjectType` or `ElementType` when there is one), else the instance is removed. Complex instances keep the parts the target knows.
- **Attributes** are matched by name, with the renames of the table. A value missing in the source comes from a derived attribute of the source (evaluated), a default of the table, or `.NOTDEFINED.` for a mandatory enumeration; attributes with no place in the target are reported as dropped.
- **Values** are converted to the target type: references to removed instances or to instances the target type does not accept are removed (and reported), typed values in SELECTs follow type renames, enumeration items the target lacks become `USERDEFINED` (the original item then goes into an unset `ObjectType` or `ElementType`, as `USERDEFINED` requires) or `NOTDEFINED`, integers and reals convert, IFC2x3 dates (`IfcCalendarDate`, `IfcLocalTime`, `IfcDateAndTime`) become ISO 8601 strings and back.
- **Built-in conversions** cover what IFC2x3 cannot express: tessellated geometry (`IfcTriangulatedFaceSet`, `IfcPolygonalFaceSet`) becomes faceted breps or surface models, `IfcIndexedPolyCurve` a polyline (arcs sampled), constituent sets material lists, the styles of a styled item one style assignment, a currency written as text the enumeration item it names (`'EUR'` becomes `.EUR.`), the ports an element nests `IfcRelConnectsPortToElement` relationships, and a placement several products share (local, on a grid or any other) a converted copy for each (IFC2x3: a placement places one product); in the other direction IFC2x3 material and profile property entities become property sets, classification notations classification references. Mandatory owner histories are created when the source has none. Placements and shapes of removed products are removed with them, and relationships left without the elements they related.
- **From IFC2x3 to IFC4**, what IFC4 deprecates or requires is converted too: door and window styles become door and window types (which `IfcDoor` and `IfcWindow` require), `IfcPresentationStyleAssignment` gives its styles directly, the generic distribution elements (`IfcFlowSegment`, `IfcFlowTerminal`...) become the entity their type object names (an `IfcFlowSegment` typed by an `IfcPipeSegmentType` becomes an `IfcPipeSegment`), a virtual space boundary gets the `IfcVirtualElement` IFC4 requires (contained in its space), a 3D true north becomes 2D, an enumeration that became a label (the currency of a monetary unit) is written as text, a label longer than the 255 characters of IFC4 in a SELECT becomes an `IfcText`, an object with two property sets of one name (which IFC2x3 allows and Revit writes) keeps the first and gets the later ones numbered (`Name (2)`), a property set keeps the first of two properties of one name, the coverings of `Pset_SpaceCommon` move to `Pset_SpaceCoveringRequirements`, the counts and sizes of a stair flight go into `Pset_StairFlightCommon`, a material list becomes a constituent set, a face based surface model a shell based one, and the shape representation identifiers IFC4 does not know (`Plan`, `WalkingLine`, `Boundary`) become `FootPrint` and `Axis`.
- **From IFC4 to IFC4.3**, what IFC4.3 deprecates (buildingSMART rule IFC102) is converted: the wall types `STANDARD` and `POLYGONAL` become `NOTDEFINED`, internal spaces plain spaces and external ones `NOTDEFINED`, the postal address of a building or a site becomes its `Pset_Address`, the elevations of a building `Pset_BuildingCommon` properties, the elevation of a storey `Pset_BuildingStoreyCommon.ElevationOfFFLRelative`, the land title number of a site `Pset_LandRegistration.LandTitleID`, the stair flight attributes properties as above, door and window lining and panel properties (`IfcDoorLiningProperties`...) the property sets of the same name (`Pset_DoorLiningProperties`...; their enumerations and shape aspect styles have no property and are dropped, empty ones are removed), a port connected to its element (`IfcRelConnectsPortToElement`) an `IfcRelNests`, and deprecated attributes with no replacement (`RelatedObjectsType` of assignments, three colours of `IfcSurfaceStyleRendering`) are left unset. Addresses of people and organizations stay.
- **Standard property sets** follow the version written, in both directions between IFC2x3, IFC4 and IFC4.3, as the property set definitions the buildingSMART rules check (PSE001) say: a property renamed takes its new name (`FinishColor` becomes `FinishColour` in IFC4.3), a value whose type changed takes the new type when it meets the type's rules (an `IfcInteger` count becomes an `IfcCountMeasure`; a zero `IfcLengthMeasure` stays, a positive length not allowing it), and a property or a whole set no longer standard moves to a set of the project named without `Pset_` (`TotalThickness` of `Pset_CoveringCommon` goes to `CoveringCommon`), since a set named `Pset_` must be standard. A value of another type than the standard one stays as written. The rules are in the migration tables, written by `scripts/pset-changes.py` from the definitions.
- **Down to IFC2x** (`IFC2X`, `IFC2X_ADD1`), the migration goes to IFC2x2 and then applies the table `IFC2X2-IFC2X`: surface styles become `IfcSurfaceStyle` with `IfcSurfaceStyleUsage` for the shapes they style, connected ports a connection of their elements, the boundaries of a curve bounded plane 2D composite curves, latitudes and longitudes degrees, minutes and seconds, the aggregations (or nestings) of one object are merged into one, as IFC2x allows one decomposition per object, and materials stay only on elements.
- Instances that depend on removed ones go with them (a relationship whose mandatory value is gone, an object whose mandatory inverse is), repeated references in UNIQUE lists are removed when enough remain, and an empty optional list that the target requires to hold elements is left unset.

What a file itself gets wrong stays, and nothing else is added: the four Duplex models of buildingSMART (IFC2x3, 790,000 instances), each and federated, converted to IFC4, IFC4.3 and IFC2x and from IFC4.3 back to IFC4 and IFC2x3, have no schema error and no rule failure, and the buildingSMART rules give the results of the source (PSE001 included). Revit assigns two property sets of the same name to some objects, which IFC2x3 allows and IFC4 forbids (`IfcObject.UniquePropertySetNames`): the second is numbered.

Every registered version can be converted to every other one, from IFC 1.5.1 to the IFC4.4 previews. The versions form five generations: IFC2x2 and those before it (IFC 1.5.1, 2.0, 2x), IFC2x3, IFC4 (with IFC4.1 and IFC4.2), IFC4.3 and IFC4.4. Between generations the migration goes through each one in turn (IFC2X2 ↔ IFC2X3 ↔ IFC4 ↔ IFC4X3 ↔ IFC4X4, through `IFC2X2_ADD1`, `IFC2X3_TC1`, `IFC4_ADD2_TC1`, `IFC4X3_ADD2` and `IFC4X4_PREVIEW`), using the built-in tables of `crates/ifcforge-model/migrations/` (renamed entities and attributes, enumeration items, defaults, fallbacks, built-in conversions and corrections, specialization by type object; the format is in `migrate/table.rs`), one rule per line and checked by the tests against the schemas; `options.tables = false` uses the schemas only. Within a generation (for example IFC4X3_ADD1 to IFC4X3_ADD2) the schemas suffice.

Each step streams: instances whose entity, attributes and types do not change are copied as they were read, the others are decoded, converted and encoded, the result goes to a buffer that spills beyond the memory budget and is read again as the next model. `options.progress` reports `converting instances` (done, total, and the step as detail); `options.open` sets the memory budget and the spill store of the intermediate and final models.

The report lists every change once per kind, entity and attribute, with its count, the first instance ids, whether it loses information or leaves the model invalid, and a sentence explaining it; the verdict is `unchanged`, `lossless` or `lossy`. `set_validation` adds the validation of the result. `to_json`, `to_html` (a self-contained page) and `summary_text` write it. `migrate::compare(source, target, table)` and `migrate::preview(source, target, provide, tables)` give the same changes from the schemas alone, without a model (`ifcforge schema diff` prints them).

Every buildingSMART sample (IFC2x3, IFC4, IFC4.3) migrates to IFC2x, IFC2x2, IFC2x3, IFC4, IFC4.3 and IFC4.4 into a model that is valid against its schema and rules, which the tests check with a 1 MiB budget; the one exception is an IFC4 road whose surface features IFC4.3 and IFC4.4 require to adhere to an element, which the file does not say. An IFC4.4 model with a tunnel, a geoscience feature and a dataset comes down to a valid IFC4.3 model. IFC4.4 adds to IFC4.3 without removing anything, so going up loses nothing.

| Migration of a 450 MiB IFC4 file (237,200 instances) | Time | Output | Peak memory, 64 MiB budget |
|---|---|---|---|
| to IFC4X3_ADD2 (instances copied as read) | 1.2 s | 450 MiB | 49 MB |
| to IFC2X3 (tessellated geometry becomes 12.5 million faceted brep instances) | 28 s | 591 MiB | 104 MB |

## Federating models

`federate::federate(&[&arch, &structure, &mep], &mut provide, &options)` merges models of one project into a new model, the first being the base, with a report of what was merged; `federate_step` writes the result to any `Write` instead. See [federation](federation.md).

## Measurements

On an Apple silicon laptop, with the Python binding (so through the C API), opening a model, editing one instance and saving it:

| File | Instances | Save as | Time | Output | Peak memory |
|---|---|---|---|---|---|
| 450 MiB, large geometry lists | 237,200 | STEP | 0.3 s (1.4 GiB/s) | 450 MiB | 33 MB |
| | | ifcZIP | 9.4 s (48 MiB/s) | 77 MiB | 33 MB |
| | | ifcXML | 7.7 s (59 MiB/s) | 457 MiB | 35 MB |
| 55 MiB, building elements | 147,600 | STEP | 0.04 s | 55 MiB | 32 MB |
| | | ifcZIP | 1.0 s (54 MiB/s) | 11 MiB | 32 MB |

Peak memory is the same with no budget and with a 64 MiB budget, and includes the Python interpreter and the compiled schema. For comparison, `gzip -6` takes 8.0 s on the first file and gives 80 MB.
