# The reading and validation report

Every application of ifcforge (console on macOS, Windows and Linux, and the web application) produces the same report for a file, in two forms:

- `<file name>.report.html`: a self-contained page to read in any browser (no external resources, light and dark themes);
- `<file name>.report.json`: the same content for programs (format described below).

The report says what was read, which schema the file was validated against (with its exact release), every check with what it covered or why it did not apply, every rule of the schema, the problems found, and a verdict.

## Verdict

| `result.outcome` | Shown as | Meaning |
|---|---|---|
| `valid` | VALID | The file was read and checked against its schema; no error was found. Warnings may be present (`result.warnings`). |
| `invalid` | INVALID | Errors were found: syntax, instances against the schema, or rules. |
| `read_only` | READ, NOT VALIDATED | The file was read but could not be validated: its schema is unknown or its EXPRESS text is not available. |
| `unreadable` | UNREADABLE | The file could not be read (not STEP, ifcXML or ZIP; damaged archive; fatal error). |

`result.summary` explains the verdict in one sentence; `result.errors` and `result.warnings` count everything found.

## Check statuses

| Status | Meaning |
|---|---|
| `passed` | Performed, nothing wrong found. |
| `failed` | Performed, errors found. |
| `warnings` | Performed, only warnings found (or part of it could not be done within the memory budget). |
| `not_applicable` | Does not concern this file; the note says why (for example "the file is not a ZIP archive", "no instances of IfcWall in the file"). |
| `not_performed` | Concerns the file but was not done: disabled by an option, or an earlier step failed (the note says which). |

## Checks

Checks appear in the order performed. Each has a stable `id`, a `name`, a `description` of what it verifies and against which standard, what it covered (`checked` and `unit`), its `errors` and `warnings`, and a `note`.

