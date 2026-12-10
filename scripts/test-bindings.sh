#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Dino Pierro and ifcforge contributors
#
# Builds the C library (and the WebAssembly module), places them in the
# bindings and runs the tests of each binding:
#   scripts/test-bindings.sh [python] [dotnet] [javascript]   (default: all)
# Then runs the example tours (bindings/*/examples), which are the examples
# of docs/python.md, docs/dotnet.md and docs/javascript.md.
# Needs schemas/ (scripts/fetch-schemas.sh) and samples/
# (scripts/fetch-samples.sh); Python 3.8+, the .NET 10 SDK, Node 18+.
set -eu
cd "$(dirname "$0")/.."
which="${*:-python dotnet javascript}"
# The packages carry the workspace version (docs/releasing.md).
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
for f in bindings/python/pyproject.toml bindings/dotnet/Ifcforge/Ifcforge.csproj bindings/javascript/package.json; do
  if ! grep -Eq "(version = \"|<Version>|\"version\": \")$version[\"<]" "$f"; then
    echo "$f does not carry version $version" >&2
    exit 1
  fi
done
cargo build --release -p ifcforge-ffi
case "$(uname -s)" in
  Darwin) lib=target/release/libifcforge.dylib ;;
  MINGW*|MSYS*|CYGWIN*) lib=target/release/ifcforge.dll ;;
  *) lib=target/release/libifcforge.so ;;
esac
# Native programs on Windows need C:/... paths, not Git Bash ones.
root=$(pwd -W 2>/dev/null || pwd)
export IFCFORGE_LIBRARY="$root/$lib"
for b in $which; do
  case "$b" in
    python)
      echo "== Python binding"
      py=python3
      command -v "$py" >/dev/null 2>&1 || py=python
      (cd bindings/python && "$py" -m unittest discover -s tests -v)
      tour=$(mktemp -d)
      PYTHONPATH=bindings/python "$py" bindings/python/examples/tour.py "$root" "$tour" | tail -1
      rm -rf "$tour"
      ;;
    dotnet)
      echo "== .NET binding"
      dotnet run --project bindings/dotnet/Ifcforge.Tests -c Release -- "$root"
      tour=$(mktemp -d)
      dotnet run --project bindings/dotnet/Ifcforge.Examples -c Release -- "$root" "$tour" | tail -1
      rm -rf "$tour"
      ;;
    javascript)
      echo "== JavaScript binding"
      cargo build --release --target wasm32-unknown-unknown -p ifcforge-ffi
      cp target/wasm32-unknown-unknown/release/ifcforge.wasm bindings/javascript/
      (cd bindings/javascript && node --test test/*.test.mjs)
      tour=$(mktemp -d)
      node bindings/javascript/examples/tour.mjs "$root" "$tour" | tail -1
      rm -rf "$tour"
      ;;
    *)
      echo "unknown binding: $b" >&2
      exit 2
      ;;
  esac
done
