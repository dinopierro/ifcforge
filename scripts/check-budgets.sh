#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Dino Pierro and ifcforge contributors
# Checks files with the console application under several memory budgets
# and verifies that every budget gives the same verdict and error count.
# Prints one line per run: budget, verdict, errors, warnings, time and,
# where the system can measure it, the peak memory of the process.
#
# Usage:
#   scripts/check-budgets.sh <ifcforge executable> <file>... 
#   BUDGETS="none 512 64 8 0" scripts/check-budgets.sh ./ifcforge model.ifc
#
# Reports are written to ${OUT:-target/budget-reports}. Needs python3 (or
# python) to read them.
set -euo pipefail

EXE="$1"
shift
BUDGETS="${BUDGETS:-none 256 64 16 0}"
OUT="${OUT:-target/budget-reports}"
PY="$(command -v python3 || command -v python)"
mkdir -p "$OUT"

peak() {
  # Peak resident memory in MiB of a command, when measurable.
  if [[ "$(uname)" == Darwin ]]; then
    /usr/bin/time -l "$@" 2>&1 >/dev/null | awk '/maximum resident set size/ {printf "%.0f", $1/1048576}'
  elif /usr/bin/time -v true >/dev/null 2>&1; then
    /usr/bin/time -v "$@" 2>&1 >/dev/null | awk -F: '/Maximum resident set size/ {printf "%.0f", $2/1024}'
  else
    "$@" >/dev/null 2>&1 || true
    printf -- "-"
  fi
}

failed=0
printf "%-48s %8s %-10s %10s %9s %9s %9s\n" file budget verdict errors warnings "time s" "peak MiB"
for file in "$@"; do
  base="$(basename "$file")"
  reference=""
  for b in $BUDGETS; do
    args=(check "$file" --quiet --out "$OUT/$b")
    [[ "$b" != none ]] && args+=(--memory "$b")
    start=$("$PY" -c 'import time; print(time.time())')
    mem=$(peak "$EXE" "${args[@]}" || true)
    end=$("$PY" -c 'import time; print(time.time())')
    json="$OUT/$b/$base.report.json"
    if [[ ! -s "$json" ]]; then
      printf "%-48s %8s %-10s\n" "$base" "$b" "NO REPORT"
      failed=1
      continue
    fi
    read -r verdict errors warnings skipped < <("$PY" - "$json" <<'PY'
import json, sys
r = json.load(open(sys.argv[1], encoding="utf-8"))
g = [c for c in r["checks"] if c["id"] == "rules.global"]
skipped = 1 if g and g[0]["status"] == "warnings" else 0
print(r["result"]["outcome"], r["result"]["errors"], r["result"]["warnings"], skipped)
PY
)
    printf "%-48s %8s %-10s %10s %9s %9.2f %9s\n" "$base" "$b" "$verdict" "$errors" "$warnings" \
      "$("$PY" -c "print($end - $start)")" "${mem:--}"
    if [[ -z "$reference" ]]; then
      reference="$verdict $errors"
    elif [[ "$verdict $errors" != "$reference" && "$skipped" == 0 ]]; then
      echo "  MISMATCH: '$verdict $errors' differs from '$reference' without a budget"
      failed=1
    fi
  done
done
exit $failed
