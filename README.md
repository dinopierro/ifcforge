# ifcforge

Open-source SDK and toolset for openBIM, built on the buildingSMART standards: IFC 2x3/4/4.3 parsing, authoring and validation, IDS checking, BCF issue management, bSDD integration and model querying, diffing and conversion. Built to go from the file to production workflows.

> ⚠️ **Status: early development.** APIs are not stable yet.

## Goals

ifcforge aims to cover the openBIM standards published by [buildingSMART International](https://www.buildingsmart.org/):

| Standard | Scope | Status |
|---|---|---|
| **IFC 2x3 / IFC 4 / IFC 4.3** (ISO 16739-1:2024) | Parse, author, validate STEP (`.ifc`), XML (`.ifcXML`) and zipped (`.ifcZIP`) models | Planned |
| **IDS 1.0** | Information Delivery Specification: author and check requirements | Planned |
| **BCF 2.1 / 3.0** | BIM Collaboration Format: file-based (`.bcfzip`) and BCF API | Planned |
| **bSDD** | buildingSMART Data Dictionary: lookup and classification | Planned |
| **MVD** | Model View Definitions: conformance checking | Planned |
| **IFC5** | Next-generation IFC (in development at buildingSMART) | Tracking |

## License

ifcforge is **dual-licensed**:

- **Open source:** [GNU Affero General Public License v3.0 only](LICENSE) (`AGPL-3.0-only`).
  You can use, modify and redistribute it freely, provided that any software that includes it, or any network service built on it, is also released under the AGPL-3.0, with its complete source code.
- **Commercial:** if you want to use ifcforge in proprietary software, in a closed-source SaaS, or otherwise without the obligations of the AGPL, you need a **commercial license**. See [COMMERCIAL-LICENSE.md](COMMERCIAL-LICENSE.md).

```
SPDX-License-Identifier: AGPL-3.0-only
Copyright (C) 2026 Dino Pierro
```

## Contributing

Contributions are welcome! Before your first pull request can be merged you will be asked to sign the [Contributor License Agreement](CLA.md); a bot will guide you through it in the pull request. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Disclaimer

IFC, IDS, BCF and bSDD are standards of buildingSMART International. ifcforge is an independent project and is not affiliated with or endorsed by buildingSMART International.
