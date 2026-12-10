// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors
//
// Tests of the JavaScript binding on a sample file (node --test). The
// module is ../ifcforge.wasm, or IFCFORGE_WASM; schemas and samples come
// from the repository (scripts/fetch-schemas.sh, scripts/fetch-samples.sh).

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import path from "node:path";

import { IFCXML, IFCZIP, IFCZIP_XML, IfcError, STEP, load, openSpill, ref, typed } from "../ifcforge.mjs";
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
