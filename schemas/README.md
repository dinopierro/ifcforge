# Schemas

ifcforge reads IFC files of every version whose EXPRESS schema has been published, from IFC 1.5.1 (1998) to the IFC 4.4 previews, including alphas, betas, release candidates and addenda released before today's official versions.

The schemas are copyright of buildingSMART International (formerly IAI) and are **not redistributed** in this repository. Download them with:

```bash
./scripts/fetch-schemas.sh              # all 34 schemas
./scripts/fetch-schemas.sh --current    # only the current official releases
./scripts/fetch-schemas.sh IFC4X1 IFC4X2
```

The list lives in [`crates/ifcforge-schema/schemas.tsv`](../crates/ifcforge-schema/schemas.tsv), the single source of truth shared by the script and the `ifcforge_schema::registry` module. Every file is downloaded from a pinned URL and verified against its SHA-256 checksum, then saved as `schemas/<id>.exp`.

```bash
ifcforge schema list                   # what is known and what is downloaded
ifcforge schema resolve IFC2X3         # which schema reads FILE_SCHEMA(('IFC2X3'))
ifcforge schema compile-all            # compile every downloaded schema into schemas/ir/
```

## Registry

| Id | EXPRESS schema | Release | Status | Reads `FILE_SCHEMA` | Source |
|---|---|---|---|---|---|
| `IFC151` | `Ifc151` | IFC 1.5.1 | historic | `IFC151` | [ifcwebserver.org](https://ifcwebserver.org) |
| `IFC20` | `IFC20_longform` | IFC 2.0 | historic | `IFC20`, `IFC20_LONGFORM` | [ifcwebserver](https://github.com/ifcwebserver/ifcwebserver) |
| `IFC2X` | `IFC2X_FINAL` | IFC2x | historic | — | [bSI Standards-builds](https://github.com/buildingSMART/Standards-builds) |
| `IFC2X_ADD1` | `IFC2X_FINAL` | IFC2x Addendum 1 | historic | `IFC2X_FINAL`, `IFC2X` | [bSI Standards-builds](https://github.com/buildingSMART/Standards-builds) |
| `IFC2X2` | `IFC2X2_FINAL` | IFC2x2 | historic ⚠ lenient | — | [bSI Standards-builds](https://github.com/buildingSMART/Standards-builds) |
| `IFC2X2_ADD1` | `IFC2X2_FINAL` | IFC2x2 Addendum 1 | historic ⚠ lenient | `IFC2X2_FINAL`, `IFC2X2` | [ifcwebserver](https://github.com/ifcwebserver/ifcwebserver) |
| `IFC2X2_PLATFORM` | `IFC2X2_PLATFORM` | IFC2x2 Platform (ISO/PAS 16739:2005) | historic | `IFC2X2_PLATFORM` | [bSI Standards-builds](https://github.com/buildingSMART/Standards-builds) |
| `IFC2X3_FINAL` | `IFC2X3` | IFC2x3 | retired ⚠ lenient | — | [bSI Standards-builds](https://github.com/buildingSMART/Standards-builds) |
| `IFC2X3_TC1` | `IFC2X3` | IFC2x3 TC1 | current ⚠ lenient | `IFC2X3`, `IFC2X3_TC1`, `IFC2X3_FINAL` | [bSI Standards-builds](https://github.com/buildingSMART/Standards-builds) |
| `IFC2X3G_ALPHA` | `IFC2X3G_ALPHA` | IFC2x3 g (alpha) | extension | `IFC2X3G_ALPHA` | [ifcwebserver](https://github.com/ifcwebserver/ifcwebserver) |
| `IFC2X3GE_ALPHA` | `IFC2X3GE_ALPHA` | IFC2x3 gE (alpha) | extension ⚠ lenient | `IFC2X3GE_ALPHA` | [ifcwebserver](https://github.com/ifcwebserver/ifcwebserver) |
| `IFC2X4_ALPHA` | `IFC2X4_ALPHA` | IFC2x4 (IFC4) alpha | candidate | `IFC2X4_ALPHA` | [ifcwebserver](https://github.com/ifcwebserver/ifcwebserver) |
| `IFC2X4_BETA1` | `IFC2X4_BETA1` | IFC2x4 (IFC4) beta 1 | candidate | `IFC2X4_BETA1` | [ifcwebserver](https://github.com/ifcwebserver/ifcwebserver) |
| `IFC2X4_BETA2` | `IFC2X4_BETA2` | IFC2x4 (IFC4) beta 2 | candidate | `IFC2X4_BETA2` | [ifcwebserver](https://github.com/ifcwebserver/ifcwebserver) |
| `IFC2X4_BETA3` | `IFC2X4_BETA3` | IFC2x4 (IFC4) beta 3 | candidate | `IFC2X4_BETA3` | [ifcwebserver](https://github.com/ifcwebserver/ifcwebserver) |
| `IFC2X4_RC1` | `IFC2X4_RC1` | IFC2x4 (IFC4) release candidate 1 | candidate ⚠ lenient | `IFC2X4_RC1` | [ifcwebserver](https://github.com/ifcwebserver/ifcwebserver) |
| `IFC2X4_RC2` | `IFC2X4_RC2` | IFC2x4 (IFC4) release candidate 2 | candidate | `IFC2X4_RC2` | [ifcwebserver](https://github.com/ifcwebserver/ifcwebserver) |
| `IFC2X4_RC3` | `IFC2X4_RC3` | IFC2x4 (IFC4) release candidate 3 | candidate | `IFC2X4_RC3`, `IFC2X4` (approx.) | [ifcwebserver](https://github.com/ifcwebserver/ifcwebserver) |
| `IFC4RC4` | `IFC4RC4` | IFC4 release candidate 4 | candidate | `IFC4RC4` | [ifcwebserver](https://github.com/ifcwebserver/ifcwebserver) |
| `IFC4` | `IFC4` | IFC4 | retired | — | [bSI Standards-builds](https://github.com/buildingSMART/Standards-builds) |
| `IFC4_ADD1` | `IFC4` | IFC4 Addendum 1 | retired | `IFC4_ADD1` | [bSI Standards-builds](https://github.com/buildingSMART/Standards-builds) |
| `IFC4_ADD2` | `IFC4` | IFC4 Addendum 2 | retired | `IFC4_ADD2` | [bSI Standards-builds](https://github.com/buildingSMART/Standards-builds) |
| `IFC4_ADD2_TC1` | `IFC4` | IFC4 Addendum 2 TC1 (ISO 16739-1:2018) | current | `IFC4`, `IFC4_ADD2_TC1` | [bSI Standards-builds](https://github.com/buildingSMART/Standards-builds) |
| `IFC4X1` | `IFC4X1` | IFC4.1 | retired | `IFC4X1` | [bSI Standards-builds](https://github.com/buildingSMART/Standards-builds) |
| `IFC_ALIGNMENTEXTENSION` | `IFC_ALIGNMENTEXTENSION` | IFC Alignment extension | extension ⚠ lenient | `IFC_ALIGNMENTEXTENSION` | [ifcwebserver](https://github.com/ifcwebserver/ifcwebserver) |
| `IFC4X2` | `IFC4X2` | IFC4.2 | retired | `IFC4X2` | [bSI Standards-builds](https://github.com/buildingSMART/Standards-builds) |
| `IFC4X3_RC1` | `IFC4X3_RC1` | IFC4.3 release candidate 1 | candidate | `IFC4X3_RC1` | [bSI IFC4.3.x-development](https://github.com/bSI-InfraRoom/IFC4.3.x-development) |
| `IFC4X3_RC2` | `IFC4X3_RC2` | IFC4.3 release candidate 2 | candidate | `IFC4X3_RC2` | [bSI IFC4.3.x-development](https://github.com/bSI-InfraRoom/IFC4.3.x-development) |
| `IFC4X3_RC3` | `IFC4X3_RC3` | IFC4.3 release candidate 3 | candidate ⚠ lenient | `IFC4X3_RC3` | [bSI IFC4.3.x-development](https://github.com/bSI-InfraRoom/IFC4.3.x-development) |
| `IFC4X3_RC4` | `IFC4X3_RC4` | IFC4.3 release candidate 4 | candidate ⚠ lenient | `IFC4X3_RC4` | [bSI IFC4.3.x-development](https://github.com/bSI-InfraRoom/IFC4.3.x-development) |
| `IFC4X3_ADD2` | `IFC4X3_ADD2` | IFC4.3 ADD2 (ISO 16739-1:2024) | current | `IFC4X3_ADD2`, `IFC4X3` (approx.), `IFC4X3_TC1` (approx.), `IFC4X3_ADD1` (approx.) | [bSI Standards-builds](https://github.com/buildingSMART/Standards-builds) |
| `IFC4X3_ADD2_DEV` | `IFC4X3_ADD2_DEV_20260526` | IFC4.3 ADD2 development build 2026-05-26 | development | `IFC4X3_ADD2_DEV_20260526` | [bSI Standards-builds](https://github.com/buildingSMART/Standards-builds) |
| `IFC4X4_PREVIEW` | `IFC4X4_PREVIEW_20261126` | IFC4.4 preview 2026-11-26 | development ⚠ lenient | `IFC4X4_PREVIEW_20261126` | [bSI Standards-builds](https://github.com/buildingSMART/Standards-builds) |
| `IFC4X4_TUNNEL` | `IFC4X4` | IFC4.4 draft (IFC Tunnel project) | development ⚠ lenient | `IFC4X4` | [bSI IFC-Documentation-Tunnel](https://github.com/bSI-InfraRoom/IFC-Documentation-Tunnel) |

**Status:** *current* = latest official release of its line; *retired* = official release superseded by a later addendum or corrigendum; *historic* = early official release; *candidate* = alpha, beta or release candidate; *extension* = project/domain extension; *development* = snapshot or preview of a future release.

**Shared `FILE_SCHEMA` names.** Several releases declare the same name (e.g. IFC4 Final, ADD1, ADD2 and ADD2 TC1 are all `IFC4`). Files carry no addendum information, so the name resolves to the latest corrigendum, which is backward compatible within its line.

**Approximate matches.** The EXPRESS schemas of IFC4.3 (`IFC4X3`), IFC4.3 TC1 and IFC4.3 ADD1 were never published by buildingSMART: files declaring them are read with IFC4.3 ADD2, the closest published schema.

**Lenient schemas (⚠).** Some published files contain defects. Two kinds occur:

- *syntax deviations* from ISO 10303-11: an empty item in an enumeration, a reserved word used as an attribute name, a missing lower bound, a WHERE clause without its keyword (IFC2X3GE_ALPHA, IFC_ALIGNMENTEXTENSION);
- *errors inside WHERE rules*, which the compiler detects by resolving every name in expressions: for example `SELF\IfcObject.ObjectType` used in `IfcServiceLifeFactor`, which is not an `IfcObject` (IFC2X2, IFC2X2_ADD1, IFC2X3_FINAL, IFC2X3_TC1, IFC2X4_RC1, IFC4X3_RC3, IFC4X3_RC4).
- *type errors inside WHERE rules*, found by type checking expressions: for example `NOT EXISTS(XAxisAbscissa) AND XAxisOrdinate <> 0.0` in `IfcMapConversion`, where `AND` binds tighter than `<>` (it is a multiplication operator), so a LOGICAL is compared with a REAL (IFC4X4_PREVIEW, IFC4X4_TUNNEL).

These schemas are compiled in lenient mode, which reports each defect as a warning (`ifcforge schema info <id>` lists them). Declarations are always checked strictly: no defect affects how instances are read. Strict mode remains the default for everything else.

## Not available

- **IFC 1.0 and IFC 1.5** (1997): no EXPRESS file has been found online.
- **IFC4.3, IFC4.3 TC1, IFC4.3 ADD1**: see approximate matches above.
- **IFC4.1 FHWA bridge extension** (`IFC4X1_FHWA`): the published file is incomplete (it references undefined types such as `IfcSegmentIndexSelect` and has type mismatches), so it cannot be compiled faithfully.
- **MVD subset schemas** (e.g. `IFC2X3_CV_V2_0`, `IFC4_CV`) are not separate file schemas: files declare the full schema.
- **IFC5 / IFCX** is not EXPRESS-based and will be supported through its own format.

Compiled Schema IR files go in `schemas/ir/` (also not committed).
