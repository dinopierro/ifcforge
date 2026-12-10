# Versions and releases

ifcforge follows [Semantic Versioning](https://semver.org/). One version number covers the whole workspace: every crate, the console application, the web application and the `tool.version` field of the report take it from `version` in the root `Cargo.toml`.

## Which number changes

Commits land on `main` without changing the version; the version changes only when a release is published. While the version is below 1.0:

| Release | Example | When |
|---|---|---|
| Patch | 0.1.0 → 0.1.1 | Fixes only: a file read wrongly, a false validation error, a crash avoided, documentation. Nothing changes in how the tools are used. |
| Minor | 0.1.x → 0.2.0 | New features (for example IDS, BCF, bSDD), or any incompatible change: console options, the JSON report format, the library API. |
| 1.0.0 | 0.x → 1.0.0 | When the API, the formats and the commands are declared stable. From then on an incompatible change needs a new major version. |

Two numbers are independent of the product version:

- `FORMAT_VERSION` in `crates/ifcforge-schema/src/ir.rs`, raised only on an incompatible change of the Schema IR format;
- the schema fingerprints pinned in `crates/ifcforge-schema/tests/all_versions.rs`.

## Publishing a release

1. Raise `version` in the root `Cargo.toml`, with the `version` of the internal crates in `[workspace.dependencies]`, and run `cargo build` so that `Cargo.lock` follows. Update the version in the file names of the examples in `docs/console.md` and `docs/web.md`, and the version of the bindings: `bindings/python/pyproject.toml`, `bindings/dotnet/Ifcforge/Ifcforge.csproj`, `bindings/javascript/package.json` (`scripts/test-bindings.sh` fails until they match).
2. Rewrite [release-notes.md](release-notes.md) for the new version: it becomes the text of the GitHub release.
3. Commit, push to `main` and wait for CI to pass on every job.
4. Tag the commit and push the tag:

   ```bash
   git tag -a v0.2.0 -m "ifcforge 0.2.0"
   git push origin v0.2.0
   ```

   The tag starts `.github/workflows/release.yml`, which builds the console application and the C library (with header and the Python and .NET bindings) for macOS, Linux and Windows, the JavaScript package and the web application, attaches them with `SHA256SUMS.txt` to the GitHub release and publishes the web application on GitHub Pages (when the repository variable `PAGES_ENABLED` is `true`).
5. Check the release page and the checksums: `shasum -a 256 -c SHA256SUMS.txt` in a folder with the downloaded files.

The tag must match the `version` of `Cargo.toml` (`v` followed by the version): the package names and the version printed by `ifcforge --version` come from `Cargo.toml`.
