#!/usr/bin/env bash
# Downloads the IFC EXPRESS schemas listed in the registry
# (crates/ifcforge-schema/schemas.tsv) into ./schemas/<id>.exp and verifies
# their SHA-256 checksums.
#
# The schemas are copyright of buildingSMART International (formerly IAI)
# and are NOT redistributed in this repository: run this script once after
# cloning.
#
# Usage:
#   scripts/fetch-schemas.sh              all schemas in the registry
#   scripts/fetch-schemas.sh --current    only the current official releases
#   scripts/fetch-schemas.sh ID [ID...]   only the given registry ids
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REGISTRY="$ROOT/crates/ifcforge-schema/schemas.tsv"
DEST="$ROOT/schemas"

sha256() {
  if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1
  else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

only_current=false
wanted=()
for arg in "$@"; do
  case "$arg" in
    --current) only_current=true ;;
    -h|--help) sed -n '2,15p' "$0"; exit 0 ;;
    *) wanted+=("$arg") ;;
  esac
done

mkdir -p "$DEST"
failed=0
count=0
while IFS=$'\t' read -r id express identifiers approximates status lenient release expected url; do
  url="${url%$'\r'}"
  [[ -z "$id" || "$id" == \#* ]] && continue
  if $only_current && [[ "$status" != "current" ]]; then continue; fi
  if (( ${#wanted[@]} )) && [[ ! " ${wanted[*]} " =~ " $id " ]]; then continue; fi
  count=$((count + 1))
  target="$DEST/$id.exp"
  if [[ -f "$target" && "$(sha256 "$target")" == "$expected" ]]; then
    echo "up to date  $id"
    continue
  fi
  tmp="$(mktemp)"
  if ! curl -fsSL --retry 3 "$url" -o "$tmp"; then
    rm -f "$tmp"
    echo "download failed for $id: $url" >&2
    failed=1
    continue
  fi
  actual="$(sha256 "$tmp")"
  if [[ "$actual" != "$expected" ]]; then
    rm -f "$tmp"
    echo "checksum mismatch for $id: expected $expected, got $actual" >&2
    failed=1
    continue
  fi
  chmod 644 "$tmp"
  mv "$tmp" "$target"
  echo "downloaded  $id ($release)"
done < "$REGISTRY"

if (( count == 0 )); then
  echo "no schema matched" >&2
  exit 1
fi
exit "$failed"
