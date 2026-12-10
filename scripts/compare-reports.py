#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Dino Pierro and ifcforge contributors
"""Compares ifcforge JSON reports of the same file produced on different
platforms (console on macOS, Windows, Linux; web) or with different memory
budgets: everything must be equal except the run itself (tool, start
time, timings, memory, options).

Usage: scripts/compare-reports.py <report.json> <report.json>...
Exit status 0 when all reports agree with the first one.
"""
import json
import sys

RUN = {"tool", "timings", "memory", "options"}


def content(path):
    with open(path, encoding="utf-8") as f:
        r = json.load(f)
    for k in RUN:
        r.pop(k, None)
    # Spilled data and paths depend on the run, not on the file.
    if r.get("schema"):
        r["schema"].pop("source", None)
    for c in r.get("checks", []):
        if c["id"] == "rules.global" and c["status"] == "warnings":
            # Global rules skipped within a small budget.
            return r, True
    return r, False


def diff(a, b, path=""):
    if type(a) is not type(b):
        return [f"{path}: {a!r} != {b!r}"]
    if isinstance(a, dict):
        out = []
        for k in sorted(set(a) | set(b)):
            out += diff(a.get(k), b.get(k), f"{path}.{k}")
        return out
    if isinstance(a, list):
        if len(a) != len(b):
            return [f"{path}: {len(a)} items != {len(b)} items"]
        out = []
        for i, (x, y) in enumerate(zip(a, b)):
            out += diff(x, y, f"{path}[{i}]")
        return out
    return [] if a == b else [f"{path}: {a!r} != {b!r}"]


def main(paths):
    if len(paths) < 2:
        print(__doc__)
        return 2
    first, first_skipped = content(paths[0])
    failed = 0
    for p in paths[1:]:
        other, skipped = content(p)
        problems = diff(first, other)
        note = ""
        if skipped or first_skipped:
            # Global rules skipped within a small budget: their results may
            # differ, everything else must not.
            problems = [
                x for x in problems
                if not x.startswith((".rules", ".result", ".checks", ".rule_failures"))
            ]
            note = " (global rules skipped within the budget: rule results not compared)"
        if problems:
            failed = 1
            print(f"DIFFERENT {p}")
            for x in problems[:20]:
                print("  " + x)
        else:
            print(f"same      {p}{note}")
    return failed


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
