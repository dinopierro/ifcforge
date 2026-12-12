# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Dino Pierro and ifcforge contributors
"""Tests of the Python binding on a sample file. Run from bindings/python:

    IFCFORGE_LIBRARY=../../target/release/libifcforge.dylib python3 -m unittest -v

The schemas (scripts/fetch-schemas.sh) and samples (scripts/fetch-samples.sh)
are read from the repository.
"""

import json
import os
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "..", "..", ".."))
sys.path.insert(0, os.path.join(HERE, ".."))

if "IFCFORGE_LIBRARY" not in os.environ:
    for name in ("libifcforge.dylib", "libifcforge.so", "ifcforge.dll"):
        path = os.path.join(ROOT, "target", "release", name)
        if os.path.exists(path):
            os.environ["IFCFORGE_LIBRARY"] = path
            break

import ifcforge  # noqa: E402

SCHEMAS = os.path.join(ROOT, "schemas")
SAMPLE = os.path.join(
    ROOT,
    "samples",
    "4.0.2.1__ISO_Spec_-_ReferenceView_V1.2__wall-with-opening-and-window.ifc",
)


class BindingTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.schemas = ifcforge.Schemas(SCHEMAS)

    def open(self, **kw):
        return ifcforge.Model.open(SAMPLE, self.schemas, **kw)

    def test_library(self):
        self.assertTrue(ifcforge.version())
        ids = [e["id"] for e in ifcforge.registry()]
        self.assertIn("IFC4X3_ADD2", ids)
        self.assertTrue(ifcforge.detect_schema(SAMPLE).startswith("IFC4"))
        head = b"ISO-10303-21;\nHEADER;FILE_SCHEMA(('IFC2X3'));ENDSEC;"
        self.assertEqual(ifcforge.detect_schema(head), "IFC2X3_TC1")

    def test_navigating(self):
        stages = []
        with self.open(progress=lambda s, d, t, x: stages.append(s)) as m:
            self.assertIn("reading", stages)
            self.assertEqual(m.schema, "IFC4")
            self.assertGreater(len(m), 0)
            self.assertEqual(len(m.ids()), len(m))
            walls = m.instances_of("IfcWall")
            self.assertTrue(walls)
            wall = walls[0]
            self.assertIn(wall, m)
            self.assertNotIn(10**12, m)
            self.assertTrue(m.entity_name(wall).startswith("IfcWall"))
            self.assertTrue(m.is_kind_of(wall, "IfcProduct"))
            self.assertFalse(m.is_kind_of(wall, "IfcSlab"))
            names = {a["name"]: a for a in m.attributes("IfcWall")}
            self.assertEqual(names["GlobalId"]["kind"], "explicit")
            self.assertEqual(names["ContainedInStructure"]["kind"], "inverse")
            inst = m.instance(wall)
            self.assertEqual(list(inst["attributes"])[0], "GlobalId")
            self.assertIsInstance(m.get(wall, "GlobalId"), str)
            rels = m.get(wall, "ContainedInStructure")
            self.assertEqual(len(rels), 1)
            self.assertIn(rels[0]["ref"], m.used_in(wall))
            with self.assertRaises(ifcforge.Error) as e:
                m.instances_of("NoSuchEntity")
            self.assertEqual(e.exception.kind, "schema")

    def test_editing_and_writing(self):
        with self.open() as m:
            n = len(m)
            wall = m.instances_of("IfcWall")[0]
            m.set(wall, "Name", "Wall from Python é")
            self.assertEqual(m.get(wall, "Name"), "Wall from Python é")
            with self.assertRaises(ifcforge.Error) as e:
                m.set(wall, "Name", 3)
            self.assertEqual(e.exception.kind, "value")
            m.set(wall, "Description", None)
            self.assertIsNone(m.get(wall, "Description"))
            point = m.create("IfcCartesianPoint", Coordinates=[1, 2, 3])
            self.assertEqual(m.get(point, "Coordinates"), [1.0, 2.0, 3.0])
            self.assertEqual(m.get(point, "Dim"), 3)
            prop = m.create(
                "IfcPropertySingleValue",
                Name="Width",
                NominalValue=ifcforge.typed("IfcLengthMeasure", 0.25),
            )
            self.assertEqual(
                m.get(prop, "NominalValue"), {"type": "IFCLENGTHMEASURE", "value": 0.25}
            )
            m.delete(prop)
            self.assertEqual(len(m), n + 1)
            report = m.validate(rules=True)
            self.assertIn("valid", report)
            self.assertIsNotNone(report["rules"])
            for fmt in (ifcforge.STEP, ifcforge.IFCXML, ifcforge.IFCZIP, ifcforge.IFCZIP_XML):
                with ifcforge.Model.from_bytes(m.to_bytes(fmt), self.schemas, strict=True) as b:
                    self.assertEqual(len(b), n + 1)
            ifcx = json.loads(m.to_bytes(ifcforge.IFCX))
            self.assertEqual(ifcx["header"]["ifcxVersion"], "ifcx_alpha")
            self.assertTrue(
                any(
                    d.get("attributes", {}).get("bsi::ifc::prop::Name") == "Wall from Python é"
                    for d in ifcx["data"]
                )
            )
            # A second layer renames the wall.
            wall_path = next(
                d["path"]
                for d in ifcx["data"]
                if d.get("attributes", {}).get("bsi::ifc::prop::Name") == "Wall from Python é"
            )
            layer = {"header": {"id": "rename", "ifcxVersion": "ifcx_alpha"}, "imports": [], "schemas": {},
                     "data": [{"path": wall_path, "attributes": {"bsi::ifc::prop::Name": "Renamed"}}]}
            with tempfile.TemporaryDirectory() as d:
                a, b = os.path.join(d, "a.ifcx"), os.path.join(d, "b.ifcx")
                with open(a, "wb") as f:
                    f.write(m.to_bytes(ifcforge.IFCX))
                with open(b, "w", encoding="utf-8") as f:
                    json.dump(layer, f)
                with ifcforge.Model.open_layers([a, b], self.schemas) as layered:
                    names = [layered.get(w, "Name") for w in layered.instances_of("IfcWall")]
                    self.assertIn("Renamed", names)
                    self.assertNotIn("Wall from Python é", names)
            with tempfile.TemporaryDirectory() as d:
                path = os.path.join(d, "edited.ifcZIP")
                stages = []
                m.save(path, progress=lambda s, d, t, x: stages.append((s, d, t)))
                self.assertEqual(stages[-1], ("writing", n + 1, n + 1))
                with ifcforge.Model.open(path, self.schemas) as b:
                    self.assertEqual(b.get(wall, "Name"), "Wall from Python é")

    def test_new_model(self):
        with ifcforge.Model.new(self.schemas, "IFC4X3_ADD2") as m:
            p = m.create("IfcCartesianPoint", Coordinates=[0.0, 0.0, 0.0])
            a = m.create("IfcAxis2Placement3D", Location=ifcforge.ref(p))
            self.assertEqual(m.get(a, "Dim"), 3)
            text = m.to_bytes().decode()
            self.assertIn("#2=IFCAXIS2PLACEMENT3D(#1,$,$);", text)
            self.assertEqual(m.validate(rules=False)["instances"]["errors"], 0)

    def test_sdai_operations(self):
        with self.open() as m:
            wall = m.instances_of("IfcWall")[0]
            p = m.create("IfcCartesianPoint")
            m.aggregate_add(p, "Coordinates", 1)
            m.aggregate_add(p, "Coordinates", 3)
            m.aggregate_insert(p, "Coordinates", 1, 2)
            m.aggregate_set(p, "Coordinates", 2, 4)
            m.aggregate_remove(p, "Coordinates", 0)
            self.assertEqual(m.aggregate_len(p, "Coordinates"), 2)
            self.assertEqual(m.aggregate_get(p, "Coordinates", 1), 4.0)
            with self.assertRaises(ifcforge.Error):
                m.aggregate_add(p, "Coordinates", "x")
            n = len(m)
            with self.assertRaises(RuntimeError):
                with m.transaction():
                    m.set(wall, "Name", "undone")
                    m.delete(p)
                    raise RuntimeError("roll back")
            self.assertEqual(len(m), n)
            self.assertIn(p, m)
            self.assertNotEqual(m.get(wall, "Name"), "undone")
            with m.transaction():
                m.set(wall, "Name", "kept")
            self.assertEqual(m.get(wall, "Name"), "kept")
            m.read_only = True
            self.assertTrue(m.read_only)
            with self.assertRaises(ifcforge.Error):
                m.set(wall, "Name", "no")
            m.read_only = False
            rel = m.instances_of("IfcRelContainedInSpatialStructure")[0]
            before = m.aggregate_len(rel, "RelatedElements")
            m.delete(wall)
            self.assertEqual(m.aggregate_len(rel, "RelatedElements"), before - 1)
            self.assertTrue(m.validate_instance(p)["valid"])
            self.assertEqual(m.entity_info("IfcWall")["supertypes"], ["IfcBuildingElement"])
            self.assertEqual(m.type_info("IfcWallTypeEnum")["kind"], "enumeration")
            self.assertIn("IfcWall", m.schema_info()["entities"])

    def test_streams_and_spill(self):
        class Device:
            def __init__(self):
                self.data = bytearray()
                self.writes = 0

            def write(self, offset, data):
                if len(self.data) < offset + len(data):
                    self.data.extend(b"\0" * (offset + len(data) - len(self.data)))
                self.data[offset : offset + len(data)] = data
                self.writes += 1

            def read(self, offset, size):
                return bytes(self.data[offset : offset + size])

        schemas = ifcforge.Schemas(SCHEMAS)
        device = Device()
        schemas.set_spill(device)
        with open(SAMPLE, "rb") as f, ifcforge.Model.from_file(
            f, schemas, strict=True, memory_budget=1
        ) as m:
            wall = m.instances_of("IfcWall")[0]
            for i in range(2000):
                m.set(wall, "Name", "edit %d" % i)
            self.assertGreater(device.writes, 0)
            self.assertEqual(m.get(wall, "Name"), "edit 1999")
            self.assertTrue(m.validate()["valid"])
            chunks = []
            m.write_to(chunks.append, ifcforge.IFCZIP)
            self.assertEqual(b"".join(chunks), m.to_bytes(ifcforge.IFCZIP))
            with tempfile.TemporaryFile() as out:
                m.write_to(out, ifcforge.IFCXML)
                self.assertGreater(out.tell(), 0)

            def broken(_chunk):
                raise ValueError("disk full")

            with self.assertRaises(ValueError):
                m.write_to(broken)
        schemas.set_spill(None)
        schemas.close()

    def test_geometry(self):
        with self.open() as m:
            wall = m.instances_of("IfcWall")[0]
            [shape] = m.geometry([wall])
            self.assertEqual(shape["product"], wall)
            self.assertEqual(len(shape["placement"]), 16)
            piece = shape["pieces"][0]
            self.assertEqual(len(piece["positions"]) % 3, 0)
            self.assertEqual(len(piece["indices"]) % 3, 0)
            # The opening is cut: more triangles than the 12 of a box.
            self.assertGreater(len(piece["indices"]) // 3, 12)
            [whole] = m.geometry([wall], openings=False)
            self.assertEqual(len(whole["pieces"][0]["indices"]) // 3, 12)
            self.assertTrue(all(s["product"] for s in m.geometry()))
            where = m.location(coordinates="project")
            self.assertEqual(where["coordinates"], "project")
            self.assertAlmostEqual(where["units"]["length"], 0.001)
            steps = []
            glb = m.geometry_bytes(progress=lambda *a: steps.append(a))
            self.assertEqual(glb[:4], b"glTF")
            self.assertTrue(steps and steps[-1][0] == "geometry")
            chunks = []
            m.write_geometry_to(chunks.append, ifcforge.GEOMETRY_OBJ)
            self.assertEqual(b"".join(chunks), m.geometry_bytes(ifcforge.GEOMETRY_OBJ))
            streamed = []
            m.stream_geometry(streamed.append)
            bodies = [s for s in m.geometry() if s["placement"] is not None]
            self.assertEqual([s["product"] for s in streamed], [s["product"] for s in bodies])
            for a, b in zip(streamed, bodies):
                self.assertEqual([list(p["indices"]) for p in a["pieces"]], [p["indices"] for p in b["pieces"]])
                for pa, pb in zip(a["pieces"], b["pieces"]):
                    for x, y in zip(pa["positions"], pb["positions"]):
                        self.assertAlmostEqual(x, y, places=4)
            with self.assertRaises(RuntimeError):
                m.stream_geometry(lambda s: (_ for _ in ()).throw(RuntimeError("stop")))
            with self.assertRaises(ifcforge.Error):
                m.geometry(tolerance=-1)

    def test_textures(self):
        data = os.path.join(ROOT, "crates", "ifcforge-geometry", "tests", "data")
        with ifcforge.Model.open(os.path.join(data, "textures.ifc"), self.schemas) as m:
            [quad] = m.geometry([100])
            piece = quad["pieces"][0]
            self.assertEqual(piece["texture"], 20)
            self.assertEqual(len(piece["uv"]) * 3, len(piece["positions"]) * 2)
            streamed = []
            m.stream_geometry(streamed.append)
            [s] = [s for s in streamed if s["product"] == 100]
            self.assertEqual(s["pieces"][0]["texture"], 20)
            self.assertEqual(s["pieces"][0]["repeat"], (True, True))
            self.assertEqual(list(s["pieces"][0]["uv"]), piece["uv"])
            self.assertEqual(m.texture(21)[:8], b"\x89PNG\r\n\x1a\n")
            # Image files are read only from the folder given.
            with self.assertRaises(ifcforge.Error):
                m.texture(22)
            with open(os.path.join(data, "texture.png"), "rb") as f:
                self.assertEqual(m.texture(22, textureDir=data), f.read())
            with self.assertRaises(ifcforge.Error):
                m.texture(100)

    def test_geometry_parser_byte_at_a_time(self):
        import struct

        record = struct.pack("<Q16dI", 7, *[1.0 if i % 5 == 0 else 0.0 for i in range(16)], 1)
        record += struct.pack("<Q4fQIII", 9, -1, -1, -1, -1, 21, 0b011, 3, 1)
        record += struct.pack("<9f", 0, 0, 0, 1, 0, 0, 0, 1, 0)
        record += struct.pack("<6f", 0, 0, 1, 0, 0, 1) + struct.pack("<3I", 0, 1, 2)

        def text(s):
            b = s.encode()
            return struct.pack("<I", len(b)) + b + b"\0" * (-len(b) % 4)

        # A line of two points, a text, a spot light.
        record += struct.pack("<IQ4fI6f", 1, 4, -1, -1, -1, -1, 2, 0, 0, 0, 1, 1, 0)
        ident = [1.0 if i % 5 == 0 else 0.0 for i in range(16)]
        record += struct.pack("<IQ4f16f3fI", 1, 6, 1, 0, 0, 1, *ident, 0.5, -1, -1, 1)
        record += text("A1") + text("") + text("Arial")
        light = (1, 1, 1, 0.5, -1, 0, 0, 3, 0, 0, -1, 10, 1, 0, 0, 0.5, 0.25, 2, -1, -1)
        record += struct.pack("<IQI20f", 1, 8, 3, *light) + text("lamp")
        record += struct.pack("<IQI", 1, 5, 3) + b"bad\0"
        stream = b"IFCGEOM\0" + struct.pack("<II", 3, 0) + record
        for step in (1, 3, 7, len(stream)):
            shapes = []
            parser = ifcforge.GeometryParser(shapes.append)
            for at in range(0, len(stream), step):
                parser.push(stream[at : at + step])
            parser.end()
            [s] = shapes
            self.assertEqual(s["product"], 7)
            self.assertEqual(s["pieces"][0]["item"], 9)
            self.assertIsNone(s["pieces"][0]["color"])
            self.assertEqual(list(s["pieces"][0]["indices"]), [0, 1, 2])
            self.assertEqual(s["pieces"][0]["texture"], 21)
            self.assertEqual(s["pieces"][0]["repeat"], (True, False))
            self.assertEqual(list(s["pieces"][0]["uv"]), [0, 0, 1, 0, 0, 1])
            self.assertEqual(s["errors"], [{"instance": 5, "message": "bad"}])
            self.assertEqual(list(s["lines"][0]["points"]), [0, 0, 0, 1, 1, 0])
            self.assertIsNone(s["lines"][0]["color"])
            [t] = s["texts"]
            self.assertEqual((t["text"], t["size"], t["extent"], t["path"], t["alignment"], t["font"]), ("A1", 0.5, None, "right", None, "Arial"))
            [li] = s["lights"]
            self.assertEqual((li["kind"], li["name"], li["position"], li["spreadAngle"]), ("spot", "lamp", [0, 0, 3], 0.5))
            self.assertIsNone(li["ambientIntensity"])
        cut = ifcforge.GeometryParser(lambda s: None)
        cut.push(stream[:40])
        with self.assertRaises(ValueError):
            cut.end()

    def test_federating(self):
        with self.open() as a, self.open() as b:
            old, _ = b.migrate("IFC2X3")
            with old:
                fed, report = ifcforge.federate(
                    [a, old], spatial="name", names=["a.ifc", "b.ifc"]
                )
                with fed:
                    self.assertEqual(fed.schema, a.schema)
                    self.assertEqual(len(fed.instances_of("IfcProject")), 1)
                    self.assertEqual(
                        len(fed.instances_of("IfcProduct")), len(a.instances_of("IfcProduct"))
                    )
                    self.assertEqual(report["files"][1]["migratedFrom"], "IFC2X3")
                    self.assertGreater(report["files"][1]["elementsMerged"], 0)
                with self.assertRaises(ifcforge.Error):
                    ifcforge.federate([a, old], spatial="nope")

    def test_migrating(self):
        preview = ifcforge.migration_preview(self.schemas, "IFC4", "IFC2X3")
        self.assertTrue(any(c["kind"] == "entity_dropped" and c["loss"] for c in preview))
        stages = []
        with self.open() as m:
            old, report = m.migrate(
                "IFC2X3", validate=True, progress=lambda s, d, t, x: stages.append(s)
            )
            with old:
                self.assertEqual(old.schema, "IFC2X3")
                self.assertEqual(m.schema, "IFC4")
                self.assertIn("converting instances", stages)
                self.assertEqual(report["target_schema"], "IFC2X3")
                self.assertTrue(report["validation"]["valid"])
                self.assertIn("<html", report["html"])
                back, report = old.migrate("IFC4X3", tables=True)
                with back:
                    self.assertEqual(back.schema, "IFC4X3_ADD2")
            with self.assertRaises(ifcforge.Error):
                m.migrate("IFC9")

    def test_geometry_from_primitives(self):
        import math

        for schema in ("IFC2X3", "IFC4", "IFC4X3"):
            with ifcforge.Model.new(self.schemas, schema) as m:
                a = m.author
                a.project(unit="mm")
                block = a.box(size=[2, 2, 2])["item"]
                drill = a.cylinder(radius=0.5, height=3, position={"location": [1, 1, -0.5]})["item"]
                drilled = a.boolean(op="difference", first=block, second=drill)["item"]
                self.assertAlmostEqual(a.measure(item=drilled)["volume"], 8 - math.pi * 0.5, delta=0.05)
                clipped = a.clip(item=block, location=[0, 0, 1], normal=[0, 0, 1])["item"]
                self.assertAlmostEqual(a.measure(item=clipped)["volume"], 4, places=6)
                moved = a.transform(item=block, scale=0.5, rotate={"angle": 45}, translate=[10, 0, 0])["item"]
                box = a.measure(item=moved)
                self.assertAlmostEqual(box["volume"], 1, places=6)
                self.assertAlmostEqual(box["centroid"][0], 10, places=6)
                torus = a.revolution(profile={"circle": 0.25, "center": [1, 0]}, axis={"direction": [0, 1]})["item"]
                self.assertAlmostEqual(a.measure(item=torus)["volume"], 2 * math.pi ** 2 * 0.0625, delta=0.03)
                arc = a.nurbs_curve(degree=2, points=[[1, 0], [1, 1], [0, 1]], weights=[1, math.sqrt(0.5), 1])
                self.assertEqual(bool(arc["notes"]), schema == "IFC2X3")
                back = a.polyline(points=[[0, 1], [0, 0], [1, 0]])["item"]
                outline = a.composite_curve(segments=[arc["item"], back])["item"]
                quarter = a.extrusion(profile={"curve": outline}, depth=1)["item"]
                self.assertAlmostEqual(a.measure(item=quarter)["volume"], math.pi / 4, delta=0.01)
                copy = a.instance(items=[drilled], translate=[0, 5, 0])
                for item in (drilled, clipped, moved, torus, quarter, copy["item"]):
                    a.element(entity="IfcBuildingElementProxy", items=[item])
                # Items no one representation type accepts together.
                a.element(entity="IfcBuildingElementProxy", items=[clipped, torus, copy["item"]])
                self.assertTrue(m.validate()["valid"])
                with self.assertRaises(ifcforge.Error):
                    a.boolean(op="xor", first=block, second=drill)

    def test_authoring_booleans_and_crs(self):
        cube = {
            "positions": [-1, -1, -1, 1, -1, -1, 1, 1, -1, -1, 1, -1, -1, -1, 1, 1, -1, 1, 1, 1, 1, -1, 1, 1],
            "indices": [0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7, 0, 1, 5, 0, 5, 4, 1, 2, 6, 1, 6, 5, 2, 3, 7, 2, 7, 6, 3, 0, 4, 3, 4, 7],
        }
        for schema in ("IFC2X3", "IFC4", "IFC4X3"):
            with ifcforge.Model.new(self.schemas, schema) as m:
                a = m.author
                ids = a.project(name="Test", unit="mm", storeys=[{"name": "Ground", "elevation": 0}])
                self.assertEqual(len(ids["storeys"]), 1)
                body = a.extrusion(profile={"rectangle": [5, 0.3]}, depth=3)
                wall = a.element(entity="IfcWall", items=[body["item"]], predefined_type="SOLIDWALL")
                hole = a.extrusion(profile={"rectangle": [1, 0.5]}, depth=2)
                a.opening(host=wall["element"], items=[hole["item"]], placement={"location": [0, 0, 0.5]})
                a.color(items=[body["item"]], color=[0.8, 0.8, 0.8])
                a.properties([wall["element"]], "Pset_WallCommon", {"IsExternal": True})
                geo = a.georeference(crs=32632, latitude=45.07, longitude=7.69, true_north=10)
                self.assertGreater(geo["eastings"], 390000)
                mesh = m.mesh(wall["element"], coordinates="project")
                self.assertAlmostEqual(mesh["volume"], 3.9, places=6)
                cut = ifcforge.mesh_boolean(mesh, cube, "difference")
                self.assertTrue(cut["closed"])
                item = a.mesh(positions=cut["positions"], indices=cut["indices"])
                proxy = a.element(entity="IfcBuildingElementProxy", items=[item["item"]], placement={"absolute": True})
                self.assertAlmostEqual(m.mesh(proxy["element"], coordinates="project")["volume"], cut["volume"], places=6)
                self.assertTrue(m.validate()["valid"])
                with self.assertRaises(ifcforge.Error):
                    a.run("nothing")
        self.assertEqual(ifcforge.crs_to_map("EPSG:32632", 45, 9)["easting"], 500000)
        self.assertEqual(ifcforge.crs_info(32632)["kind"], "Projected CRS")
        self.assertEqual(ifcforge.crs_find(45.07, 7.69)["utm"]["code"], 32632)
        there = ifcforge.crs_to_map("EPSG:32632", 45.07, 7.69)
        back = ifcforge.crs_to_latlon("EPSG:32632", there["easting"], there["northing"])
        self.assertAlmostEqual(back["latitude"], 45.07, places=9)
        self.assertAlmostEqual(back["longitude"], 7.69, places=9)
        mc = ifcforge.crs_map_conversion("EPSG:32632", 45.07, 7.69, unit="mm")
        self.assertEqual(mc["mapConversion"]["scale"], 0.001)


if __name__ == "__main__":
    unittest.main()
