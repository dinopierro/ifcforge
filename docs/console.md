# ifcforge console application

`ifcforge` reads, validates and converts IFC files on macOS, Windows and Linux, and writes a detailed report of everything it read, checked or changed. It handles:

| Format | Extensions | What is read |
|---|---|---|
| STEP physical file (ISO 10303-21, editions 1 to 3) | `.ifc`, `.stp`, `.step`, `.p21` | the file itself |
| ifcXML (ISO 10303-28) | `.ifcXML`, `.xml` | the XML document, mapped to the instances of its IFC schema |
| ifcZIP | `.ifcZIP`, `.zip` | the IFC file inside the ZIP archive (STEP or ifcXML), stored or DEFLATE-compressed |
| IFC5 (IFCX, alpha) | `.ifcx` | converted to IFC4.3 first, the converted model being checked; the report says so ([IFCX](ifcx.md#checking)) |

Any STEP file can be read; it is validated when its schema is a registered IFC release (IFC 1.5.1 to IFC 4.4 previews) or when you give its EXPRESS schema with `--schema file.exp`.

## Install

Download the archive for your system from the [latest release](https://github.com/dinopierro/ifcforge/releases/latest):

| System | File | Notes |
|---|---|---|
| macOS (Apple silicon and Intel) | `ifcforge-<version>-macos-universal.tar.gz` | one universal binary |
| Linux x86_64 | `ifcforge-<version>-linux-x86_64.tar.gz` | static binary, any distribution |
| Linux ARM64 | `ifcforge-<version>-linux-aarch64.tar.gz` | static binary, any distribution |
| Windows x86_64 | `ifcforge-<version>-windows-x86_64.zip` | `ifcforge.exe` |

`SHA256SUMS.txt` in the release lists the checksum of every file.

Extract the archive and run the program from a terminal (Terminal on macOS, PowerShell or Command Prompt on Windows):

```bash
tar xzf ifcforge-0.6.3-macos-universal.tar.gz
cd ifcforge-0.6.3-macos-universal
./ifcforge --version
```

The binaries are not signed yet:

- **macOS**: if the system refuses to open `ifcforge` because it comes from the internet, remove the quarantine flag once: `xattr -d com.apple.quarantine ifcforge`.
- **Windows**: if SmartScreen warns about an unknown publisher, choose *More info* then *Run anyway*, or unblock the file in its *Properties*.

To build from source instead (Rust 1.85 or later): `cargo build --release -p ifcforge-cli`; the program is `target/release/ifcforge`.

## Check a file

```bash
ifcforge check model.ifc
```

### Progress

While it works, the program never leaves the terminal still. On standard error it keeps one live line, redrawn ten times a second, for the step in progress:

```text
⠼ evaluating rules       ██████████░░░░░░░░░░   49.2%  983,040 / 2,000,003 instances  4.4 s  223,802/s  ~4.5 s left
```

- a spinner that turns as long as the program is running, even inside a long step;
- a bar, the percentage, the amount done and the total (bytes, instances or rules), the elapsed time, the speed and the estimated time left, whenever the total is known;
- a bouncing bar instead, with the elapsed time, when the total cannot be known in advance (for example while asking a server for the size of a schema);
- what is being done right now: the ZIP entry being decompressed, the pass of the reference index (`pass 3: counting the references to each instance`), the global rule being evaluated, the schema being downloaded.

The steps are: identifying the file, decompressing (ifcZIP), downloading the schema (first use only), loading and compiling the schema, transcoding ifcXML (two passes), reading, checking instances, evaluating rules (with indexing references nested in it), comparing UNIQUE values, evaluating global rules, locating lines, writing the report. Each finished step leaves a line with its amount, time and speed:

```text
  ✓ decompressing            18.4 MiB in 0.3 s (64.2 MiB/s)
  ✓ checking instances       2,000,003 instances in 0.8 s
```

When standard error is not a terminal (a log file, CI), the program writes plain lines instead: `> step (total)` when a step starts, a status line every 5 seconds for a long step, and `✓ step ...` when it ends. Set `IFCFORGE_ASCII=1` to draw with ASCII characters only (the default on Windows consoles); `COLUMNS` sets the width of the live line.

Then the program prints a summary on standard output:

```text
file      model.ifc (92542 bytes, STEP (ISO 10303-21))
schema    IFC2X3 -> IFC2X3_TC1 (IFC2x3 TC1, exact)
content   2046 instances, 62 types
  [not applicable] ZIP container (ifcZIP): 0  - the file is not a ZIP archive
  [not applicable] ifcXML document (ISO 10303-28): 0  - the data is STEP (ISO 10303-21), not ifcXML
  [passed        ] STEP syntax (ISO 10303-21): 92542 bytes
  [passed        ] Header section: 3 entities
  [not applicable] Edition 3 sections: 0  - the file has a single DATA section and no ANCHOR, REFERENCE or SIGNATURE section
  [passed        ] Schema identification: 1 schema - 1 known defects of the published schema accepted in lenient mode
  [passed        ] Instances against the schema: 2046 instances
  [not applicable] Complex instances: 0  - the file has no complex instance
  [passed        ] WHERE rules: 2607 evaluations
  [passed        ] UNIQUE rules: 89 evaluations
  [passed        ] Inverse attribute cardinalities: 2037 evaluations
  [passed        ] Unique aggregate elements: 828 evaluations
  [passed        ] Derived attribute values: 745 evaluations
  [passed        ] Bounds depending on values: 21 evaluations
  [passed        ] Global rules: 2 evaluations
result    VALID - the file conforms to its schema: no error, no warning
report    ./model.ifc.report.json and ./model.ifc.report.html
time      0.04 s
```

When problems are found, the first 20 are printed with their line, and all of them are in the report.

The detailed report is written next to where you run the program: `<file name>.report.json` (for programs) and `<file name>.report.html` (open it in any browser). Both describe everything that was read and every check, with what it covered or why it did not apply; see [the report](report.md).

## Options

| Option | Meaning |
|---|---|
| `--memory <MiB>` | Memory budget: the structures that grow with the file (instance index, reverse references, UNIQUE hashes, rule extents, decompressed data) keep about this many MiB in memory and spill the rest to temporary files. Without it, there is no limit. `--memory 0` spills everything. Results are the same with any budget; only time changes. |
| `--strict` | Stop at the first deviation from ISO 10303-21 instead of reporting it and reading on. |
| `--no-rules` | Do not evaluate the rules of the schema (reading and instance checks only). |
| `--no-buildingsmart` | Do not run the normative rules of the buildingSMART Validation Service (see [the rules](rules.md)). |
| `--no-geometry` | Do not mesh the body of every product for the geometry section of the report. |
| `--schema <ID or file.exp>` | Validate against this schema instead of the one the file declares: a registered id (see `ifcforge schema list`) or an EXPRESS file. |
| `--schemas <DIR>` | Where the EXPRESS schemas are kept (see below). |
| `--offline` | Never download a schema; fail the schema step if it is not already there. |
| `--out <DIR>` | Directory of the reports (default: the current directory). |
| `--json <PATH>`, `--html <PATH>` | Exact paths of the reports. |
| `--no-report` | Do not write the reports. |
| `--max <N>` | Problems listed at most per list in the reports (default 1000; all are counted). |
| `--quiet`, `-q` | Print nothing; only the exit status and the reports. |

Exit status: `0` the file is valid, `1` it is invalid, `2` it could not be read or could not be validated (unknown schema, schema not available), `3` invalid arguments.

## Schemas

The EXPRESS schemas of IFC are published by buildingSMART and are not redistributed with ifcforge. The first time a file needs one, `ifcforge` downloads it from its pinned URL on GitHub with `curl` (included in macOS, Windows 10 and later, and Linux distributions), checks its SHA-256 against the registry, and keeps it for later runs:

| System | Default directory |
|---|---|
| macOS | `~/Library/Caches/ifcforge/schemas` |
| Linux | `$XDG_CACHE_HOME/ifcforge/schemas`, else `~/.cache/ifcforge/schemas` |
| Windows | `%LOCALAPPDATA%\ifcforge\schemas` |

A `schemas` directory in the current directory, or the `IFCFORGE_SCHEMAS` environment variable, takes precedence; `--schemas` overrides both. On a computer without internet access, copy the `.exp` files there (named `<id>.exp`, for example `IFC4X3_ADD2.exp`) and use `--offline`.

`ifcforge schema list` shows every registered release and which are present; `ifcforge schema resolve IFC4` shows which schema reads files declaring `FILE_SCHEMA(('IFC4'))`.

## Examples

```bash
# An ifcZIP, with at most 256 MiB of memory, reports in ./reports
ifcforge check tower.ifczip --memory 256 --out reports

# Only syntax and instance checks, strict reading
ifcforge check model.ifc --strict --no-rules

# A STEP file of another schema, validated against its EXPRESS file
ifcforge check part.stp --schema ap242.exp

# In a script: the exit status says whether the file is valid
ifcforge check model.ifc --quiet && echo valid
```

On Windows, in PowerShell:

```powershell
.\ifcforge.exe check C:\models\tower.ifc --memory 512 --out C:\reports
if ($LASTEXITCODE -eq 0) { "valid" } else { "not valid" }
```

## Convert a file

```bash
ifcforge convert house.ifc house.ifcZIP
ifcforge convert house.ifcZIP house.ifcXML --memory 256
ifcforge convert old.ifcXML new.ifc --validate
ifcforge convert house.ifc house.zip --format ifczip-xml
```

To and from IFC5 (IFCX, alpha):

```bash
ifcforge convert house.ifc house.ifcx                          # any IFC version to IFC5
ifcforge convert house.ifcx house.ifc --validate               # IFC5 to IFC4.3
ifcforge convert house.ifcx house-ifc4.ifc --schema IFC4       # IFC5 to IFC4 (or IFC2X3, ...)
ifcforge convert base.ifcx house.ifc --layer changes.ifcx      # with IFCX layers over it
ifcforge check house.ifcx                                      # checked as IFC4.3
```

`convert` reads a file in any format and writes it in the format given by `--format` (`step`, `ifcxml`, `ifcxml-2x3`, `ifczip`, `ifczip-xml`, `ifcx`) or by the extension of the output (`.ifc`, `.ifcXML`, `.ifcZIP`, `.ifcx`), showing the progress of reading and writing. IFCX (IFC5, alpha) follows IFC4.3: models of earlier versions are migrated to IFC4.3 first, with the report; an IFCX input is read into an IFC4.3 model, with `--layer more.ifcx` (repeatable) for layers over it (see [IFC5 (IFCX)](ifcx.md)). Instances that are not changed are copied as they were read; ifcXML uses the encoding of the schema (IFC2x3 or IFC4). The output is written to `<output>.part` and renamed when complete, so an interrupted conversion never leaves a truncated file. `--validate` also checks the instances and the rules (the exit status is then 1 for an invalid model, which is written anyway); `--memory`, `--strict`, `--schemas` and `--offline` work as for `check`.

On an Apple silicon laptop, a 450 MiB STEP file (237,200 instances) converts to ifcZIP in 8.4 s (77 MiB), to ifcXML in 7.0 s and to STEP in 0.5 s, with a peak of about 21 MB of memory at any budget; converting the ifcZIP back to STEP gives the same bytes.

## Convert to another schema version

```bash
ifcforge convert house-ifc2x3.ifc house-ifc4.ifc --schema IFC4
ifcforge convert bridge.ifc bridge-2x3.ifcZIP --schema IFC2X3 --validate --memory 256
ifcforge convert house.ifc house-43.ifc --schema IFC4X3_ADD2 --report reports
ifcforge schema diff IFC4X3_ADD2 IFC4_ADD2_TC1
```

`--schema` migrates the model to another IFC version (`IFC2X3`, `IFC4`, `IFC4X3`, `IFC2X2`, `IFC4X4`, or any registry id: every version from IFC 1.5.1 to the IFC4.4 previews) while converting it, in any output format. Every instance is converted using the two schemas and the built-in migration tables between generations (see [the model runtime](model.md#migrating-between-schema-versions)); `--no-tables` uses the schemas only. The schemas needed are downloaded as for `check`.

The console shows the progress of each step, then the verdict (nothing changed, nothing lost, or some information could not be carried over) and the changes that lose information, for example:

```
migration IFC4X3_ADD2 -> IFC2X3: some information could not be carried over
  IFC4X3_ADD2 -> IFC4 (table IFC4X3-IFC4): 726 instances read, 726 written (0 created), 0 removed
  IFC4 -> IFC2X3 (table IFC4-IFC2X3): 726 instances read, 5684 written (4965 created), 7 removed
  19 changes losing information (97 occurrences), 24 other changes
    EntityGeneralized IfcTrackElement: IfcTrackElement -> IfcBuildingElementProxy (66x, e.g. #110 #126 #134 #142 #150)
    EntityFallback IfcRailway.IfcFacility: IfcRailway -> IfcBuilding (2x, e.g. #43 #388)
    EnumReplaced IfcBuildingElementProxyType.PredefinedType: RAIL -> USERDEFINED (1x, e.g. #60)
```

The full report goes to `<output name>.migration.html` and `<output name>.migration.json`, next to the output or in the directory given by `--report` (`--no-report`: none). It lists every change by entity and attribute (renamed, generalized, removed, attributes dropped or renamed, values whose type changed, enumeration items replaced, values converted, defaults applied, instances created), with counts, example instance ids and an explanation, and, with `--validate`, the validation of the result.

`ifcforge schema diff <FROM> <TO>` prints what a migration between two schemas changes, from the schemas alone, marking with `LOSS` what loses information.

## Federate models

```bash
ifcforge federate arch.ifc struct.ifc mep.ifc -o project.ifc
ifcforge federate arch.ifc mep-2x3.ifc -o project.ifcZIP --spatial name --elements position --tolerance 0.005
ifcforge federate a.ifc b.ifc -o ab.ifc --spatial separate --elements keep --report ab.json --validate
```

`federate` merges several models of one project into one file, the first being the base: its project, units and contexts are kept, and the other models are migrated to its schema and converted to its units. `--spatial` says when sites, buildings, storeys and spaces are the same:

- `separate`: never;
- `globalid` (the default): with the same `GlobalId`;
- `name`: also with the same class and name under the same parent, storeys at the same elevation.

`--elements` says the same of elements:

- `keep`: never;
- `globalid` (the default): with the same `GlobalId`;
- `position`: also with the same class and name at the same place, within `--tolerance` metres (0.01);
- `shape`: also with the same class and geometry, whatever the name and `GlobalId`: the same bounds within the tolerance and the same volume within 2 %.

What is the same is written once and gets the data of each model. The console shows, per model, what was merged and added:

```
federated 3 models (IFC4, spatial name, elements globalid)
  4.0.2.1__Simple-Scene__Building-Architecture.ifc: 371 instances, merged 0 spatial, 0 elements, 0 types; 0 properties and 0 sets added; 0 GlobalIds renewed
  4.0.2.1__Simple-Scene__Building-Structural.ifc: 339 instances, merged 4 spatial, 4 elements, 4 types; 0 properties and 0 sets added; 2 GlobalIds renewed
  4.0.2.1__Simple-Scene__Building-Hvac.ifc: 152 instances, merged 4 spatial, 3 elements, 3 types; 0 properties and 0 sets added; 1 GlobalIds renewed
written   project.ifc (665 instances, 246.5 KiB)
```

The output format comes from its extension, as for `convert`. `--report` writes the full report as JSON; `--validate`, `--memory`, `--schemas` and `--offline` work as for `convert`. See [federation](federation.md) for what is merged and how.

## Geometry

```bash
ifcforge geometry house.ifc house.glb
ifcforge geometry bridge.ifcZIP bridge.obj --coordinates project --tolerance 5
ifcforge geometry site.ifc --info
```

`geometry` computes the shape of every product and writes it as glTF binary (`.glb`: a node per product, y up, ready for any glTF viewer) or Wavefront OBJ (`.obj` and its `.mtl`, z up, full precision). Openings are cut from the elements that host them (`--no-openings`: not), and spaces are left out (`--spaces`: included). Annotations, grids, texts, hatching and lights are drawn too: lines as line primitives, texts and lights as nodes in GLB, lines only in OBJ (`--no-drawings`: not drawn).

When the file is georeferenced, the output is in map coordinates: the conversion to the CRS (scale, rotation and offsets) is applied to every product. `--coordinates project` keeps project coordinates. `--info` prints the units, the CRS, the offsets, rotation and scale, and the site, for example:

```
units     length MILLIMETRE (0.001 m), angle RADIAN (1 rad)
georef    MapConversion (#20)
crs       EPSG:32760 (EPSG:32760 - WGS 84 / UTM zone 60S)
datum     WGS 84
offsets   eastings 729013.3488297004 m, northings 9063992.684697364 m, height 1.3000000000000018 m
rotation  60.000000000° anticlockwise from grid east, scale 0.001
```

`--tolerance` is the largest distance between a curve and its chords, in millimetres (default 1). `--memory`, `--schemas` and `--offline` work as for `check`. The output is written to `<output>.part` and renamed when complete, so an interrupted run never leaves a truncated file. The exit status is 0 when written, 1 when written but some items could not be meshed (listed), 2 when nothing was written and 3 for a usage error. What is read and how coordinates are computed is in [geometry](geometry.md).

## Coordinate reference systems

```bash
ifcforge crs info EPSG:25832
ifcforge crs find 45.0703 7.6869
ifcforge crs to-latlon EPSG:3003 1396659.856 4991618.230
ifcforge crs to-map EPSG:25832 45.0703 7.6869
ifcforge crs map-conversion EPSG:7415 52.3731 4.8922 --height 2.5 --true-north 12 --unit mm
```

`crs` works with the coordinate reference systems of the EPSG Dataset built into ifcforge: `info` describes a CRS, `find` lists the projected CRS usable at a latitude and longitude (WGS 84), `to-latlon` and `to-map` convert between map coordinates and WGS 84, and `map-conversion` writes the `IfcProjectedCRS`, `IfcMapConversion` and `IfcSite` attributes that place a project's origin at a site. Everything is in [coordinate reference systems](crs.md).

## Other commands

The program also exposes lower-level tools: `ifcforge step info` (header, sections, statistics and speed of a Part 21 file), `ifcforge step check`, `ifcforge step get <file> #<id>` (decode one instance), and the `ifcforge schema` commands. `ifcforge --help` lists them all.
