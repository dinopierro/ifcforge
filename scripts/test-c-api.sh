#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Dino Pierro and ifcforge contributors
#
# Builds the C library and runs the C API test against it:
#   scripts/test-c-api.sh [cc]
# Needs schemas/ (scripts/fetch-schemas.sh) and samples/
# (scripts/fetch-samples.sh).
set -eu
cd "$(dirname "$0")/.."
CC="${1:-${CC:-cc}}"
cargo build --release -p ifcforge-ffi
out=target/c-api
mkdir -p "$out"
sample="samples/4.0.2.1__ISO_Spec_-_ReferenceView_V1.2__wall-with-opening-and-window.ifc"
# On Windows (Git Bash, MSVC Rust toolchain) the program links the import
# library with clang and finds ifcforge.dll on PATH.
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*)
    CC="${1:-${CC:-clang}}"
    link="target/release/ifcforge.dll.lib"
    extra="-D_CRT_SECURE_NO_WARNINGS"
    exe="$out/api_test.exe"
    PATH="$PWD/target/release:$PATH"
    ;;
  *)
    link="-L target/release -lifcforge -Wl,-rpath,$PWD/target/release"
    extra=""
    exe="$out/api_test"
    ;;
esac
# shellcheck disable=SC2086
"$CC" -std=c11 -Wall -Wextra -Werror -pedantic $extra \
  -I crates/ifcforge-ffi/include crates/ifcforge-ffi/tests/c/api_test.c \
  $link -o "$exe"
"$exe" schemas "$sample" "$out"
# Every function of the header is exported, and nothing else.
header=$(grep -o 'ifc_[a-z_]*(' crates/ifcforge-ffi/include/ifcforge.h | tr -d '(' | sort -u)
source=$(grep -o 'pub extern "C" fn ifc_[a-z_]*' crates/ifcforge-ffi/src/ffi.rs | sed 's/.*fn //' | sort -u)
if [ "$header" != "$source" ]; then
  echo "the header and the exported functions differ:"
  echo "$header" > "$out/header.txt"
  echo "$source" > "$out/source.txt"
  diff "$out/header.txt" "$out/source.txt" || true
  exit 1
fi
echo "header matches the $(echo "$source" | wc -l | tr -d ' ') exported functions"
