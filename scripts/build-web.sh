#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Dino Pierro and ifcforge contributors
# Builds the web application into target/web (or the directory given):
# the WebAssembly module and the static files of web/. Serve that
# directory over HTTP (for example `python3 -m http.server -d target/web`)
# and open it in a browser.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-$ROOT/target/web}"
cd "$ROOT"
rustup target add wasm32-unknown-unknown >/dev/null 2>&1 || true
cargo build --release --target wasm32-unknown-unknown -p ifcforge-web
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
WASM="$TARGET_DIR/wasm32-unknown-unknown/release/ifcforge_web.wasm"
mkdir -p "$OUT"
cp web/index.html web/style.css "$WASM" "$OUT/"
# A build stamp in the URLs of the worker and the module, so that browsers
# never mix a cached file of an older build with a newer one.
if command -v sha256sum >/dev/null; then
  STAMP=$(sha256sum "$WASM" | cut -c1-12)
else
  STAMP=$(shasum -a 256 "$WASM" | cut -c1-12)
fi
for f in app.js worker.js; do
  sed "s/__BUILD__/$STAMP/g" "web/$f" > "$OUT/$f"
done
echo "web application in $OUT"