| `id` | Check | What it verifies |
|---|---|---|
| `container.zip` | ZIP container (ifcZIP) | The central directory (ZIP64 included); one IFC entry is chosen and decompressed (stored or DEFLATE); its data matches the CRC-32 and size of the directory. |
| `xml.transcode` | ifcXML document (ISO 10303-28) | The XML is well formed, and every element maps to the entity instances and attribute values of the schema; the equivalent STEP data then goes through every check below. |
| `step.syntax` | STEP syntax (ISO 10303-21) | Markers, sections, statements, instance names, comments, strings and binaries (all editions). |
| `step.header` | Header section | FILE_DESCRIPTION, FILE_NAME and FILE_SCHEMA are present. |
| `step.edition3` | Edition 3 sections | ANCHOR, REFERENCE, SIGNATURE and multiple DATA sections, with references resolved. |
| `schema.identify` | Schema identification | The schema named by the file is a registered IFC release; its EXPRESS text matches its SHA-256 and compiles. Warns when the named schema was never published and the closest one is used. |
| `schema.instances` | Instances against the schema | Every instance: known and instantiable type, attribute count, `$` and `*` where allowed, value kinds, enumerations, SELECT members, aggregate sizes, widths, references to existing instances of a compatible type. |
| `schema.complex` | Complex instances | Partial entities in order, forming a combination allowed by the subtype constraints. |
| `rules.where` | WHERE rules | The domain rules of entities and defined types, on every instance and value they apply to. |
| `rules.unique` | UNIQUE rules | Uniqueness across all instances of the entity and its subtypes. |
| `rules.inverse` | Inverse attribute cardinalities | How many instances reference each instance through an inverse attribute. |
| `rules.aggregates` | Unique aggregate elements | No equal elements in SET and `... OF UNIQUE` aggregates. |
| `rules.derived` | Derived attribute values | Every derived attribute is evaluated and its value conforms to its type. |
| `rules.bounds` | Bounds depending on values | Aggregate bounds and widths computed from other attributes. |
| `rules.global` | Global rules | The RULE declarations, on the extents of their entities. |
| `buildingsmart.rules` | buildingSMART rules | The normative rules of the buildingSMART Validation Service (IFC files only); see [below](#buildingsmart-rules). |
| `geometry` | Geometry | The body of every product meshed by the geometry engine (IFC files only); see [below](#geometry). It does not change the verdict. |

A rule fails only when it evaluates to FALSE; UNKNOWN satisfies it (ISO 10303-11). A rule that cannot be evaluated (for example a function that does not terminate within the step budget) counts as an error with the reason.

## Rules of the schema

`rules` lists every rule the schema declares, one row each:

| Field | Meaning |
|---|---|
| `kind` | `WHERE`, `UNIQUE`, `INVERSE`, `DERIVE`, `RULE`; `SIZE` and `UNIQUE ELEMENTS` for failures of attribute-level checks |
| `declared_in`, `rule` | Entity, defined type or global rule; the rule label, attribute name or position (`#2`) |
| `status` | `passed`, `failed`, `not_applicable` (nothing in the file it applies to), `not_performed` (not evaluated within the memory budget) |
| `checked` | Instances (entity rules) or values (type rules) it was checked on |
| `violations`, `errors` | How many times it was FALSE, or could not be evaluated |

In the HTML page the table can be filtered by text and narrowed to the rules with problems.

## buildingSMART rules

`buildingsmart` holds the outcome of the normative rules of the buildingSMART Validation Service: every rule with its status, errors and warnings, and the first problems with the instance, what was expected and what was observed. The fields are described in [the rules](rules.md#in-the-report). Their errors make the file invalid and are counted in `result.errors`; their warnings in `result.warnings`.

## Geometry

`geometry` holds what the geometry engine found while meshing the body of every product (see [geometry](geometry.md)). It is about the geometry as written, not about conformance to the schema, so it never changes the verdict.

| Field | Meaning |
|---|---|
| `status`, `note` | `failed` when some body items could not be converted, `warnings` when a result is doubtful, else `passed` (`not_applicable` when no product has a body); the note sums up the products. |
| `products`, `with_body` | Products looked at (openings are cut, spaces left out), and those with a body representation. |
| `converted`, `partly`, `failed` | Products whose every body item was converted, some of them, none. |
| `triangles` | Triangles of all the products. |
| `totals` | Per kind of finding: `kind`, `severity`, `description`, how many `products` and the `count` (items, edges, corners, faces). |
| `findings`, `issues` | How many findings, and the first `options.max_items` of them: the `product` (id, `entity`, `global_id`, `name`), `kind`, `severity`, the representation item or opening concerned (`instance`), `count` and `detail`. |

| `kind` | Severity | Meaning |
|---|---|---|
| `not-converted` | error | A body item that could not be meshed, with the reason (the rest of the product is kept). |
| `empty` | warning | A body item that gave no triangles. |
| `cut-away` | warning | A body item the openings of the element take away whole. |
| `open-mesh` | warning | A solid whose mesh is not closed, with the number of open edges. Face sets count as solids only when they say `Closed`. |
| `no-volume` | warning | A closed solid with no volume (under a cubic millimetre). |
| `negative-volume` | warning | A closed solid facing inward. |
| `gaps-closed` | repair | Corners of faces written a little apart, joined within the precision of the model: the gaps and cracks they left are closed. |
| `duplicate-faces-dropped` | repair | Faces written twice, kept once. |
| `faces-flipped` | repair | Faces written against the sense of their neighbours, turned. |
| `shell-turned-outward` | repair | A closed shell written facing inward, turned outward. |
| `holes-filled` | repair | Flat holes of a closed shell (missing faces), filled. |
| `cutter-snapped` | repair | A Boolean cutter written a little off the faces it is flush with, moved on to them. |
| `opening-left-out` | repair | An opening matching a hole the element already has (both tessellated, differently), not cut again. |

A repair means the file is not quite right, but the shape is. `ifcforge check --no-geometry` skips the section.

## What was read

| Field | Content |
|---|---|
| `input` | File name, size, format, bytes of STEP data actually read (after decompression or transcoding); `converted` for a file checked through a conversion: IFC5 (IFCX), converted to IFC4.3 first, the checks being those of the converted model ([IFCX](ifcx.md#checking)). |
| `container` | For ifcZIP: every entry of the archive (name, method, sizes, CRC-32, encryption), the entry read, and whether its data was intact. |
| `xml` | For ifcXML: root element, namespace, header items, element and instance counts. |
| `header` | The Part 21 header: edition, implementation level, description, name, time stamp, author, organization, preprocessor, originating system, authorization, FILE_SCHEMA. |
| `schema` | The name the file declares, the registered schema used (`id`), its `release` and `status`, how it matched (`exact`, `approximate`, `user`), where its EXPRESS text came from and its SHA-256, and the size of the schema (entities, types, functions, global rules). |
| `content` | Instance count, complex instances, sections, and the instances of every type (`known`: whether the schema defines it). |

## Problems

- `diagnostics`: problems found while reading and checking instances (`severity`, `stage`, `line`, byte `offset`, `instance`, `message`), the first `options.max_items`; `diagnostics_total` counts them all.
- `rule_failures`: the first failed rules (instance, its `line`, kind, rule, attribute, outcome `violated` or `not evaluable`, detail, and a one-line `text`); `rule_failures_total` counts them all.

For ifcXML, instances are numbered `#1`, `#2`, ... in document order (the numbers of the equivalent STEP data), and `line` is where the instance starts in the XML document; `offset` refers to the equivalent STEP data. See [formats](formats.md).

## Run

- `timings`: milliseconds of each step (`decompress`, `transcode`, `read`, `schema`, `validate`, `rules`, `lines`, `buildingSMART rules`, `geometry`).
- `memory`: the budget, the bytes of the instance index in memory, and the bytes written to the spill store (index, decompressed or transcoded data).
- `options`: strict mode, budget, rules, items listed, schema override.
- `tool`: name, version, platform (`console (macos aarch64)`, `web (WebAssembly)`, ...), start time.

`report_format` is the version of this layout; it changes only on incompatible changes.
