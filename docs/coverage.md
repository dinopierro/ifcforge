# Coverage of the IFC versions and formats

This page states what ifcforge reads, validates, writes and migrates for the official IFC versions (IFC2x3, IFC4, IFC4.3), how each claim is verified, and the limits that come from the formats themselves. The figures below come from the automated tests, which run on every change.

## Summary

| | IFC2x3 TC1 | IFC4 ADD2 TC1 | IFC4.3 ADD2 |
|---|---|---|---|
| Read STEP (ISO 10303-21) | ✅ complete | ✅ complete | ✅ complete |
| Read ifcXML (ISO 10303-28) | ✅ complete | ✅ complete | ✅ complete |
| Read ifcZIP (STEP or ifcXML inside) | ✅ complete | ✅ complete | ✅ complete |
| Write STEP | ✅ complete | ✅ complete | ✅ complete |
| Write ifcXML, both encodings | ✅ complete | ✅ complete | ✅ complete |
| Write ifcZIP (STEP or ifcXML inside) | ✅ complete | ✅ complete | ✅ complete |
| Validate (types, WHERE rules, UNIQUE, inverses, global rules, functions) | ✅ every rule of the schema | ✅ every rule of the schema | ✅ every rule of the schema |
| Migrate to the other two versions | ✅ with a report of every change | ✅ with a report of every change | ✅ with a report of every change |
| Geometry: entities meshed or used | ✅ every one ([table](#geometry)) | ✅ every one | ✅ every one |
| buildingSMART validation rules (implementer agreements, industry practices) | ✅ run natively ([figures](#buildingsmart-validation-rules)) | ✅ run natively | ✅ run natively |

*Complete* means: every entity of the schema that can be instantiated, with every explicit attribute, every item of every enumeration and every member of every SELECT, written and read back with no difference, in every format. The tests check this on every change to the code (see [how it is verified](#how-it-is-verified)).

The same holds for the 27 other IFC releases that a file can name in `FILE_SCHEMA`, from IFC 1.5.1 to the IFC 4.4 previews, including the earlier addenda, the release candidates, IFC4.1 and IFC4.2 (see [Other releases](#other-releases)).

## What each schema contains

| | IFC2x3 TC1 | IFC4 ADD2 TC1 | IFC4.3 ADD2 |
|---|---|---|---|
| Entities (of which can be instantiated) | 653 (556) | 776 (653) | 876 (743) |
| Explicit attributes, over every entity that can be instantiated | 3,554 | 4,705 | 5,400 |
| Defined types / enumerations / SELECTs | 117 / 164 / 46 | 130 / 207 / 60 | 132 / 243 / 61 |
| Functions / global rules | 38 / 2 | 47 / 2 | 48 / 2 |
| WHERE rules (approximate count in the EXPRESS file) | 366 | 679 | 779 |

Every entity, type, rule and function is compiled from the official EXPRESS file of buildingSMART, which is downloaded and checked against a pinned checksum. Nothing is specific to one version: the readers, writers and validation are driven by the schema.

## How it is verified

### Every entity, attribute and value, in every format

The test `crates/ifcforge-model/tests/coverage.rs` builds, for each schema, a model that holds:

- one instance of every entity that can be instantiated, with a value for **every** explicit attribute: numbers, strings with accents, quotes, backslashes, XML special characters and non-Latin characters (`é ü ' \ <&> 中`), binaries, booleans, logicals, enumerations, references, lists of lists, typed values in SELECTs, references in SELECTs;
- one more instance for **every other item of every enumeration** and **every other member of every SELECT** of each attribute;
- one more instance with **every optional attribute unset**.

The model is written as STEP, as ifcXML in the encoding of the version and in the other encoding, and as ifcZIP holding STEP and holding ifcXML. Each output is read back and compared with the model, value by value. The model is also validated against every rule of the schema.

| | IFC2x3 TC1 | IFC4 ADD2 TC1 | IFC4.3 ADD2 |
|---|---|---|---|
| Instances in the model | 4,079 | 5,941 | 6,843 |
| Enumeration values written | 1,699 | 3,190 | 3,892 |
| Typed SELECT values / references in SELECTs | 1,434 / 353 | 1,828 / 300 | 1,907 / 321 |
| Differences after STEP | 0 | 0 | 0 |
| Differences after ifcXML (both encodings) | 0 | 0 | 0 |
| Differences after ifcZIP (STEP and ifcXML) | 0 | 0 | 0 |
| Rules evaluated during validation | 15,362 | 38,282 | 47,377 |

This test found one gap, now fixed: in IFC4 and IFC4.3, an `IfcRelDefinesByProperties` can relate a set of property sets (`IfcPropertySetDefinitionSet`, a typed SELECT value that holds references). ifcXML now writes and reads it.

### Real files

The 35 files of the buildingSMART certification data sets (10 IFC2x3, 15 IFC4, 10 IFC4.3: buildings, bridges, roads, railways, ports, tunnels and their geometry) are tested on every change:

- read and validated, with the same result at every memory budget (from 1 MiB);
- written as STEP, ifcXML (both encodings) and ifcZIP, and read back with the same instances and values; writing STEP twice gives the same bytes;
- migrated to each of the three versions (105 migrations, 70 of them to another version), and the result validated against its own schema and rules.

The ifcXML reader is also tested with documents in both encodings, including the deviations found in published examples (see [formats](formats.md#ifcxml-iso-10303-28)), and with malformed documents, which give errors and never stop the program.

### Large files

A 450 MiB IFC4 file (237,200 instances, large geometry lists) is read, written and migrated within a 64 MiB memory budget; see [the model runtime](model.md#measurements) for the times.

## Geometry

The geometry engine (see [geometry](geometry.md)) turns the body of every product into triangles. The table counts, for each schema, the geometry entities that can be instantiated, by group, and how many of them the engine handles: meshed into a shape (solids, surfaces, tessellations, mapped items) or used to build one (curves, profiles, placements, topology).

<!-- geometry coverage: start -->
| Group | IFC2x3 TC1 | IFC4 ADD2 TC1 | IFC4.3 ADD2 |
|---|---|---|---|
| Placements and transformations | 10 of 10 (100%) | 10 of 10 (100%) | 12 of 12 (100%) |
| Points and directions | 5 of 5 (100%) | 7 of 7 (100%) | 8 of 8 (100%) |
| Curves | 12 of 12 (100%) | 20 of 20 (100%) | 31 of 31 (100%) |
| Profiles | 22 of 22 (100%) | 21 of 21 (100%) | 22 of 22 (100%) |
| Swept solids | 5 of 5 (100%) | 9 of 9 (100%) | 11 of 11 (100%) |
| CSG, Booleans and half spaces | 12 of 12 (100%) | 12 of 12 (100%) | 12 of 12 (100%) |
| Breps and topology | 17 of 17 (100%) | 20 of 20 (100%) | 20 of 20 (100%) |
| Surfaces | 5 of 5 (100%) | 11 of 11 (100%) | 12 of 12 (100%) |
| Surface models and tessellations | 2 of 2 (100%) | 6 of 6 (100%) | 7 of 7 (100%) |
| Mapped items, sets and styles | 3 of 3 (100%) | 3 of 3 (100%) | 3 of 3 (100%) |
| Drawing and presentation | 33 of 33 (100%) | 12 of 12 (100%) | 12 of 12 (100%) |
| **All geometry** | **126 of 126 (100%)** | **131 of 131 (100%)** | **150 of 150 (100%)** |

Not counted: entities that describe no shape (5 in IFC2x3 TC1, 5 in IFC4 ADD2 TC1, 5 in IFC4.3 ADD2: a bare profile, vertex, loop or path, a set of curves only).
<!-- geometry coverage: end -->

How it is verified:

- `crates/ifcforge-geometry/coverage.tsv` lists every geometry entity of the three schemas and what the engine does with it. A test reads the three schemas and fails if an entity is missing from the list, and writes the table above from it.
- Every entity counted as handled appears in a test file of `crates/ifcforge-geometry/tests/data`, where the tests check the volume, the area or the position of the shape it gives against the exact value (`entities.ifc` and `entities-2x3.ifc` hold one product for each entity no other test file has). The test fails if one is missing.
- On real files: 371 public IFC files (54,975 products with a body, IFC2x3, IFC4 and IFC4.3) were meshed and compared product by product with IfcOpenShell 0.8.4. 99.4% have the same volume, area and bounds; each kind of difference in the other 0.6% was traced to the source data (see [geometry](geometry.md#comparison-with-ifcopenshell)).

## buildingSMART validation rules

The normative rules of the buildingSMART Validation Service ([ifc-gherkin-rules](https://github.com/buildingSMART/ifc-gherkin-rules), MIT license) run natively in every application: the rules themselves are embedded unchanged, and ifcforge implements each of their steps. Every rule comes with test files named after the outcome the validation service gives (`pass-`, `fail-`, `na-`); a test runs each file with its rule on every change. See [the rules](rules.md) for every rule.

<!-- rules coverage: start -->
| | Rules | Test files with the expected outcome |
|---|---|---|
| Run natively | 97 of 97 enabled rules | 753 of 753 (100%) |
| Every test file of the rule as expected | 97 of 97 rules with test files | |

Every rule gives the outcome of the validation service on every one of its test files.
<!-- rules coverage: end -->

The rules on coordinate reference systems (`GRF004`, `GRF005`, `GRF007`) read the EPSG Geodetic Parameter Dataset built into `ifcforge-crs`, the same dataset the validation service reads through pyproj.

## From your code: C, Python, .NET, JavaScript

Every operation is available in the C API and in the three bindings, which wrap it without dependencies (see [bindings](bindings.md)):

| | C API | Python | .NET | JavaScript |
|---|---|---|---|---|
| Open STEP, ifcXML, ifcZIP (recognized from the content) | ✅ | ✅ | ✅ | ✅ |
| Open from | path, bytes, host reader | path, bytes, file object | path, bytes, stream | path, bytes, `File`, `Blob` |
| Read with a memory budget, spilling to disk | ✅ any store | ✅ file | ✅ stream | ✅ file in Node, OPFS in browsers |
| Navigate: instances by type, attributes, inverse references, aggregates | ✅ | ✅ | ✅ | ✅ |
| The schema as data | ✅ | ✅ | ✅ | ✅ |
| Edit: set, unset, create, delete with references | ✅ | ✅ | ✅ | ✅ |
| Transactions and read-only access | ✅ | ✅ | ✅ | ✅ |
| Create a model from nothing | ✅ | ✅ | ✅ | ✅ |
| Validate every rule of the schema | ✅ | ✅ | ✅ | ✅ |
| Write STEP, ifcXML (both encodings), ifcZIP | ✅ | ✅ | ✅ | ✅ |
| Write streamed, a piece at a time | ✅ | ✅ | ✅ | ✅ |
| Migrate between versions, with the report | ✅ | ✅ | ✅ | ✅ |
| Geometry: meshes per product, streamed, with colours; GLB and OBJ; textures | ✅ | ✅ | ✅ | ✅ |
| Georeferencing: map conversion and CRS | ✅ | ✅ | ✅ | ✅ |
| Authoring: project, elements, extrusions, meshes, openings, colours, property sets, georeferencing | ✅ | ✅ | ✅ | ✅ |
| Geometry from primitives: CSG primitives, revolutions, sweeps, pipes, curves, NURBS curves and surfaces, faceted and advanced breps, transforms, mapped instances, Booleans, clipping, measures | ✅ | ✅ | ✅ | ✅ |
| Mesh Booleans: difference, union, intersection | ✅ | ✅ | ✅ | ✅ |
| EPSG: CRS at a place, map coordinates and latitude/longitude, map conversion | ✅ | ✅ | ✅ | ✅ |

## Migration between versions

Migration converts every instance using the two schemas and the built-in tables between versions (see [the model runtime](model.md#migrating-between-schema-versions)). It is not lossless in every direction, because the versions do not hold the same information; the report says exactly what changed, for which entity and attribute, how many times, and gives example instances.

| From \ To | IFC2x3 | IFC4 | IFC4.3 |
|---|---|---|---|
| **IFC2x3** | | nothing lost (10 of 10 samples): IFC2x3 constructs are converted (dates, material and profile properties, classification notations) | nothing lost (10 of 10), through IFC4 |
| **IFC4** | losses where IFC2x3 has no equivalent (14 of 15 samples; one has none): new entities become their nearest supertype or a proxy (name kept in `ObjectType`), new attributes are dropped; tessellated geometry becomes faceted breps | | nothing lost (15 of 15): renamed entities and attributes are converted |
| **IFC4.3** | the IFC4 losses, plus infrastructure (alignments, railways, roads, bridges) generalized (10 of 10 samples) | infrastructure entities and attributes that IFC4 lacks are generalized or dropped (9 of 10 samples; one has none) | |

Every sample migrates into a model that is valid against the target schema and its rules, except one IFC4 road migrated to IFC4.3, which IFC4.3 rejects because its surface features are not attached to an element; the file does not say which element they belong to, and the report says so.

The result also meets what the target version requires beyond its schema: what it deprecates (buildingSMART rule IFC102) and its standard property sets (PSE001) follow the target version, and a conversion adds no failure of the buildingSMART rules to those of its source. The four Duplex models of buildingSMART (IFC2x3, 790,000 instances), each and federated, are converted to IFC4, IFC4.3 and IFC2x and back to check it (see [the model runtime](model.md#migrating-between-schema-versions)).

## Limits of the formats

These come from the formats, not from ifcforge, and none of them concerns valid IFC2x3, IFC4 or IFC4.3 data:

- **ifcXML cannot hold complex instances** (`#1 = (A(...) B(...))`): none of the three schemas allows them (no `ANDOR` subtypes), so no valid IFC file has them. STEP holds them.
- **XML 1.0 cannot hold control characters** (U+0001 to U+001F except tab, line feed and carriage return), which STEP strings can hold; writing such a string as ifcXML is refused with a clear error.
- **NaN and infinity** are not IFC values; writing them is refused in every format.
- **ifcXML numbers instances in document order**: the instance names (`#123`) of a STEP file are not kept through ifcXML, but every reference is.
- **ifcXML namespaces do not name an addendum**: a document in the IFC4 namespace is read as IFC4 ADD2 TC1. ifcforge writes the official namespace for IFC2x3, IFC4 and IFC4.3, and `.../IFC/RELEASE/<FILE_SCHEMA name>` for releases that have none, so that its own files are read back with the exact release.
- **IFC2x ifcXML 1** (2001) is not read.

## Other releases

The 27 other releases that a file can name in `FILE_SCHEMA` (`IFC151`, `IFC20`, `IFC2X_FINAL`, `IFC2X2_FINAL`, `IFC2X2_PLATFORM`, `IFC2X3G_ALPHA`, `IFC2X3GE_ALPHA`, the `IFC2X4` alphas, betas and release candidates, `IFC4RC4`, `IFC4_ADD1`, `IFC4_ADD2`, `IFC4X1`, `IFC_ALIGNMENTEXTENSION`, `IFC4X2`, the `IFC4X3` release candidates, `IFC4X3_ADD2_DEV_20260526`, `IFC4X4_PREVIEW_20261126` and `IFC4X4`) pass the same test: every entity, attribute, enumeration item and SELECT member, written and read back with no difference in STEP, ifcXML and ifcZIP. They are read and validated like the official versions; migration with tables is between the five generations (IFC2x2, IFC2x3, IFC4, IFC4.3, IFC4.4), and within a generation the schemas suffice.

## IFC5 (IFCX)

IFCX, the JSON format of the IFC5 development (alpha), is written from any IFC model and read into IFC4.3 models, layers included: every sample written and checked against its own schemas, written files read back into valid models with every product in place, and the buildingSMART examples read into models that pass every check. See [IFC5 (IFCX)](ifcx.md).

## Not covered

- **ifcJSON, ifcOWL (RDF) and HDF5**: not official buildingSMART formats for exchange; not read or written.
