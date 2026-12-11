#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Dino Pierro and ifcforge contributors
"""Writes web/demo.ifc, the office building the embedding page shows, with
the authoring operations of the Python binding (docs/authoring.md).

Ten storeys of columns, beams, slabs with a stair core, glazed facades,
balconies with railings, stairs, a vaulted entrance canopy, rooftop plant
and trees. Repeated parts (windows, columns, trees) are mapped copies of
one definition each, so the file stays small and loads quickly.

    IFCFORGE_LIBRARY=target/release/libifcforge.dylib scripts/make-demo.py
"""

import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "bindings", "python"))
import ifcforge  # noqa: E402

LENGTH, WIDTH = 36.0, 18.0  # the building's footprint, along x and y
STOREYS, HEIGHT = 10, 3.4  # storeys above ground, storey height
SLAB = 0.3
MODULE = 1.5  # facade module
CORE = (15.0, 7.0, 21.0, 11.0)  # stair core: x0, y0, x1, y1

CONCRETE = [0.72, 0.71, 0.68]
STEEL = [0.32, 0.34, 0.37]
PANEL = [0.86, 0.84, 0.8]
GLASS = [0.5, 0.68, 0.82]
WOOD = [0.6, 0.45, 0.3]
GREEN = [0.33, 0.52, 0.3]
GROUND = [0.58, 0.62, 0.5]

