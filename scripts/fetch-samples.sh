#!/usr/bin/env bash
# Downloads the sample IFC files listed in crates/ifcforge-step/samples.tsv
# (buildingSMART Certification-datasets, pinned commit) into ./samples and
# verifies their SHA-256 checksums. The files are NOT redistributed in this
# repository; the ifcforge-step tests read them when present.
#
# Usage:
#   scripts/fetch-samples.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
LIST="$ROOT/crates/ifcforge-step/samples.tsv"
DEST="$ROOT/samples"
BASE="https://raw.githubusercontent.com/buildingSMART/Certification-datasets/5030f652e85d3e679b392fcb38bfa3328d6d9f79"

sha256() {
  if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1
  else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

urlencode() {
  local s="$1" out="" c i
  for ((i = 0; i < ${#s}; i++)); do
    c="${s:i:1}"
    case "$c" in
      [a-zA-Z0-9/._~-]) out+="$c" ;;
      *) out+=$(printf '%%%02X' "'$c") ;;
    esac
  done
  printf '%s' "$out"
}

mkdir -p "$DEST"
failed=0
count=0
while IFS=$'\t' read -r name expected path; do
  [[ -z "$name" || "$name" == \#* ]] && continue
  path="${path%$'\r'}"
  file="$DEST/$name"
  if [[ ! -f "$file" || "$(sha256 "$file")" != "$expected" ]]; then
    if ! curl -sfL --retry 3 -o "$file.part" "$BASE/$(urlencode "$path")"; then
      echo "FAILED  $name (download)" >&2
      failed=$((failed + 1))
      rm -f "$file.part"
      continue
    fi
    mv "$file.part" "$file"
  fi
  actual="$(sha256 "$file")"
  if [[ "$actual" != "$expected" ]]; then
    echo "FAILED  $name (sha256 $actual, expected $expected)" >&2
    failed=$((failed + 1))
    continue
  fi
  count=$((count + 1))
done < "$LIST"
echo "$count sample files in $DEST, $failed failed"
[[ $failed -eq 0 ]]
