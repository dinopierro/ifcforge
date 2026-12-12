# buildingSMART validation rules

The buildingSMART Validation Service checks IFC files against normative rules written in Gherkin: implementer agreements, informal propositions and industry practices, published in [ifc-gherkin-rules](https://github.com/buildingSMART/ifc-gherkin-rules). ifcforge runs the same rules natively, in the console, in the web application and from Rust, with no Python and no network access.

## How they run

- The rules are embedded unchanged in `crates/ifcforge-rules/gherkin` (`rules/`, the `.feature` files; `resources/`, the tables they read), with their MIT license. Each rule's own test files are in `gherkin/test/files` and are not part of the build.
- ifcforge implements every step the rules use, in Rust, following what the validation service does (its steps are in Python, on IfcOpenShell): which instances a step selects, how a value is compared, what counts as an error. Where the validation service reads a value in a way that looks unintended, ifcforge reads it the same way, so that both give the same outcome.
- A rule tagged `@disabled` is skipped, as the validation service does. A rule tagged `@industry-practice` gives warnings; the others give errors.
- Geometry steps (self-intersections, continuity of alignment segments, placements along an alignment) use the geometry engine of ifcforge (see [geometry](geometry.md)).
- Two deviations, where the validation service fails on a step and leaves part of a rule unchecked, so that ifcforge runs it as the fix proposed upstream does (`tests/deviations.rs` shows each):
  - 63 rows of the property set tables of IFC2x3 and IFC4 (`pset_definitions.csv`: 34 and 29, among them `Pset_BeamCommon` and `Pset_RoofCommon`) are written with Python literals (`None`) or a missing quote, which the validation service cannot read (it fails on them, so PSE001 does not check those sets). ifcforge reads them repaired and checks the sets; the `note` of the rule names the rows read so.
  - GRP001 (acyclic groups) looks up the exact class of each group in a table that has only `IfcGroup`, so it fails (`KeyError`) on every zone, system and other subtype of `IfcGroup` and checks none of them ([issue 570](https://github.com/buildingSMART/ifc-gherkin-rules/issues/570), [pull request 563](https://github.com/buildingSMART/ifc-gherkin-rules/pull/563)). ifcforge checks every group, stops on a cycle the group is not part of, and the `note` of the rule names the subtypes checked.
- A step that cannot be run on a file (a table the rules do not have for its schema, data that is not embedded) makes its rule *not performed*, with the reason; it never stops the check.

The rules apply to IFC2x3, IFC4 and IFC4.3 files that could be read and validated against their schema.

## In the report

`ifcforge check` (and the *Check* page of the web application) runs the rules after the schema checks; `--no-buildingsmart` skips them. The report gets a check `buildingsmart.rules` and a section `buildingsmart`:

| Field | Meaning |
|---|---|
| `source` | The repository and revision of the rules. |
| `status`, `note` | The status of the section, and the rules that could not be run, with why. |
| `rules` | Every enabled rule: `code`, `name`, `kind` (`implementer-agreement`, `informal-proposition`, `industry-practice`), `version`, `status` (`passed`, `failed`, `warnings`, `not_applicable`, `not_performed`), `errors`, `warnings`, `note`. |
| `outcomes` | The problems found (the first `options.max_items`): `code`, `severity`, `instance` and its `entity`, the `scenario` and `step`, and what was `expected` and `observed`. |
| `totals` | Errors and warnings, all counted. |

Errors of the rules make the file invalid, as they do in the validation service; warnings do not.

## Speed and memory

The rules read the model lazily within the memory budget of the check. Lookups of attributes, types and references are cached, within a fixed size. On an Apple silicon laptop, the 97 enabled rules take 0.1 to 0.2 s on the buildingSMART sample files, and 10 s on a 49 MB file of 785,000 instances. A few rules walk the whole model (references from every product, the topology of every face), so their memory grows with the number of instances (about 32 bytes each). What the rules keep is bounded otherwise: decoded instances by the number of values they hold, within an eighth of the budget, each rule with its own caches, and only the errors the report lists (`--max`), the others counted. A 51 MB IFC4 file of 945,000 instances is checked against them in 23 s with a peak of 174 MB at `--memory 64` and 209 MB at `--memory 256`.

## Conformance

Every test file of the rules is run with its rule on every change (`crates/ifcforge-rules/tests/conformance.rs`): the outcome must be the one its name says. `crates/ifcforge-rules/conformance.tsv` records the files that give it; the test fails if one of them no longer does, so the coverage only grows. A summary is on the [coverage](coverage.md#buildingsmart-validation-rules) page.

<!-- rules table: start -->
| Rule | Name | Kind | Test files | Expected outcome |
|---|---|---|---|---|
| `ALB000` | Alignment layout | implementer-agreement | 2 | ✅ 2 of 2 |
| `ALB002` | Alignment Layout Relationships | implementer-agreement | 10 | ✅ 10 of 10 |
| `ALB003` | Alignment Nesting | implementer-agreement | 2 | ✅ 2 of 2 |
| `ALB004` | Alignment in spatial structure relationships | implementer-agreement | 6 | ✅ 6 of 6 |
| `ALB010` | Alignment Nesting Referents | industry-practice | 5 | ✅ 5 of 5 |
| `ALB012` | Alignment vertical segment radius of curvature | implementer-agreement | 7 | ✅ 7 of 7 |
| `ALB015` | Alignment business logic zero length final segment | implementer-agreement | 4 | ✅ 4 of 4 |
| `ALB021` | Alignment overall agreement of business logic and geometry | implementer-agreement | 13 | ✅ 13 of 13 |
| `ALB022` | Alignment agreement on number of segments | implementer-agreement | 13 | ✅ 13 of 13 |
| `ALB023` | Alignment same segment types in business logic and geometry | implementer-agreement | 11 | ✅ 11 of 11 |
| `ALB030` | Alignment local placement | implementer-agreement | 2 | ✅ 2 of 2 |
| `ALB031` | Alignment Layouts Default Case | implementer-agreement | 12 | ✅ 12 of 12 |
| `ALB032` | Alignment Layouts Reusing Horizontal | implementer-agreement | 8 | ✅ 8 of 8 |
| `ALS000` | Alignment Geometry | implementer-agreement | 2 | ✅ 2 of 2 |
| `ALS004` | Alignment segment shape representation | implementer-agreement | 5 | ✅ 5 of 5 |
| `ALS005` | Alignment shape representation | implementer-agreement | 8 | ✅ 8 of 8 |
| `ALS006` | Alignment horizontal shape representation | implementer-agreement | 4 | ✅ 4 of 4 |
| `ALS007` | Alignment vertical shape representation | implementer-agreement | 4 | ✅ 4 of 4 |
| `ALS008` | Alignment cant shape representation | implementer-agreement | 4 | ✅ 4 of 4 |
| `ALS010` | Alignment segment shape representation has the correct number of items | implementer-agreement | 6 | ✅ 6 of 6 |
| `ALS011` | Alignment segment entity type consistency | implementer-agreement | 6 | ✅ 6 of 6 |
| `ALS012` | Alignment segment start and length attribute types | informal-proposition | 8 | ✅ 8 of 8 |
| `ALS015` | Alignment representation zero length final segment | implementer-agreement | 3 | ✅ 3 of 3 |
| `ALS016` | Alignment horizontal segment geometric continuity | industry-practice | 5 | ✅ 5 of 5 |
| `ALS017` | Alignment vertical segment geometric continuity | industry-practice | 6 | ✅ 6 of 6 |
| `ANN000` | Annotations | implementer-agreement | 2 | ✅ 2 of 2 |
| `ASM000` | Composed elements | implementer-agreement | 3 | ✅ 3 of 3 |
| `AXG000` | Axis Geometry | implementer-agreement | 2 | ✅ 2 of 2 |
| `BBX000` | Bounding Box | implementer-agreement | 2 | ✅ 2 of 2 |
| `BBX001` | Bounding Box Shape Representation | implementer-agreement | 4 | ✅ 4 of 4 |
| `BLT000` | Built Elements | implementer-agreement | 6 | ✅ 6 of 6 |
| `BLT001` | Correct use of operation type attributes for doors | implementer-agreement | 8 | ✅ 8 of 8 |
| `BLT002` | Correct use of partitioning type attributes for windows | implementer-agreement | 6 | ✅ 6 of 6 |
| `BLT003` | Stair decomposition | industry-practice | 21 | ✅ 21 of 21 |
| `BRP002` | Single component in connected faceset | informal-proposition | 9 | ✅ 9 of 9 |
| `BRP003` | Planar faces are planar | informal-proposition | 5 | ✅ 5 of 5 |
| `CLS000` | Classification Association | implementer-agreement | 3 | ✅ 3 of 3 |
| `CTX000` | Presentation colours and textures | implementer-agreement | 6 | ✅ 6 of 6 |
| `DOC000` | Document information | implementer-agreement | 2 | ✅ 2 of 2 |
| `GDP000` | Grid Placement | implementer-agreement | 2 | ✅ 2 of 2 |
| `GEM001` | Closed shell edge usage | informal-proposition | 13 | ✅ 13 of 13 |
| `GEM002` | Space representation | informal-proposition | 11 | ✅ 11 of 11 |
| `GEM003` | Unique Representation Identifier | informal-proposition | 11 | ✅ 11 of 11 |
| `GEM004` | Constraints on representation identifiers | informal-proposition | 22 | ✅ 22 of 22 |
| `GEM011` | Curve segments consistency | implementer-agreement | 6 | ✅ 6 of 6 |
| `GEM051` | Presence of Geometric Context | industry-practice | 10 | ✅ 10 of 10 |
| `GEM052` | Correct geometric subcontexts | industry-practice | 7 | ✅ 7 of 7 |
| `GEM111` | No duplicated points within a polyloop or polyline | implementer-agreement | 8 | ✅ 8 of 8 |
| `GEM112` | No duplicated points within an indexed poly curve | implementer-agreement | 8 | ✅ 8 of 8 |
| `GEM113` | Indexed poly curve arcs must not be defined using colinear points | implementer-agreement | 4 | ✅ 4 of 4 |
| `GRF000` | Georeferencing | implementer-agreement | 4 | ✅ 4 of 4 |
| `GRF001` | Identical coordinate operations | implementer-agreement | 9 | ✅ 9 of 9 |
| `GRF003` | CRS presence with spatial entities | industry-practice | 4 | ✅ 4 of 4 |
| `GRF004` | Valid EPSG prefix in coordinate reference system | implementer-agreement | 20 | ✅ 20 of 20 |
| `GRF005` | CRS unit type differences | industry-practice | 11 | ✅ 11 of 11 |
| `GRF006` | WKT specification for missing EPSG | implementer-agreement | 5 | ✅ 5 of 5 |
| `GRF007` | Valid vertical datum CRS type | implementer-agreement | 15 | ✅ 15 of 15 |
| `GRF008` | Rigid operation units | implementer-agreement | 3 | ✅ 3 of 3 |
| `GRP000` | Groups | implementer-agreement | 2 | ✅ 2 of 2 |
| `GRP001` | Acyclic groups | implementer-agreement | 4 | ✅ 4 of 4 |
| `IFC101` | Only official IFC versions allowed |  | 5 | ✅ 5 of 5 |
| `IFC102` | Absence of deprecated entities | implementer-agreement | 50 | ✅ 50 of 50 |
| `IFC106` | Resource entities should be referenced by rooted entity | industry-practice | 9 | ✅ 9 of 9 |
| `IFC430` | Entities in scope for IFC 4X3 ReferenceView MVD | industry-practice | 3 | ✅ 3 of 3 |
| `IFC431` | Entities in scope for IFC 4X3 Alignment-basedView MVD | industry-practice | 3 | ✅ 3 of 3 |
| `LAY000` | Presentation Layer Assignment | implementer-agreement | 3 | ✅ 3 of 3 |
| `LIP000` | Linear Placement | implementer-agreement | 2 | ✅ 2 of 2 |
| `LIP002` | Linear placement fallback coordinates | industry-practice | 6 | ✅ 6 of 6 |
| `LOP000` | Local placement | implementer-agreement | 3 | ✅ 3 of 3 |
| `MAT000` | Materials | implementer-agreement | 5 | ✅ 5 of 5 |
| `MPD001` | Correct use of RepresentationType and RepresentationIdentifier in the context of IfcMappedItem | implementer-agreement | 5 | ✅ 5 of 5 |
| `OJP000` | Object placement | implementer-agreement | 2 | ✅ 2 of 2 |
| `OJP001` | Relative placement for elements aggregated to another element | implementer-agreement | 3 | ✅ 3 of 3 |
| `OJT001` | Object Predefined Type | implementer-agreement | 11 | ✅ 11 of 11 |
| `PJS000` | Project | implementer-agreement | 2 | ✅ 2 of 2 |
| `PJS001` | Correct conversion based units | implementer-agreement | 26 | ✅ 26 of 26 |
| `PJS002` | Correct elements related to project | implementer-agreement | 5 | ✅ 5 of 5 |
| `PJS003` | Globally Unique Identifiers | implementer-agreement | 9 | ✅ 9 of 9 |
| `PJS101` | Project presence | industry-practice | 4 | ✅ 4 of 4 |
| `POR000` | Port Connectivity and Nesting | implementer-agreement | 3 | ✅ 3 of 3 |
| `PSE001` | Standard properties and property sets validation | implementer-agreement | 45 | ✅ 45 of 45 |
| `PSE002` | Custom properties and property sets validation | industry-practice | 12 | ✅ 12 of 12 |
| `QTY000` | Quantities for Objects | implementer-agreement | 6 | ✅ 6 of 6 |
| `QTY001` | Standard quantities and quantity sets validation | implementer-agreement | 12 | ✅ 12 of 12 |
| `RFT000` | Referents | implementer-agreement | 2 | ✅ 2 of 2 |
| `SPA000` | Spaces Information | implementer-agreement | 3 | ✅ 3 of 3 |
| `SPS001` | Basic spatial structure for buildings | implementer-agreement | 14 | ✅ 14 of 14 |
| `SPS002` | Correct spatial breakdown | implementer-agreement | 14 | ✅ 14 of 14 |
| `SPS003` | Correct containment of assemblies | implementer-agreement | 3 | ✅ 3 of 3 |
| `SPS005` | Simultaneous spatial relationships | implementer-agreement | 6 | ✅ 6 of 6 |
| `SPS007` | Spatial Containment | implementer-agreement | 14 | ✅ 14 of 14 |
| `SPS008` | Spatial Container Representations | industry-practice | 12 | ✅ 12 of 12 |
| `SWE001` | Arbitrary profile boundary no self-intersections | informal-proposition | 25 | ✅ 25 of 25 |
| `SWE002` | Mirroring within IfcDerivedProfileDef shall not be used | informal-proposition | 4 | ✅ 4 of 4 |
| `TAS000` | Tessellated Geometry | implementer-agreement | 2 | ✅ 2 of 2 |
| `VER000` | Versioning and revision control | implementer-agreement | 4 | ✅ 4 of 4 |
| `VRT000` | Virtual Elements | implementer-agreement | 2 | ✅ 2 of 2 |
<!-- rules table: end -->