schemas = ifcforge.Schemas(os.path.join(ROOT, "schemas"))
with ifcforge.Model.new(schemas, "IFC4X3") as model:
    a = model.author
    storeys = [{"name": "Ground floor" if i == 0 else f"Level {i}", "elevation": i * HEIGHT} for i in range(STOREYS)]
    storeys.append({"name": "Roof", "elevation": STOREYS * HEIGHT})
    ids = a.project(name="Demo office building", unit="mm", site="Site", building="Office building", storeys=storeys)
    levels = ids["storeys"]
    site = ids["site"]

    def solid(size, at=(0, 0, 0)):
        """A box from its lower corner, as an extrusion of a rectangle."""
        (w, d, h), (x, y, z) = size, at
        return a.extrusion(profile={"rectangle": [w, d], "center": [x + w / 2, y + d / 2]}, depth=h,
                           position={"location": [0, 0, z]})["item"]

    def vertical(polygon, thickness, at=(0, 0, 0), holes=None, turned=False):
        """A polygon of the xz plane from `at`, extruded towards +y; turned
        half a turn about z."""
        profile = {"polygon": polygon}
        if holes:
            profile["holes"] = holes
        x, y, z = at
        if turned:
            position = {"location": [x, y, z], "axis": [0, 1, 0], "refDirection": [-1, 0, 0]}
        else:
            position = {"location": [x, y + thickness, z], "axis": [0, -1, 0], "refDirection": [1, 0, 0]}
        return a.extrusion(profile=profile, depth=thickness, position=position)["item"]

    maps = {}

    def copy(key, items, **motion):
        """A mapped copy of items: the first call defines it, later ones reuse it."""
        if key in maps:
            return a.instance(map=maps[key], **motion)["item"]
        made = a.instance(items=items, **motion)
        maps[key] = made["map"]
        return made["item"]

    def paint(items, color, transparency=None):
        a.color(items=items, color=color, transparency=transparency)

    def place(entity, name, level, items, **kw):
        return a.element(entity=entity, name=name, container=level, items=items, **kw)["element"]

    # Shared definitions: each is written once and mapped where it is used.
    column = a.cylinder(radius=0.3, height=HEIGHT - SLAB)["item"]
    paint([column], CONCRETE)

    # A window along x, from (0, 0, 0): frame with the glass in it.
    w, h = MODULE - 0.1, HEIGHT - SLAB - 1.0 - 0.25
    frame = vertical([[0, 0], [w, 0], [w, h], [0, h]], 0.08,
                     holes=[[[0.06, 0.06], [w - 0.06, 0.06], [w - 0.06, h - 0.06], [0.06, h - 0.06]]])
    pane = solid((w - 0.12, 0.02, h - 0.12), (0.06, 0.03, 0.06))
    paint([frame], STEEL)
    paint([pane], GLASS, transparency=0.55)

    trunk = a.cylinder(radius=0.18, height=2.4)["item"]
    crown = a.sphere(radius=1.8, position={"location": [0, 0, 3.6]})["item"]
    paint([trunk], WOOD)
    paint([crown], GREEN)

    # The site.
    ground = solid((LENGTH + 30, WIDTH + 30, 0.3), (-15, -15, -0.6))
    place("IfcGeographicElement", "Ground", site, [ground], predefined_type="TERRAIN")
    paint([ground], GROUND)
    for k, (x, y) in enumerate([(-8 + 6 * i, -9) for i in range(9)] + [(-9, 4), (-9, 13), (45, 4), (45, 13)]
                               + [(-8 + 6 * i, 27) for i in range(9)]):
        tree = copy("tree", [trunk, crown], scale=0.8 + 0.1 * (k % 4), rotate={"angle": 37 * k}, translate=[x, y, -0.3])
        place("IfcGeographicElement", "Tree", site, [tree], predefined_type="VEGETATION")

    columns_x = [3 + 6 * i for i in range(6)]
    columns_y = [3.0, 9.0, 15.0]
    x0, y0, x1, y1 = CORE
    for s in range(STOREYS):
        level = levels[s]

        # Floor slab with the hole of the stair core.
        slab = a.extrusion(profile={"polygon": [[0, 0], [LENGTH, 0], [LENGTH, WIDTH], [0, WIDTH]],
                                    "holes": [[[x0 + 0.25, y0 + 0.25], [x1 - 0.25, y0 + 0.25], [x1 - 0.25, y1 - 0.25], [x0 + 0.25, y1 - 0.25]]]},
                           depth=SLAB, position={"location": [0, 0, -SLAB]})["item"]
        place("IfcSlab", "Floor slab", level, [slab], predefined_type="FLOOR")
        paint([slab], CONCRETE)

        # Columns and beams.
        for x in columns_x:
            for y in columns_y:
                if x0 < x < x1 and y0 < y < y1:
                    continue
                place("IfcColumn", "Column", level, [copy("column", [column], translate=[x, y, 0])],
                      predefined_type="COLUMN")
        beams = []
        for y in columns_y:
            beams.append(a.box(size=[LENGTH - 6, 0.3, 0.5], position={"location": [3, y - 0.15, HEIGHT - SLAB - 0.5]})["item"])
        for x in columns_x:
            beams.append(a.box(size=[0.3, 12, 0.5], position={"location": [x - 0.15, 3, HEIGHT - SLAB - 0.5]})["item"])
        for beam in beams:
            place("IfcBeam", "Beam", level, [beam], predefined_type="BEAM")
        paint(beams, CONCRETE)

        # Facades: a spandrel panel and a head band on each side, windows between.
        sill, head = 1.0, HEIGHT - SLAB - 0.25
        for name, size, at, rotate, count in [
            ("South facade", (LENGTH, 0.25, 1), (0, -0.25, 0), 0, int(LENGTH / MODULE)),
            ("North facade", (LENGTH, 0.25, 1), (0, WIDTH, 0), 180, int(LENGTH / MODULE)),
            ("West facade", (0.25, WIDTH + 0.5, 1), (-0.25, -0.25, 0), 270, int(WIDTH / MODULE)),
            ("East facade", (0.25, WIDTH + 0.5, 1), (LENGTH, -0.25, 0), 90, int(WIDTH / MODULE)),
        ]:
            lower = solid(size, at)
            upper = solid((size[0], size[1], HEIGHT - SLAB - head), (at[0], at[1], head))
            place("IfcWall", name, level, [lower, upper], predefined_type="SOLIDWALL")
            paint([lower, upper], PANEL)
            for i in range(count):
                if rotate == 0:
                    origin = [0.05 + i * MODULE, -0.2, sill]
                elif rotate == 180:
                    origin = [LENGTH - 0.05 - i * MODULE, WIDTH + 0.2, sill]
                elif rotate == 90:
                    origin = [LENGTH + 0.2, 0.05 + i * MODULE, sill]
                else:
                    origin = [-0.2, WIDTH - 0.05 - i * MODULE, sill]
                window = copy("window", [frame, pane], rotate={"angle": rotate}, translate=origin)
                place("IfcWindow", "Window", level, [window], predefined_type="WINDOW")

        # Stair core: walls and two flights with a landing.
        core = [solid((x1 - x0, 0.25, HEIGHT - SLAB), (x0, y0, 0)), solid((x1 - x0, 0.25, HEIGHT - SLAB), (x0, y1 - 0.25, 0)),
                solid((0.25, y1 - y0 - 0.5, HEIGHT - SLAB), (x0, y0 + 0.25, 0)), solid((0.25, y1 - y0 - 0.5, HEIGHT - SLAB), (x1 - 0.25, y0 + 0.25, 0))]
        for item in core:
            place("IfcWall", "Core wall", level, [item], predefined_type="SHEAR")
        paint(core, CONCRETE)
        steps, rise, going = 10, HEIGHT / 20, 0.28
        teeth = [[0, 0]]
        for i in range(steps):
            teeth += [[i * going, (i + 1) * rise], [(i + 1) * going, (i + 1) * rise]]
        teeth += [[steps * going, steps * rise - 0.2], [0, -0.2]]
        up = vertical(teeth, 1.4, (x0 + 1.4, y0 + 0.3, 0))
        landing = solid((1.3, 3.4, 0.2), (x0 + 1.4 + steps * going, y0 + 0.3, steps * rise - 0.2))
        back = vertical(teeth, 1.4, (x0 + 1.4 + steps * going, y0 + 2.0, steps * rise), turned=True)
        place("IfcStair", "Stair", level, [up, landing, back], predefined_type="HALF_TURN_STAIR")
        paint([up, landing, back], [0.8, 0.79, 0.76])

        # Balconies on the south side, from the first floor up.
        if s > 0:
            for bx in (3.0, 27.0):
                deck = solid((6, 1.6, 0.2), (bx, -1.85, -0.2))
                place("IfcSlab", "Balcony", level, [deck], predefined_type="LANDING")
                paint([deck], CONCRETE)
                rail = a.polyline(points=[[bx + 0.05, -0.25, 1.05], [bx + 0.05, -1.8, 1.05], [bx + 5.95, -1.8, 1.05], [bx + 5.95, -0.25, 1.05]])["item"]
                handrail = a.pipe(path=rail, radius=0.03)["item"]
                glass = solid((5.9, 0.02, 0.95), (bx + 0.05, -1.81, 0.05))
                place("IfcRailing", "Railing", level, [handrail, glass], predefined_type="BALUSTRADE")
                paint([handrail], STEEL)
                paint([glass], GLASS, transparency=0.6)

    # The entrance canopy: a thin vault revolved half a turn, between the balconies.
    canopy = a.revolution(profile={"rectangle": [0.08, 4], "center": [1.6, 0]}, axis={"direction": [0, 1]}, angle=180,
                          position={"location": [18, -1.6, 2.6], "axis": [0, 0, -1], "refDirection": [0, 1, 0]})["item"]
    place("IfcRoof", "Entrance canopy", levels[0], [canopy], predefined_type="BARREL_ROOF")
    paint([canopy], STEEL)

    # Roof: slab, parapet, plant and water tanks.
    roof = levels[-1]
    top = solid((LENGTH + 0.5, WIDTH + 0.5, SLAB), (-0.25, -0.25, -SLAB))
    place("IfcRoof", "Roof", roof, [top], predefined_type="FLAT_ROOF")
    paint([top], CONCRETE)
    parapet = a.extrusion(profile={"polygon": [[-0.25, -0.25], [LENGTH + 0.25, -0.25], [LENGTH + 0.25, WIDTH + 0.25], [-0.25, WIDTH + 0.25]],
                                   "holes": [[[0, 0], [LENGTH, 0], [LENGTH, WIDTH], [0, WIDTH]]]}, depth=1.0)["item"]
    place("IfcWall", "Parapet", roof, [parapet], predefined_type="PARAPET")
    paint([parapet], PANEL)
    plant = [a.box(size=[5, 3, 2], position={"location": [5, 6, 0]})["item"],
             a.box(size=[3, 3, 1.5], position={"location": [26, 9, 0]})["item"]]
    for item in plant:
        place("IfcBuildingElementProxy", "Air handling unit", roof, [item])
    paint(plant, [0.62, 0.64, 0.66])
    for k, x in enumerate((12.5, 15.5)):
        tank = a.cylinder(radius=1.1, height=2.5, position={"location": [x, 13.5, 0]})["item"]
        lid = a.cone(radius=1.15, height=0.5, position={"location": [x, 13.5, 2.5]})["item"]
        place("IfcBuildingElementProxy", f"Water tank {k + 1}", roof, [tank, lid])
        paint([tank, lid], [0.78, 0.8, 0.82])
    core_top = solid((x1 - x0, y1 - y0, 2.6), (x0, y0, 0))
    place("IfcBuildingElementProxy", "Stair core head", roof, [core_top])
    paint([core_top], CONCRETE)

    a.georeference(crs="EPSG:25832", latitude=45.0703, longitude=7.6869, height=239, true_north=15)
    report = model.validate()
    assert report["valid"], report
    out = os.path.join(ROOT, "web", "demo.ifc")
    model.save(out)
    print(f"wrote {out}")
