#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Dino Pierro and ifcforge contributors
"""Writes web/demo.ifc, the small house the embedding page shows, with the
authoring operations of the Python binding (docs/authoring.md).

    IFCFORGE_LIBRARY=target/release/libifcforge.dylib scripts/make-demo.py
"""

import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "bindings", "python"))
import ifcforge  # noqa: E402

schemas = ifcforge.Schemas(os.path.join(ROOT, "schemas"))
with ifcforge.Model.new(schemas, "IFC4X3") as model:
    a = model.author
    ids = a.project(name="Demo house", unit="mm", building="House",
                    storeys=[{"name": "Ground floor", "elevation": 0}, {"name": "Roof", "elevation": 3}])
    ground, roof = ids["storeys"]

    def solid(width, depth, height, at=(0, 0, 0)):
        # A box from its lower corner, as an extrusion of a centred rectangle.
        x, y, z = at
        return a.extrusion(profile={"rectangle": [width, depth]}, depth=height,
                           position={"location": [x + width / 2, y + depth / 2, z]})["item"]

    def paint(items, color, transparency=None):
        a.color(items=items, color=color, transparency=transparency)

    slab = solid(10.6, 8.6, 0.3, (-0.3, -0.3, -0.3))
    a.element(entity="IfcSlab", name="Ground slab", container=ground, items=[slab], predefined_type="FLOOR")
    paint([slab], [0.62, 0.62, 0.6])

    walls = []
    for name, size, at in [
        ("South wall", (10, 0.3, 3), (0, 0, 0)),
        ("North wall", (10, 0.3, 3), (0, 7.7, 0)),
        ("West wall", (0.3, 7.4, 3), (0, 0.3, 0)),
        ("East wall", (0.3, 7.4, 3), (9.7, 0.3, 0)),
    ]:
        body = solid(*size, at)
        walls.append((a.element(entity="IfcWall", name=name, container=ground, items=[body],
                                predefined_type="SOLIDWALL")["element"], at))
        paint([body], [0.93, 0.9, 0.84])

    def window(host, x, y, along_x, sill=0.9, width=1.4, height=1.3, door=False):
        size = (width, 0.5, height) if along_x else (0.5, width, height)
        at = (x, y - 0.1, sill) if along_x else (x - 0.1, y, sill)
        hole = solid(*size, at)
        opening = a.opening(host=host, items=[hole], placement={"absolute": True})
        if door:
            leaf = solid(width, 0.06, height, (x, y + 0.12, sill)) if along_x else solid(0.06, width, height, (x + 0.12, y, sill))
            filling = a.element(entity="IfcDoor", name="Door", container=ground, items=[leaf])
            paint([leaf], [0.45, 0.3, 0.2])
        else:
            pane = solid(width, 0.04, height, (x, y + 0.13, sill)) if along_x else solid(0.04, width, height, (x + 0.13, y, sill))
            filling = a.element(entity="IfcWindow", name="Window", container=ground, items=[pane])
            paint([pane], [0.55, 0.75, 0.9], transparency=0.6)
        a.fill(opening["element"], filling["element"])

    south, north, west, east = (w for w, _ in walls)
    window(south, 1.5, 0, True)
    window(south, 4.4, 0, True, sill=0, width=1.1, height=2.2, door=True)
    window(south, 7, 0, True)
    window(north, 2, 7.7, True)
    window(north, 6.5, 7.7, True)
    window(west, 0, 3.3, False)
    window(east, 9.7, 3.3, False)

    roof_slab = solid(10.8, 8.8, 0.25, (-0.4, -0.4, 0))
    a.element(entity="IfcRoof", name="Roof", container=roof, items=[roof_slab], predefined_type="FLAT_ROOF")
    paint([roof_slab], [0.55, 0.25, 0.2])

    a.georeference(crs="EPSG:25832", latitude=45.0703, longitude=7.6869, height=239, true_north=15)
    report = model.validate()
    assert report["valid"], report
    out = os.path.join(ROOT, "web", "demo.ifc")
    model.save(out)
    print(f"wrote {out}")
