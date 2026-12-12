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
# The checking module, and the C API module used by the conversion and
# viewer workers through the JavaScript binding.
cargo build --release --target wasm32-unknown-unknown -p ifcforge-web -p ifcforge-ffi
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
WASM="$TARGET_DIR/wasm32-unknown-unknown/release/ifcforge_web.wasm"
FFI="$TARGET_DIR/wasm32-unknown-unknown/release/ifcforge.wasm"
mkdir -p "$OUT"
cp web/index.html web/view.html web/coverage.html web/style.css web/view.css web/demo.ifc "$WASM" "$FFI" "$OUT/"
# A build stamp in the URLs of the worker and the module, so that browsers
# never mix a cached file of an older build with a newer one.
if command -v sha256sum >/dev/null; then
  STAMP=$(cat "$WASM" "$FFI" web/*.js bindings/javascript/ifcforge.mjs | sha256sum | cut -c1-12)
else
  STAMP=$(cat "$WASM" "$FFI" web/*.js bindings/javascript/ifcforge.mjs | shasum -a 256 | cut -c1-12)
fi
for f in app.js worker.js convert.js engine.js embed.js view.js view-worker.js describe.js render-gpu.js render-gl.js; do
  sed "s/__BUILD__/$STAMP/g" "web/$f" > "$OUT/$f"
done
cp bindings/javascript/ifcforge.mjs "$OUT/"
sed -i.bak -e "s/app.js\"/app.js?v=$STAMP\"/" -e "s/__BUILD__/$STAMP/g" "$OUT/index.html" && rm -f "$OUT/index.html.bak"
sed -i.bak "s/view.js\"/view.js?v=$STAMP\"/" "$OUT/view.html" && rm -f "$OUT/view.html.bak"
sed "s/__BUILD__/$STAMP/g" web/embed.html > "$OUT/embed.html"
# The schema versions a conversion can target, from the registry
# (crates/ifcforge-schema/schemas.tsv): current, earlier releases, and
# candidates, previews and extensions.
awk -F'\t' '
  /^#/ || NF < 7 { next }
  { o = "            <option value=\"" $1 "\">" $7 "</option>\n" }
  $5 == "current" { cur = o cur; next }
  $5 == "retired" || $5 == "historic" { old = o old; next }
  { dev = o dev }
  END {
    printf "          <optgroup label=\"Current\">\n%s          </optgroup>\n", cur
    printf "          <optgroup label=\"Earlier releases\">\n%s          </optgroup>\n", old
    printf "          <optgroup label=\"Candidates, previews and extensions\">\n%s          </optgroup>\n", dev
  }' crates/ifcforge-schema/schemas.tsv > "$OUT/schema-options.tmp"
awk -v f="$OUT/schema-options.tmp" '/<!-- schema options -->/ { while ((getline l < f) > 0) print l; next } { print }' "$OUT/index.html" > "$OUT/index.html.tmp"
mv "$OUT/index.html.tmp" "$OUT/index.html"
rm -f "$OUT/schema-options.tmp"
echo "web application in $OUT"
