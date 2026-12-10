# Testing files on every platform

The console application (macOS, Windows, Linux) and the web application run the same engine and produce the same report for the same file. This page shows how to check files with each one, with different memory budgets, and how to compare the results.

## One file

```bash
ifcforge check model.ifc
```

```powershell
.\ifcforge.exe check C:\models\model.ifc
```

In the web application: open it, drop the file, press **Check**, then **Download report**. See [console](console.md) and [web](web.md).

Each run produces `model.ifc.report.html` (to read) and `model.ifc.report.json` (to compare and process). The [report](report.md) lists everything read, the schema and its exact release, every check performed or not applicable with the reason, every rule of the schema, the problems and the verdict.

## Memory budgets

The budget bounds the memory of the structures that grow with the file; the rest goes to temporary files (OPFS in the browser). The result must not depend on it: only time changes.

```bash
for m in 1024 256 64 16 0; do
  ifcforge check big.ifc --memory $m --json big-$m.json --html big-$m.html -q
done
```

```powershell
foreach ($m in 1024, 256, 64, 16, 0) {
  .\ifcforge.exe check big.ifc --memory $m --json "big-$m.json" --html "big-$m.html" -q
}
```

In the web application, set **Memory budget (MiB)** before each run.

With very small budgets, global rules whose extents do not fit are not evaluated: the check *Global rules* says so with a warning and the rules are listed as `not_performed`.

The script `scripts/check-budgets.sh` (macOS, Linux, Git Bash on Windows) does this for several files and budgets, measures the peak memory, and fails if the verdict or the number of errors changes with the budget:

```bash
scripts/check-budgets.sh ./ifcforge samples/*.ifc
BUDGETS="none 512 64 0" OUT=reports scripts/check-budgets.sh ./ifcforge tower.ifczip
```

## Comparing reports

`scripts/compare-reports.py` compares reports of the same file made on different platforms or with different budgets. Everything must be equal except the run itself (tool, platform, start time, timings, memory and options):

```bash
python3 scripts/compare-reports.py macos/model.ifc.report.json windows/model.ifc.report.json web/model.ifc.report.json
```

It prints `same` or the fields that differ, and exits with status 1 when any report differs.

## Sample files

The buildingSMART certification datasets used by the tests of the repository (35 files, IFC2x3 to IFC4.3) are downloaded by `./scripts/fetch-samples.sh` into `samples/`. Zip one to make an ifcZIP (`zip model.ifczip model.ifc`).

## Automated tests

The repository tests the engine on every push (GitHub Actions):

- `cargo test --workspace`: unit and integration tests, including every sample file at every memory budget, malformed and truncated files, ZIP and DEFLATE decoding, both ifcXML encodings, and every schema of the registry;
- the console application built on macOS and Windows and run on samples with budgets from none to 0 (`scripts/check-budgets.sh`);
- the WebAssembly build of the engine and of the web application.

To run the tests locally:

```bash
./scripts/fetch-schemas.sh && ./scripts/fetch-samples.sh
IFCFORGE_REQUIRE_SCHEMAS=1 IFCFORGE_REQUIRE_SAMPLES=1 cargo test --workspace
```
