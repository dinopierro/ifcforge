# ifcforge console application

`ifcforge` reads and validates IFC files on macOS, Windows and Linux, and writes a detailed report of everything it read and checked. It handles:

| Format | Extensions | What is read |
|---|---|---|
| STEP physical file (ISO 10303-21, editions 1 to 3) | `.ifc`, `.stp`, `.step`, `.p21` | the file itself |
| ifcXML (ISO 10303-28) | `.ifcXML`, `.xml` | the XML document, mapped to the instances of its IFC schema |
| ifcZIP | `.ifcZIP`, `.zip` | the IFC file inside the ZIP archive (STEP or ifcXML), stored or DEFLATE-compressed |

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
tar xzf ifcforge-0.1.0-macos-universal.tar.gz
cd ifcforge-0.1.0-macos-universal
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

## Other commands

The program also exposes lower-level tools: `ifcforge step info` (header, sections, statistics and speed of a Part 21 file), `ifcforge step check`, `ifcforge step get <file> #<id>` (decode one instance), and the `ifcforge schema` commands. `ifcforge --help` lists them all.
