# ifcforge for .NET

Open, navigate, edit, validate and write IFC models (STEP, ifcXML, ifcZIP) with [ifcforge](https://github.com/dinopierro/ifcforge), an openBIM SDK built on the buildingSMART standards.

- `Ifcforge`: the binding (one C# file over the ifcforge C library, .NET 10, no dependencies).
- `Ifcforge.Tests`: its tests.
- `Ifcforge.Examples`: the tour, every example of the guide.

The complete guide, with an example for every operation: [docs/dotnet.md](https://github.com/dinopierro/ifcforge/blob/main/docs/dotnet.md).

The IFC schemas are copyrighted by buildingSMART and are not included: `scripts/fetch-schemas.sh` in the repository downloads them, and the schema registry gives their pinned URLs and SHA-256.

License: AGPL-3.0-only, or a commercial license (see the repository).
