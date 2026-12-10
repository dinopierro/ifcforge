Patch release of the ifcforge reading and validation tools: a console application for macOS, Windows and Linux and a web application (WebAssembly), sharing one engine and producing the same report.

## Fixed in 0.1.1

- Web application on iPhone and iPad: tapping the file area now opens the file picker, and `.ifc`, `.ifcXML`, `.ifcZIP` and `.exp` files can be selected (iOS greyed out the extensions it does not know). Touch screens show "Tap to choose a file".
- Release packages: the GitHub Pages artifact (`artifact.tar`) is no longer attached to the release or listed in `SHA256SUMS.txt`.
- Continuous integration: the console checks run again on macOS (`macos-latest`) and Windows (the sample lists keep LF line endings).

## What they do

- Read IFC files in every exchange format: STEP physical files (ISO 10303-21, editions 1 to 3), ifcXML (ISO 10303-28, IFC2x2/IFC2x3 and IFC4/IFC4.3 encodings) and ifcZIP (stored or DEFLATE, ZIP64). Any other STEP file is read too, and validated against its EXPRESS schema when given.
- Identify the exact schema release among every published IFC version (IFC 1.5.1 to the IFC 4.4 previews) and download its EXPRESS text from a pinned URL, verified by SHA-256.
- Validate every instance against the schema and evaluate every rule: WHERE, UNIQUE, inverse cardinalities, unique aggregate elements, derived attributes, bounds depending on values, global rules.
- Work within a memory budget: the structures that grow with the file spill to temporary files (OPFS in the browser), with the same results at any budget.
- Show live progress of every step, never a still screen: percentage, amounts, speed and time left when the total is known, an animated indicator when it is not, and what is being done right now. Write a detailed report (HTML and JSON): everything read, the schema, every check performed or not applicable with the reason, every rule of the schema, the problems with their lines, and the verdict.

## Downloads

| File | System |
|---|---|
| `ifcforge-<version>-macos-universal.tar.gz` | macOS 11 or later, Apple silicon and Intel |
| `ifcforge-<version>-linux-x86_64.tar.gz` | Linux x86-64 (static, any distribution) |
| `ifcforge-<version>-linux-aarch64.tar.gz` | Linux ARM64 (static, any distribution) |
| `ifcforge-<version>-windows-x86_64.zip` | Windows 10 or later, x64 |
| `ifcforge-<version>-web.zip` | The web application, to serve from any static web server |
| `SHA256SUMS.txt` | Checksums of the files above |

The IFC schemas are copyrighted by buildingSMART and are not included: they are downloaded on first use (`curl` is required for the console application) or can be placed in a local folder for offline use.

## Documentation

- [Console application](https://github.com/dinopierro/ifcforge/blob/main/docs/console.md)
- [Web application](https://github.com/dinopierro/ifcforge/blob/main/docs/web.md)
- [The report](https://github.com/dinopierro/ifcforge/blob/main/docs/report.md)
- [Formats](https://github.com/dinopierro/ifcforge/blob/main/docs/formats.md)
- [Testing files on every platform](https://github.com/dinopierro/ifcforge/blob/main/docs/testing.md)

The macOS binary is not notarized: if macOS blocks it, run `xattr -d com.apple.quarantine ifcforge` once.
