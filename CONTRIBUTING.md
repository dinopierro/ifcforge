# Contributing to ifcforge

Thanks for your interest in ifcforge! Bug reports, ideas and pull requests are all welcome.

## Before you start

- For bugs and small fixes, open a pull request directly.
- For new features or larger changes, please open an issue first so we can agree on the approach.

## Contributor License Agreement

ifcforge is dual-licensed (AGPL-3.0-only + commercial license, see [README](README.md#license)). To keep that possible, every contributor must sign the [Contributor License Agreement](CLA.md) once.

When you open your first pull request, the CLA bot will post a comment. Reply on the pull request with exactly:

```
I have read the CLA Document and I hereby sign the CLA
```

Your signature is recorded and applies to all your future contributions. Pull requests cannot be merged until the CLA is signed.

## Pull requests

1. Fork the repository and create a branch from `main`.
2. Keep each pull request focused on a single change.
3. Add or update tests for the behaviour you change.
4. Make sure everything passes:

   ```bash
   ./scripts/fetch-schemas.sh
   cargo fmt --all --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
5. Add the license header to new source files:

   ```rust
   // SPDX-License-Identifier: AGPL-3.0-only
   // Copyright (C) 2026 Dino Pierro and ifcforge contributors
   ```

## Dependencies

ifcforge is written from scratch. New dependencies need a good reason and must use a permissive license (MIT, Apache-2.0, BSD, Zlib) compatible with both the AGPL-3.0 and the commercial license: please discuss them in an issue first.

## Reporting security issues

Please do not open public issues for security vulnerabilities. Use GitHub's private vulnerability reporting (Security → Report a vulnerability) instead.
