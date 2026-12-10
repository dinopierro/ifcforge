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

## Migration between versions

Migration converts every instance using the two schemas and the built-in tables between versions (see [the model runtime](model.md#migrating-between-schema-versions)). It is not lossless in every direction, because the versions do not hold the same information; the report says exactly what changed, for which entity and attribute, how many times, and gives example instances.

| From \ To | IFC2x3 | IFC4 | IFC4.3 |
|---|---|---|---|
| **IFC2x3** | | nothing lost (10 of 10 samples): IFC2x3 constructs are converted (dates, material and profile properties, classification notations) | nothing lost (10 of 10), through IFC4 |
| **IFC4** | losses where IFC2x3 has no equivalent (14 of 15 samples; one has none): new entities become their nearest supertype or a proxy (name kept in `ObjectType`), new attributes are dropped; tessellated geometry becomes faceted breps | | nothing lost (15 of 15): renamed entities and attributes are converted |
| **IFC4.3** | the IFC4 losses, plus infrastructure (alignments, railways, roads, bridges) generalized (10 of 10 samples) | infrastructure entities and attributes that IFC4 lacks are generalized or dropped (9 of 10 samples; one has none) | |

Every sample migrates into a model that is valid against the target schema and its rules, except one IFC4 road migrated to IFC4.3, which IFC4.3 rejects because its surface features are not attached to an element; the file does not say which element they belong to, and the report says so.

## Limits of the formats

These come from the formats, not from ifcforge, and none of them concerns valid IFC2x3, IFC4 or IFC4.3 data:

- **ifcXML cannot hold complex instances** (`#1 = (A(...) B(...))`): none of the three schemas allows them (no `ANDOR` subtypes), so no valid IFC file has them. STEP holds them.
- **XML 1.0 cannot hold control characters** (U+0001 to U+001F except tab, line feed and carriage return), which STEP strings can hold; writing such a string as ifcXML is refused with a clear error.
- **NaN and infinity** are not IFC values; writing them is refused in every format.
- **ifcXML numbers instances in document order**: the instance names (`#123`) of a STEP file are not kept through ifcXML, but every reference is.
- **ifcXML namespaces do not name an addendum**: a document in the IFC4 namespace is read as IFC4 ADD2 TC1. ifcforge writes the official namespace for IFC2x3, IFC4 and IFC4.3, and `.../IFC/RELEASE/<FILE_SCHEMA name>` for releases that have none, so that its own files are read back with the exact release.
- **IFC2x ifcXML 1** (2001) is not read.

## Other releases

The 27 other releases that a file can name in `FILE_SCHEMA` (`IFC151`, `IFC20`, `IFC2X_FINAL`, `IFC2X2_FINAL`, `IFC2X2_PLATFORM`, `IFC2X3G_ALPHA`, `IFC2X3GE_ALPHA`, the `IFC2X4` alphas, betas and release candidates, `IFC4RC4`, `IFC4_ADD1`, `IFC4_ADD2`, `IFC4X1`, `IFC_ALIGNMENTEXTENSION`, `IFC4X2`, the `IFC4X3` release candidates, `IFC4X3_ADD2_DEV_20260526`, `IFC4X4_PREVIEW_20261126` and `IFC4X4`) pass the same test: every entity, attribute, enumeration item and SELECT member, written and read back with no difference in STEP, ifcXML and ifcZIP. They are read and validated like the official versions; migration with tables is between the three official versions, and within a generation the schemas suffice.

## Not covered

- **IFC5 / IFCX**: a new format, not based on EXPRESS; planned separately.
- **ifcJSON, ifcOWL (RDF) and HDF5**: not official buildingSMART formats for exchange; not read or written.
- **Geometry**: shapes are read, validated, written and migrated as data; computing meshes from them is not part of the SDK yet.
