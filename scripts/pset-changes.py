#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Dino Pierro and ifcforge contributors
"""Writes the standard property set changes of the migration tables
between IFC2x3, IFC4 and IFC4.3 (crates/ifcforge-model/migrations), from
the standard property set definitions the buildingSMART rules check
(crates/ifcforge-rules/gherkin/resources/<schema>/pset_definitions.csv,
ifc-gherkin-rules, MIT).

For each table, between the markers of its generated block:

- a property whose name changed in the same set (a close name, same
  kind and value type, absent from the old set) is renamed
  (`property-name`);
- a property whose value type changed within one family of types (counts,
  lengths, ratios, angles, strings) is retyped (`property-type`), which the
  migration does only for a value of the old type meeting the rules of the
  new one;
- a property no longer in its set moves to a set of the project named after
  it without `Pset_` (`property`): a set named `Pset_` must be standard;
- a set no longer standard is named so too (`string IfcPropertySet.Name`).

    scripts/pset-changes.py          # rewrite the blocks
    scripts/pset-changes.py --check  # exit 1 if a block is not up to date
"""

import csv
import difflib
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
RESOURCES = ROOT / "crates/ifcforge-rules/gherkin/resources"
TABLES = ROOT / "crates/ifcforge-model/migrations"
PAIRS = [
    ("IFC2X3", "IFC4", "IFC2X3-IFC4.txt"),
    ("IFC4", "IFC2X3", "IFC4-IFC2X3.txt"),
    ("IFC4", "IFC4X3", "IFC4-IFC4X3.txt"),
    ("IFC4X3", "IFC4", "IFC4X3-IFC4.txt"),
]
BEGIN = "# --- Standard property sets (written by scripts/pset-changes.py) ---"
END = "# --- End of the standard property sets ---"
# Types whose values keep their meaning from one to another.
FAMILIES = [
    {"IfcInteger", "IfcCountMeasure"},
    {"IfcLengthMeasure", "IfcPositiveLengthMeasure", "IfcNonNegativeLengthMeasure"},
    {"IfcReal", "IfcRatioMeasure", "IfcPositiveRatioMeasure", "IfcNormalisedRatioMeasure"},
    {"IfcPlaneAngleMeasure", "IfcPositivePlaneAngleMeasure"},
    {"IfcLabel", "IfcText", "IfcIdentifier"},
]
PROPERTIES = [
    "IfcPropertySingleValue",
    "IfcPropertyEnumeratedValue",
    "IfcPropertyBoundedValue",
    "IfcPropertyListValue",
    "IfcPropertyTableValue",
    "IfcPropertyReferenceValue",
    "IfcComplexProperty",
]
# Some rows are not valid Python or JSON (a missing quote): the fields are
# read one by one.
PROPERTY = re.compile(
    r"'property_name': '([^']*)', 'property_type': '?(\w+)'?, "
    r"'data_type': (?:\{'instance': '?(\w+)'?|'?(\w*)'?)"
)


def definitions(schema):
    """Standard property set → {property: (kind, value type)}."""
    csv.field_size_limit(1 << 30)
    out = {}
    with open(RESOURCES / schema / "pset_definitions.csv", newline="") as f:
        for row in csv.DictReader(f):
            name = row["Name"]
            if name.startswith("Pset_"):
                out[name] = {
                    m[0]: (m[1], m[2] or m[3])
                    for m in PROPERTY.findall(row["property_definitions"])
                }
    return out


def same_family(a, b):
    return any(a in f and b in f for f in FAMILIES)


def custom(pset):
    return pset[len("Pset_"):]


def block(old, new, manual):
    """The lines of the generated block of the table from `old` to `new`."""
    renames, retypes, moves, sets = [], [], [], []
    for pset in sorted(old):
        props = old[pset]
        if pset not in new:
            sets.append(f"string IfcPropertySet.Name {pset} {custom(pset)}")
            continue
        target = new[pset]
        added = [n for n in target if n not in props]
        taken = set()
        for name, (kind, ty) in props.items():
            if name in target:
                kind2, ty2 = target[name]
                if kind == kind2 == "IfcPropertySingleValue" and ty != ty2 and same_family(ty, ty2):
                    retypes.append(f"property-type {pset}.{name} {ty} {ty2}")
                continue
            close = [
                n
                for n in difflib.get_close_matches(name, added, 3, 0.8)
                if target[n] == (kind, ty) and n not in taken
            ]
            if close:
                taken.add(close[0])
                renames.append(f"property-name {pset}.{name} {close[0]}")
            elif (pset, name) not in manual:
                moves.append(f"property {pset}.{name} {custom(pset)}")
    lines = [BEGIN, "#", "# From the standard property set definitions checked by the"]
    lines.append("# buildingSMART rules (ifc-gherkin-rules, MIT): renamed properties,")
    lines.append("# value types changed, properties and sets no longer standard (kept")
    lines.append("# in sets of the project, named without Pset_).")
    if renames or retypes:
        lines += [f"adjust {e} standard-properties" for e in PROPERTIES]
    if moves and "property-moves" not in manual:
        lines.append("adjust IfcPropertySet property-moves")
    for group in (renames, retypes, moves, sets):
        if group:
            lines.append("")
            lines += group
    lines.append(END)
    return lines


def manual_rules(text):
    """What the hand-written part of a table says already."""
    out = set()
    for line in text.splitlines():
        words = line.split("#")[0].split()
        if len(words) == 3 and words[0] == "property" and "." in words[1]:
            out.add(tuple(words[1].split(".", 1)))
        if words[:1] == ["adjust"] and words[2:] == ["property-moves"] and words[1] == "IfcPropertySet":
            out.add("property-moves")
    return out


def main():
    check = "--check" in sys.argv[1:]
    defs = {s: definitions(s) for s in {p for a, b, _ in PAIRS for p in (a, b)}}
    stale = []
    for old, new, name in PAIRS:
        path = TABLES / name
        text = path.read_text()
        if BEGIN in text:
            head = text[: text.index(BEGIN)].rstrip("\n")
            tail = text[text.index(END) + len(END):].lstrip("\n")
        else:
            head, tail = text.rstrip("\n"), ""
        lines = block(defs[old], defs[new], manual_rules(head + "\n" + tail))
        out = head + "\n\n" + "\n".join(lines) + "\n" + (("\n" + tail) if tail else "")
        if out != text:
            stale.append(name)
            if not check:
                path.write_text(out)
    if check and stale:
        print("not up to date: " + ", ".join(stale), file=sys.stderr)
        sys.exit(1)
    if not check:
        for name in stale:
            print(f"wrote {name}")


if __name__ == "__main__":
    main()
