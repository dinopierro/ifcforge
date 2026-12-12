// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors
//
// Tests of the JavaScript binding on a sample file (node --test). The
// module is ../ifcforge.wasm, or IFCFORGE_WASM; schemas and samples come
// from the repository (scripts/fetch-schemas.sh, scripts/fetch-samples.sh).

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { randomBytes } from "node:crypto";
import { fileURLToPath } from "node:url";
import path from "node:path";

import {
  geometryParser,
  GEOMETRY_GLB,
  GEOMETRY_OBJ,
  IFCXML,
  IFCZIP,
  IFCZIP_XML,
  IFCX,
  IfcError,
  STEP,
  load,
  openSpill,
  ref,
  typed,
} from "../ifcforge.mjs";
import { mkdtempSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const sample = path.join(root, "samples", "4.0.2.1__ISO_Spec_-_ReferenceView_V1.2__wall-with-opening-and-window.ifc");

const ifc = await load(process.env.IFCFORGE_WASM ? await readFile(process.env.IFCFORGE_WASM) : undefined);
const bytes = new Uint8Array(await readFile(sample));
const schemas = ifc.schemas();
for (const id of new Set([ifc.detectSchema(bytes), "IFC4X3_ADD2", "IFC2X3_TC1"])) {
  schemas.addText(id, await readFile(path.join(root, "schemas", `${id}.exp`), "utf8"));
}

test("library", () => {
  assert.ok(ifc.version);
  assert.ok(ifc.registry().some((e) => e.id === "IFC4X3_ADD2"));
  assert.match(ifc.detectSchema(bytes), /^IFC4/);
  const head = new TextEncoder().encode("ISO-10303-21;\nHEADER;FILE_SCHEMA(('IFC2X3'));ENDSEC;");
  assert.equal(ifc.detectSchema(head), "IFC2X3_TC1");
});

test("an ifcZIP larger than a MiB, read a slice at a time", () => {
  // The directory of a ZIP is at its end: detecting the schema must read
  // there, not only the first MiB.
  const m = ifc.open(bytes, schemas);
  let zip;
  try {
    for (let k = 0; k < 800; k++) {
      m.create("IfcPropertySingleValue", { Name: `P${k}`, Description: randomBytes(1500).toString("base64") });
    }
    zip = m.toBytes(IFCZIP);
  } finally {
    m.free();
  }
  assert.ok(zip.length > 1 << 20, `${zip.length} bytes`);
  const reads = [];
  const reader = {
    size: zip.length,
    read(offset, len) {
      reads.push(offset);
      return zip.subarray(offset, offset + len);
    },
  };
  assert.match(ifc.detectSchema(reader), /^IFC4/);
  assert.ok(reads.some((o) => o + (1 << 20) > zip.length), "the end of the archive was read");
  const again = ifc.open(reader, schemas);
  try {
    assert.equal(again.instancesOf("IfcPropertySingleValue").length >= 800, true);
  } finally {
    again.free();
  }
});

test("navigating", () => {
  const stages = [];
  const m = ifc.open(bytes, schemas, { progress: (s) => stages.push(s) });
  try {
    assert.ok(stages.includes("reading"));
    assert.equal(m.schema, "IFC4");
    assert.equal(m.ids().length, m.count);
    const [wall] = m.instancesOf("IfcWall");
    assert.ok(m.contains(wall));
    assert.ok(!m.contains(1e12));
    assert.match(m.entityName(wall), /^IfcWall/);
    assert.ok(m.isKindOf(wall, "IfcProduct"));
    assert.ok(!m.isKindOf(wall, "IfcSlab"));
    const attrs = m.attributes("IfcWall");
    assert.ok(attrs.some((a) => a.name === "ContainedInStructure" && a.kind === "inverse"));
    assert.equal(Object.keys(m.instance(wall).attributes)[0], "GlobalId");
    const rels = m.get(wall, "ContainedInStructure");
    assert.equal(rels.length, 1);
    assert.ok(m.usedIn(wall).includes(rels[0].ref));
    assert.throws(() => m.instancesOf("NoSuchEntity"), (e) => e instanceof IfcError && e.kind === "schema");
  } finally {
    m.free();
  }
});

test("editing and writing", () => {
  const m = ifc.open(bytes, schemas);
  try {
    const n = m.count;
    const [wall] = m.instancesOf("IfcWall");
    m.set(wall, "Name", "Wall from JavaScript é");
    assert.equal(m.get(wall, "Name"), "Wall from JavaScript é");
    assert.throws(() => m.set(wall, "Name", 3), (e) => e.kind === "value");
    m.unset(wall, "Description");
    assert.equal(m.get(wall, "Description"), null);
    const point = m.create("IfcCartesianPoint", { Coordinates: [1, 2, 3] });
    assert.deepEqual(m.get(point, "Coordinates"), [1, 2, 3]);
    assert.equal(m.get(point, "Dim"), 3);
    const prop = m.create("IfcPropertySingleValue", { Name: "Width", NominalValue: typed("IfcLengthMeasure", 0.25) });
    assert.deepEqual(m.get(prop, "NominalValue"), { type: "IFCLENGTHMEASURE", value: 0.25 });
    m.delete(prop);
    assert.equal(m.count, n + 1);
    const stages = [];
    const report = m.validate({ progress: (s) => stages.push(s) });
    assert.ok(report.rules);
    assert.ok(stages.includes("checking instances"));
    for (const format of [STEP, IFCXML, IFCZIP, IFCZIP_XML]) {
      const b = ifc.open(m.toBytes(format), schemas, { strict: true });
      assert.equal(b.count, n + 1);
      assert.equal(b.get(format === STEP || format === IFCZIP ? wall : b.instancesOf("IfcWall")[0], "Name"), "Wall from JavaScript é");
      b.free();
    }
    const ifcx = JSON.parse(new TextDecoder().decode(m.toBytes(IFCX)));
    assert.equal(ifcx.header.ifcxVersion, "ifcx_alpha");
    assert.ok(ifcx.data.some((d) => d.attributes?.["bsi::ifc::prop::Name"] === "Wall from JavaScript é"));
    // A second layer renames the wall.
    const path = ifcx.data.find((d) => d.attributes?.["bsi::ifc::prop::Name"] === "Wall from JavaScript é").path;
    const layer = { header: { id: "rename", ifcxVersion: "ifcx_alpha" }, imports: [], schemas: {}, data: [{ path, attributes: { "bsi::ifc::prop::Name": "Renamed" } }] };
    const layered = ifc.openLayers([m.toBytes(IFCX), new TextEncoder().encode(JSON.stringify(layer))], schemas);
    const names = layered.instancesOf("IfcWall").map((w) => layered.get(w, "Name"));
    assert.ok(names.includes("Renamed") && !names.includes("Wall from JavaScript é"));
    layered.free();
    assert.throws(() => ifc.openLayers([m.toBytes(STEP)], schemas), /not IFCX/);
  } finally {
    m.free();
  }
});

test("new model", () => {
  const m = ifc.create(schemas, "IFC4X3_ADD2");
  const p = m.create("IfcCartesianPoint", { Coordinates: [0.0, 0.0, 0.0] });
  const a = m.create("IfcAxis2Placement3D", { Location: ref(p) });
  assert.equal(m.get(a, "Dim"), 3);
  assert.match(new TextDecoder().decode(m.toBytes()), /#2=IFCAXIS2PLACEMENT3D\(#1,\$,\$\);/);
  m.free();
});

test("files read a slice at a time, spilling to a file", async () => {
  const spill = await openSpill();
  const spilled = ifc.schemas();
  for (const id of new Set([ifc.detectSchema(sample)])) {
    spilled.addText(id, await readFile(path.join(root, "schemas", `${id}.exp`), "utf8"));
  }
  let writes = 0;
  spilled.setSpill({
    write: (o, b) => {
      writes++;
      spill.write(o, b);
    },
    read: (o, b) => spill.read(o, b),
  });
  const m = ifc.open(sample, spilled, { strict: true, memoryBudget: 1 });
  try {
    const [wall] = m.instancesOf("IfcWall");
    for (let i = 0; i < 2000; i++) m.set(wall, "Name", `edit ${i}`);
    assert.ok(writes > 0, "the edit log spilled");
    assert.equal(m.get(wall, "Name"), "edit 1999");
    assert.equal(m.validate().valid, true);
    const dir = mkdtempSync(path.join(tmpdir(), "ifcforge-js-"));
    try {
      for (const [format, ext] of [[STEP, "ifc"], [IFCXML, "ifcXML"], [IFCZIP, "ifcZIP"]]) {
        const out = path.join(dir, `out.${ext}`);
        m.save(out, format);
        assert.ok(statSync(out).size > 0);
        const b = ifc.open(out, spilled);
        assert.equal(b.count, m.count);
        b.free();
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  } finally {
    m.free();
    spilled.free();
    spill.close();
  }
  assert.throws(() => ifc.open(path.join(root, "no-such-file.ifc"), schemas));
});

test("SDAI operations", () => {
  const m = ifc.open(bytes, schemas);
  try {
    const [wall] = m.instancesOf("IfcWall");
    const p = m.create("IfcCartesianPoint");
    m.aggregateAdd(p, "Coordinates", 1);
    m.aggregateAdd(p, "Coordinates", 3);
    m.aggregateInsert(p, "Coordinates", 1, 2);
    m.aggregateSet(p, "Coordinates", 2, 4);
    m.aggregateRemove(p, "Coordinates", 0);
    assert.equal(m.aggregateLength(p, "Coordinates"), 2);
    assert.equal(m.aggregateGet(p, "Coordinates", 1), 4);
    assert.throws(() => m.aggregateAdd(p, "Coordinates", "x"), (e) => e.kind === "value");

    const n = m.count;
    m.begin();
    m.set(wall, "Name", "undone");
    m.create("IfcCartesianPoint");
    m.delete(p);
    m.rollback();
    assert.equal(m.count, n);
    assert.ok(m.contains(p));
    assert.notEqual(m.get(wall, "Name"), "undone");
    assert.throws(() => m.commit());

    m.readOnly = true;
    assert.equal(m.readOnly, true);
    assert.throws(() => m.set(wall, "Name", "no"), (e) => e.kind === "value");
    m.readOnly = false;

    const [rel] = m.instancesOf("IfcRelContainedInSpatialStructure");
    const before = m.aggregateLength(rel, "RelatedElements");
    m.delete(wall);
    assert.equal(m.aggregateLength(rel, "RelatedElements"), before - 1);

    assert.equal(m.validateInstance(p).valid, true);
    const info = m.entityInfo("IfcWall");
    assert.deepEqual(info.supertypes, ["IfcBuildingElement"]);
    assert.equal(m.typeInfo("IfcLabel").kind, "defined");
    assert.ok(m.schemaInfo().entities.includes("IfcWall"));
    const chunks = [];
    const written = [];
    m.writeTo(IFCZIP, (c) => chunks.push(c.length), { progress: (s, d, t) => written.push([s, d, t]) });
    assert.deepEqual(written.at(-1), ["writing", m.count, m.count]);
    assert.ok(chunks.length > 0);
    assert.equal(chunks.reduce((a, b) => a + b, 0), m.toBytes(IFCZIP).length);
    assert.ok(m.toBlob(STEP).size > 0);
  } finally {
    m.free();
  }
});

test("geometry", () => {
  const m = ifc.open(bytes, schemas);
  try {
    const [wall] = m.instancesOf("IfcWall");
    const [shape] = m.geometry([wall]);
    assert.equal(shape.product, wall);
    assert.equal(shape.placement.length, 16);
    const triangles = (s) => s.pieces[0].indices.length / 3;
    assert.ok(triangles(shape) > 12, "the opening is cut");
    assert.equal(triangles(m.geometry([wall], { openings: false })[0]), 12);
    assert.ok(m.geometry().length >= 2);
    assert.equal(m.location({ coordinates: "project" }).coordinates, "project");
    const stages = [];
    const glb = m.geometryBytes(GEOMETRY_GLB, { progress: (s) => stages.push(s) });
    assert.equal(new TextDecoder().decode(glb.subarray(0, 4)), "glTF");
    assert.ok(stages.includes("geometry"));
    const obj = m.geometryBytes(GEOMETRY_OBJ);
    assert.match(new TextDecoder().decode(obj), /\nf /);
    // The stream gives the same shapes as the JSON.
    const streamed = [];
    m.streamGeometry((s) => streamed.push(s), { openings: true });
    const all = m.geometry().filter((s) => s.placement !== null);
    assert.equal(streamed.length, all.length);
    for (const [a, b] of streamed.map((s, i) => [s, all[i]])) {
      assert.equal(a.product, b.product);
      a.placement.forEach((v, i) => assert.ok(Math.abs(v - b.placement[i]) < 1e-9));
      assert.equal(a.pieces.length, b.pieces.length);
      a.pieces.forEach((p, i) => {
        assert.deepEqual(Array.from(p.indices), b.pieces[i].indices);
        p.positions.forEach((v, k) => assert.ok(Math.abs(v - b.pieces[i].positions[k]) < 1e-5));
      });
    }
    assert.throws(() => m.streamGeometry(() => { throw new Error("stop"); }), /stop/);
    assert.throws(() => m.geometry(null, { tolerance: -1 }), (e) => e instanceof IfcError && e.kind === "argument");
  } finally {
    m.free();
  }
});

test("textures", async () => {
  const data = path.join(root, "crates", "ifcforge-geometry", "tests", "data");
  const m = ifc.open(new Uint8Array(await readFile(path.join(data, "textures.ifc"))), schemas);
  try {
    const piece = m.geometry([100])[0].pieces[0];
    assert.equal(piece.texture, 20);
    assert.equal(piece.uv.length * 3, piece.positions.length * 2);
    const streamed = [];
    m.streamGeometry((s) => streamed.push(s));
    const quad = streamed.find((s) => s.product === 100).pieces[0];
    assert.equal(quad.texture, 20);
    assert.deepEqual(quad.repeat, [true, true]);
    assert.deepEqual(Array.from(quad.uv), piece.uv);
    assert.deepEqual(Array.from(m.texture(21).subarray(0, 4)), [0x89, 0x50, 0x4e, 0x47]);
    assert.throws(() => m.texture(22), (e) => e instanceof IfcError && e.kind === "not found");
  } finally {
    m.free();
  }
});

test("geometry stream parser, a byte at a time", () => {
  // Header, then one record: product 7, the identity, one piece (item 9,
  // no colour, 3 vertices, 1 triangle), one error ("bad", instance 5).
  const parts = [];
  const u32 = (v) => { const b = new Uint8Array(4); new DataView(b.buffer).setUint32(0, v, true); parts.push(b); };
  const u64 = (v) => { const b = new Uint8Array(8); new DataView(b.buffer).setBigUint64(0, BigInt(v), true); parts.push(b); };
  const f32 = (v) => { const b = new Uint8Array(4); new DataView(b.buffer).setFloat32(0, v, true); parts.push(b); };
  const f64 = (v) => { const b = new Uint8Array(8); new DataView(b.buffer).setFloat64(0, v, true); parts.push(b); };
  const str = (s) => { const b = new TextEncoder().encode(s); u32(b.length); parts.push(b, new Uint8Array((4 - (b.length % 4)) % 4)); };
  parts.push(new TextEncoder().encode("IFCGEOM\0"));
  u32(3);
  u32(0);
  u64(7);
  for (let i = 0; i < 16; i++) f64(i % 5 === 0 ? 1 : 0);
  u32(1);
  u64(9);
  for (let i = 0; i < 4; i++) f32(-1);
  u64(21);
  u32(0b011);
  u32(3);
  u32(1);
  for (const v of [0, 0, 0, 1, 0, 0, 0, 1, 0]) f32(v);
  for (const v of [0, 0, 1, 0, 0, 1]) f32(v);
  for (const v of [0, 1, 2]) u32(v);
  // A line of two points, a text, a spot light.
  u32(1);
  u64(4);
  for (let i = 0; i < 4; i++) f32(-1);
  u32(2);
  for (const v of [0, 0, 0, 1, 1, 0]) f32(v);
  u32(1);
  u64(6);
  for (const v of [1, 0, 0, 1]) f32(v);
  for (let i = 0; i < 16; i++) f32(i % 5 === 0 ? 1 : 0);
  for (const v of [0.5, -1, -1]) f32(v);
  u32(1);
  str("A1");
  str("");
  str("Arial");
  u32(1);
  u64(8);
  u32(3);
  for (const v of [1, 1, 1, 0.5, -1, 0, 0, 3, 0, 0, -1, 10, 1, 0, 0, 0.5, 0.25, 2, -1, -1]) f32(v);
  str("lamp");
  u32(1);
  u64(5);
  u32(3);
  parts.push(new Uint8Array([98, 97, 100, 0]));
  const stream = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  parts.reduce((at, p) => (stream.set(p, at), at + p.length), 0);
  for (const step of [1, 3, 7, stream.length]) {
    const shapes = [];
    const parser = geometryParser((s) => shapes.push(s));
    for (let at = 0; at < stream.length; at += step) parser.push(stream.slice(at, at + step));
    parser.end();
    assert.equal(shapes.length, 1);
    const [s] = shapes;
    assert.equal(s.product, 7);
    assert.deepEqual(Array.from(s.placement), [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
    assert.equal(s.pieces[0].item, 9);
    assert.equal(s.pieces[0].color, null);
    assert.deepEqual(Array.from(s.pieces[0].positions), [0, 0, 0, 1, 0, 0, 0, 1, 0]);
    assert.deepEqual(Array.from(s.pieces[0].indices), [0, 1, 2]);
    assert.equal(s.pieces[0].texture, 21);
    assert.deepEqual(s.pieces[0].repeat, [true, false]);
    assert.deepEqual(Array.from(s.pieces[0].uv), [0, 0, 1, 0, 0, 1]);
    assert.deepEqual(s.errors, [{ instance: 5, message: "bad" }]);
    assert.deepEqual(Array.from(s.lines[0].points), [0, 0, 0, 1, 1, 0]);
    assert.equal(s.lines[0].color, null);
    const [t] = s.texts;
    assert.deepEqual([t.text, t.size, t.extent, t.path, t.alignment, t.font], ["A1", 0.5, null, "right", null, "Arial"]);
    const [l] = s.lights;
    assert.deepEqual([l.kind, l.name, l.position, l.spreadAngle, l.ambientIntensity], ["spot", "lamp", [0, 0, 3], 0.5, null]);
  }
  const cut = geometryParser(() => {});
  cut.push(stream.slice(0, 40));
  assert.throws(() => cut.end());
  assert.throws(() => geometryParser(() => {}).push(new Uint8Array(16)));
});

test("migrating between schema versions", () => {
  const preview = ifc.migrationPreview(schemas, "IFC4", "IFC2X3");
  assert.ok(preview.some((c) => c.kind === "entity_dropped" && c.loss));
  const m = ifc.open(bytes, schemas);
  try {
    const stages = [];
    const old = m.migrate("IFC2X3", { validate: true, progress: (s) => stages.push(s) });
    try {
      assert.equal(old.model.schema, "IFC2X3");
      assert.equal(m.schema, "IFC4");
      assert.ok(stages.includes("converting instances"));
      assert.equal(old.report.target_schema, "IFC2X3");
      assert.ok(old.report.validation.valid);
      assert.match(old.html, /<html/);
      const back = old.model.migrate("IFC4X3");
      assert.equal(back.model.schema, "IFC4X3_ADD2");
      back.model.free();
    } finally {
      old.model.free();
    }
    assert.throws(() => m.migrate("IFC9"), (e) => e instanceof IfcError && e.kind === "schema");
  } finally {
    m.free();
  }
});

test("federating models", () => {
  const a = ifc.open(bytes, schemas);
  const b = ifc.open(bytes, schemas);
  const old = b.migrate("IFC2X3").model;
  try {
    const stages = [];
    const { model, report } = ifc.federate([a, old], {
      spatial: "name",
      elements: "globalid",
      names: ["a.ifc", "b.ifc"],
      progress: (s) => stages.push(s),
    });
    try {
      assert.equal(model.schema, a.schema);
      assert.equal(model.instancesOf("IfcProject").length, 1);
      assert.equal(model.instancesOf("IfcProduct").length, a.instancesOf("IfcProduct").length);
      assert.equal(report.files[1].name, "b.ifc");
      assert.equal(report.files[1].migratedFrom, "IFC2X3");
      assert.ok(report.files[1].elementsMerged > 0);
      assert.ok(stages.includes("matching"));
    } finally {
      model.free();
    }
    assert.throws(() => ifc.federate([a, b], { spatial: "nope" }), (e) => e instanceof IfcError && e.kind === "argument");
  } finally {
    a.free();
    b.free();
    old.free();
  }
});

test("geometry from primitives", () => {
  for (const schema of ["IFC2X3", "IFC4", "IFC4X3"]) {
    const m = ifc.create(schemas, schema);
    try {
      const a = m.author;
      a.project({ unit: "mm" });
      const block = a.box({ size: [2, 2, 2] }).item;
      const drill = a.cylinder({ radius: 0.5, height: 3, position: { location: [1, 1, -0.5] } }).item;
      const drilled = a.boolean({ op: "difference", first: block, second: drill }).item;
      assert.ok(Math.abs(a.measure({ item: drilled }).volume - (8 - Math.PI / 2)) < 0.05);
      const clipped = a.clip({ item: block, location: [0, 0, 1], normal: [0, 0, 1] }).item;
      assert.ok(Math.abs(a.measure({ item: clipped }).volume - 4) < 1e-6);
      const moved = a.transform({ item: block, scale: 0.5, rotate: { angle: 45 }, translate: [10, 0, 0] }).item;
      const mm = a.measure({ item: moved });
      assert.ok(Math.abs(mm.volume - 1) < 1e-6 && Math.abs(mm.centroid[0] - 10) < 1e-6);
      const mesh = a.itemMesh({ item: drilled });
      assert.ok(mesh.positions.length > 0 && mesh.closed);
      for (const item of [drilled, clipped, moved]) a.element({ entity: "IfcBuildingElementProxy", items: [item] });
      assert.ok(m.validate().valid);
      assert.throws(() => a.boolean({ op: "xor", first: block, second: drill }), (e) => e instanceof IfcError && e.kind === "argument");
    } finally {
      m.free();
    }
  }
});

test("authoring, mesh Booleans and coordinate reference systems", () => {
  const cube = {
    positions: new Float64Array([-1, -1, -1, 1, -1, -1, 1, 1, -1, -1, 1, -1, -1, -1, 1, 1, -1, 1, 1, 1, 1, -1, 1, 1]),
    indices: new Uint32Array([0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7, 0, 1, 5, 0, 5, 4, 1, 2, 6, 1, 6, 5, 2, 3, 7, 2, 7, 6, 3, 0, 4, 3, 4, 7]),
  };
  for (const schema of ["IFC2X3", "IFC4", "IFC4X3"]) {
    const m = ifc.create(schemas, schema);
    try {
      const a = m.author;
      const ids = a.project({ name: "Test", unit: "mm" });
      assert.equal(ids.storeys.length, 1);
      const body = a.extrusion({ profile: { rectangle: [5, 0.3] }, depth: 3 });
      const wall = a.element({ entity: "IfcWall", items: [body.item], predefinedType: "SOLIDWALL" });
      const hole = a.extrusion({ profile: { rectangle: [1, 0.5] }, depth: 2 });
      a.opening({ host: wall.element, items: [hole.item], placement: { location: [0, 0, 0.5] } });
      a.color({ items: [body.item], color: [0.8, 0.8, 0.8] });
      a.properties({ objects: [wall.element], name: "Pset_WallCommon", properties: { IsExternal: true } });
      const geo = a.georeference({ crs: 32632, latitude: 45.07, longitude: 7.69, trueNorth: 10 });
      assert.ok(geo.eastings > 390000);
      const mesh = m.mesh(wall.element, { coordinates: "project" });
      assert.ok(Math.abs(mesh.volume - 3.9) < 1e-6, `wall volume ${mesh.volume}`);
      const cut = ifc.meshBoolean(mesh, cube, "difference");
      assert.ok(cut.closed);
      const item = a.mesh({ positions: cut.positions, indices: cut.indices });
      const proxy = a.element({ entity: "IfcBuildingElementProxy", items: [item.item], placement: { absolute: true } });
      assert.ok(Math.abs(m.mesh(proxy.element, { coordinates: "project" }).volume - cut.volume) < 1e-6);
      assert.ok(m.validate().valid);
      assert.throws(() => a.run("nothing"), (e) => e instanceof IfcError && e.kind === "argument");
    } finally {
      m.free();
    }
  }
  assert.equal(ifc.crs.toMap("EPSG:32632", 45, 9).easting, 500000);
  assert.equal(ifc.crs.info(32632).kind, "Projected CRS");
  assert.equal(ifc.crs.find(45.07, 7.69).utm.code, 32632);
  const there = ifc.crs.toMap(32632, 45.07, 7.69);
  const back = ifc.crs.toLatLon(32632, there.easting, there.northing);
  assert.ok(Math.abs(back.latitude - 45.07) < 1e-9);
  assert.equal(ifc.crs.mapConversion("EPSG:32632", 45.07, 7.69, { unit: "mm" }).mapConversion.scale, 0.001);
});
