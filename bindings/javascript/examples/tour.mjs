// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors
//
// A tour of the ifcforge JavaScript binding: every example of
// docs/javascript.md, run in Node on the buildingSMART samples.
//
//   node bindings/javascript/examples/tour.mjs <repository> <output directory>
//
// Every check is an assert; the script ends with "tour: every example ran".

import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, openSync, readFileSync, writeFileSync, writeSync, closeSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { randomBytes } from "node:crypto";

import {
  GEOMETRY_GLB,
  GEOMETRY_OBJ,
  IFCXML,
  IFCZIP,
  IFCZIP_XML,
  IfcError,
  STEP,
  enumItem,
  load,
  openSpill,
  ref,
  typed,
} from "../ifcforge.mjs";

const ROOT = process.argv[2] ?? ".";
const OUT = process.argv[3] ?? mkdtempSync(path.join(tmpdir(), "ifcforge-tour-"));
mkdirSync(OUT, { recursive: true });
const SAMPLE = path.join(ROOT, "samples", "4.0.2.1__ISO_Spec_-_ReferenceView_V1.2__wall-with-opening-and-window.ifc");
const SCENE = path.join(ROOT, "samples", "4.0.2.1__Simple-Scene__Building-Architecture.ifc");

// --- [library] ---------------------------------------------------------------
const ifc = await load(); // ifcforge.wasm next to ifcforge.mjs (or load(bytes), load(url))
console.log("ifcforge", ifc.version);
for (const entry of ifc.registry()) {
  if (entry.status === "current") console.log(entry.id, entry.file_schema, entry.release, entry.url);
}
console.log(ifc.detectSchema(SAMPLE)); // "IFC4_ADD2_TC1": a path (Node)
assert.equal(ifc.detectSchema(readFileSync(SAMPLE)), "IFC4_ADD2_TC1"); // or bytes

// --- [schemas] ---------------------------------------------------------------
// The module holds no files: give it the EXPRESS text of each schema it needs.
const schemas = ifc.schemas();
function addSchema(id) {
  schemas.addText(id, readFileSync(path.join(ROOT, "schemas", `${id}.exp`), "utf8"));
}
addSchema(ifc.detectSchema(SAMPLE));
addSchema("IFC2X3_TC1"); // for the migrations below
addSchema("IFC4X3_ADD2");

// --- [open] ------------------------------------------------------------------
// From a path (Node), read a slice at a time while the model lives.
const model = ifc.open(SAMPLE, schemas);
console.log(model.count, "instances");

// With a memory budget and progress.
const progress = (stage, done, total, detail) =>
  process.stdout.write(total ? `\r${stage}: ${Math.floor((100 * done) / total)}%` : `\r${stage}: ${done}`);
ifc.open(SAMPLE, schemas, { memoryBudget: 64 << 20, progress }).free();
console.log();

// From bytes (a Uint8Array or ArrayBuffer): copied once into the module.
const fromBytes = ifc.open(new Uint8Array(readFileSync(SAMPLE)), schemas);
assert.equal(fromBytes.count, model.count);
fromBytes.free();

// From any reader: { size, read(offset, length) -> Uint8Array }.
const data = readFileSync(SAMPLE);
const reader = { size: data.length, read: (offset, length) => data.subarray(offset, offset + length) };
const fromReader = ifc.open(reader, schemas);
assert.equal(fromReader.count, model.count);
fromReader.free();

// Strict reading: any reading problem is an error.
const strict = ifc.open(SAMPLE, schemas, { strict: true });
assert.equal(strict.info.reading_errors, 0);
strict.free();

// Errors are IfcError, with the code and its kind.
try {
  ifc.open(path.join(OUT, "missing.ifc"), schemas);
  assert.fail("a missing file is an error");
} catch (e) {
  console.log(e instanceof IfcError, e.kind, e.code, e.message);
}

// --- [info] ------------------------------------------------------------------
const info = model.info;
console.log(info.schema, info.format, info.instances); // IFC4 STEP (ISO 10303-21) 127
for (const record of info.header) console.log(record.name, JSON.stringify(record.params));
const fileName = info.header.find((r) => r.name === "FILE_NAME");
console.log("author:", fileName.params[2], "application:", fileName.params[5]);
assert.equal(model.schema, "IFC4");
assert.ok(info.reading_errors === 0 && !info.read_only);

// --- [enumerate] -------------------------------------------------------------
console.log(model.count); // every instance
const ids = model.ids(); // numbers, in file order
assert.ok(model.contains(ids[0]) && !model.contains(999999));
const walls = model.instancesOf("IfcWall"); // IfcWall and its subtypes
const exact = model.instancesOf("IfcWall", false); // IfcWall only
const elements = model.instancesOf("IfcBuildingElement"); // any abstract supertype
console.log(walls.length, exact.length, elements.length);
const wall = walls[0];
console.log(model.entityName(wall)); // "IfcWall"
assert.ok(model.isKindOf(wall, "IfcProduct") && !model.isKindOf(wall, "IfcSpace"));

// A census of the model.
const census = new Map();
for (const id of ids) {
  const name = model.entityName(id);
  census.set(name, (census.get(name) ?? 0) + 1);
}
for (const [name, n] of [...census].sort((a, b) => b[1] - a[1]).slice(0, 5)) {
  console.log(String(n).padStart(6), name);
}

// --- [read] ------------------------------------------------------------------
// Every explicit attribute at once.
const inst = model.instance(wall);
console.log(inst.id, inst.type);
for (const [name, value] of Object.entries(inst.attributes)) console.log(`  ${name} =`, JSON.stringify(value));

// One attribute: explicit, derived or inverse.
console.log(model.get(wall, "Name")); // "Wall for Test Example"
console.log(model.get(wall, "ObjectPlacement")); // { ref: 46 }
console.log(model.get(wall, "PredefinedType")); // null ($)
console.log(model.get(wall, "IsDefinedBy")); // inverse: [ { ref: 60 } ]
console.log(model.get(wall, "IfcRoot.Name")); // qualified by the declaring entity

// Values as they come back.
const placementOfWall = model.get(wall, "ObjectPlacement").ref;
const relative = model.get(placementOfWall, "RelativePlacement").ref;
const location = model.get(relative, "Location").ref;
console.log(model.get(location, "Coordinates")); // [ 0, 0, 0 ]
console.log(model.get(location, "Dim")); // 3: a derived attribute, evaluated

// Aggregates element by element.
const defines = model.get(wall, "IsDefinedBy")[0].ref;
console.log(model.aggregateLength(defines, "RelatedObjects"), model.aggregateGet(defines, "RelatedObjects", 0));

// Who references an instance.
console.log(model.usedIn(wall)); // every referencing instance
console.log(model.usedIn(wall, "IfcRelContainedInSpatialStructure.RelatedElements"));

// Unknown names are errors, not null.
assert.throws(() => model.get(wall, "Nmae"), (e) => e.kind === "value");

// Every kind of value, described.
function describe(v) {
  if (v === null) return "unset ($)";
  if (typeof v === "number") return `number ${v}`; // integers and reals alike
  if (typeof v === "string") return `string ${JSON.stringify(v)}`;
  if (Array.isArray(v)) return "list of " + v.map(describe).join(", ");
  if ("ref" in v) return `instance #${v.ref} (${model.entityName(v.ref)})`;
  if ("enum" in v) return `enumeration item ${v.enum}`; // also .T. .F. .U.
  if ("type" in v) return `${v.type} value ${describe(v.value)}`;
  if ("binary" in v) return `binary ${v.binary} (${v.bits} bits)`;
  if (v.derived) return "derived (*)";
  return JSON.stringify(v);
}
for (const p of model.instancesOf("IfcPropertySingleValue").slice(0, 3)) {
  console.log(model.get(p, "Name"), "->", describe(model.get(p, "NominalValue")));
}

// --- [query] -----------------------------------------------------------------
/** The ids in a reference or a list of references. */
const refs = (value) =>
  value == null ? [] : Array.isArray(value) ? value.filter((x) => x && "ref" in x).map((x) => x.ref) : "ref" in value ? [value.ref] : [];

/** BOOLEAN/LOGICAL items as true/false/null, SELECT values as their inner value. */
function plain(v) {
  if (Array.isArray(v)) return v.map(plain);
  if (v && typeof v === "object") {
    if ("enum" in v) return { T: true, F: false, U: null }[v.enum] ?? v.enum;
    if ("type" in v) return plain(v.value);
  }
  return v;
}

// The spatial structure, from the project down.
function tree(id, depth = 0) {
  console.log(`${"  ".repeat(depth)}#${id} ${model.entityName(id)} ${JSON.stringify(model.get(id, "Name"))}`);
  for (const rel of refs(model.get(id, "IsDecomposedBy"))) {
    for (const child of refs(model.get(rel, "RelatedObjects"))) tree(child, depth + 1);
  }
  if (model.isKindOf(id, "IfcSpatialStructureElement")) {
    for (const rel of refs(model.get(id, "ContainsElements"))) {
      for (const e of refs(model.get(rel, "RelatedElements"))) console.log(`${"  ".repeat(depth + 1)}#${e} ${model.entityName(e)}`);
    }
  }
}
for (const project of model.instancesOf("IfcProject")) tree(project);

// Where an element is: its storey (or other spatial element).
const container = (element) => {
  const [rel] = refs(model.get(element, "ContainedInStructure"));
  return rel === undefined ? null : model.get(rel, "RelatingStructure").ref;
};
console.log("container:", model.entityName(container(wall)));

// Property sets and quantities of an object.
function propertySets(obj) {
  const result = {};
  for (const rel of refs(model.get(obj, "IsDefinedBy"))) {
    if (!model.isKindOf(rel, "IfcRelDefinesByProperties")) continue;
    // A reference, or (IFC4 and later) a typed set of references.
    const definition = model.get(rel, "RelatingPropertyDefinition");
    for (const pset of refs(definition?.type ? definition.value : definition)) {
      const values = {};
      if (model.isKindOf(pset, "IfcPropertySet")) {
        for (const p of refs(model.get(pset, "HasProperties"))) {
          if (model.isKindOf(p, "IfcPropertySingleValue")) values[model.get(p, "Name")] = plain(model.get(p, "NominalValue"));
        }
      } else if (model.isKindOf(pset, "IfcElementQuantity")) {
        for (const q of refs(model.get(pset, "Quantities"))) {
          const a = model.instance(q).attributes;
          values[a.Name] = Object.entries(a).find(([k]) => k.endsWith("Value"))[1];
        }
      }
      result[model.get(pset, "Name")] = values;
    }
  }
  return result;
}
for (const [name, values] of Object.entries(propertySets(wall))) console.log(name, values);

// The type object, the materials, the openings and what fills them.
for (const rel of refs(model.get(wall, "IsTypedBy"))) console.log("type:", model.get(model.get(rel, "RelatingType").ref, "Name"));
for (const rel of refs(model.get(wall, "HasAssociations"))) {
  if (model.isKindOf(rel, "IfcRelAssociatesMaterial")) console.log("material:", model.entityName(model.get(rel, "RelatingMaterial").ref));
}
for (const rel of refs(model.get(wall, "HasOpenings"))) {
  const opening = model.get(rel, "RelatedOpeningElement").ref;
  for (const fill of refs(model.get(opening, "HasFillings"))) {
    const filler = model.get(fill, "RelatedBuildingElement").ref;
    console.log("opening filled by", model.entityName(filler), model.get(filler, "Name"));
  }
}

// The absolute position of a placement (translations only).
function origin(placement) {
  let [x, y, z] = [0, 0, 0];
  while (placement != null) {
    const rel = model.get(placement, "RelativePlacement").ref;
    const p = model.get(model.get(rel, "Location").ref, "Coordinates");
    [x, y, z] = [x + p[0], y + p[1], z + (p[2] ?? 0)];
    placement = model.get(placement, "PlacementRelTo")?.ref ?? null;
  }
  return [x, y, z];
}
console.log("wall origin:", origin(model.get(wall, "ObjectPlacement").ref));

// Finding instances by value: GlobalId, name, property value.
const byGuid = new Map(model.instancesOf("IfcRoot").map((i) => [model.get(i, "GlobalId"), i]));
assert.equal(byGuid.get(model.get(wall, "GlobalId")), wall);
const named = model.instancesOf("IfcProduct").filter((i) => (model.get(i, "Name") ?? "").includes("Wall"));
const external = model.instancesOf("IfcElement").filter((i) => propertySets(i).Pset_WallCommon?.IsExternal === true);
console.log(named.length, "named *Wall*,", external.length, "external");
assert.deepEqual(external, [wall]);

// --- [dictionary] ------------------------------------------------------------
for (const a of model.attributes("IfcWall")) {
  console.log(a.index, a.name, a.kind, a.type, a.optional ? "OPTIONAL" : "");
}
const wallInfo = model.entityInfo("IfcWall");
console.log(wallInfo.supertypes, wallInfo.subtypes, wallInfo.abstract, wallInfo.where_rules);
console.log(model.typeInfo("IfcWallTypeEnum").items);
console.log(model.typeInfo("IfcValue")); // select: members
console.log(model.typeInfo("IfcLabel")); // defined: underlying STRING(255)
const schemaInfo = model.schemaInfo();
console.log(schemaInfo.name, schemaInfo.entities.length, "entities", schemaInfo.types.length, "types");
for (const rule of schemaInfo.global_rules) console.log("rule", rule.name, "on", rule.entities);

// --- [edit] ------------------------------------------------------------------
/** A new IfcGloballyUniqueId: 128 random bits in IFC's 22-character base 64. */
function newGuid() {
  const chars = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_$";
  let n = BigInt("0x" + randomBytes(16).toString("hex")); // crypto.getRandomValues in browsers
  const out = [];
  for (let i = 0; i < 22; i++) {
    out.push(chars[Number(n & 63n)]);
    n >>= 6n;
  }
  return out.reverse().join("");
}

// Simple values: the declared type decides how a value is read.
model.set(wall, "Name", "Wall W-01"); // IfcLabel: a string
model.set(wall, "Description", null); // null unsets ($)
model.unset(wall, "Tag");
model.set(wall, "PredefinedType", "SOLIDWALL"); // an enumeration: a string...
model.set(wall, "PredefinedType", enumItem("SOLIDWALL")); // ...or { enum: ... }
assert.deepEqual(model.get(wall, "PredefinedType"), { enum: "SOLIDWALL" });

// Values are checked against the schema.
for (const [attribute, value] of [
  ["Name", 12], // not a string
  ["PredefinedType", "ROUND"], // not an item of IfcWallTypeEnum
  ["GlobalId", "short"], // IfcGloballyUniqueId is 22 characters
  ["ObjectPlacement", ref(wall)], // an IfcWall is not an IfcObjectPlacement
  ["IsDefinedBy", []], // inverse attributes follow the relationships
]) {
  assert.throws(() => model.set(wall, attribute, value), (e) => (console.log("refused:", e.message), e.kind === "value"));
}

// New instances: attributes by name; the others start unset.
const point = model.create("IfcCartesianPoint", { Coordinates: [1000, 0, 0] });
const axis = model.create("IfcAxis2Placement3D", { Location: ref(point) });
const placement = model.create("IfcLocalPlacement", {
  PlacementRelTo: model.get(wall, "ObjectPlacement"),
  RelativePlacement: ref(axis),
});
const owner = model.get(wall, "OwnerHistory");
const column = model.create("IfcColumn", {
  GlobalId: newGuid(),
  OwnerHistory: owner,
  Name: "C-01",
  ObjectPlacement: ref(placement),
  PredefinedType: "COLUMN",
});
const beam = model.create("IfcBeam", { GlobalId: newGuid(), Name: "B-01" });

// SELECT values: a defined type is given with its type name.
const height = model.create("IfcPropertySingleValue", { Name: "Height", NominalValue: typed("IfcPositiveLengthMeasure", 3000) });
const fire = model.create("IfcPropertySingleValue", { Name: "FireRating", NominalValue: typed("IfcLabel", "REI 60") });
const loadBearing = model.create("IfcPropertySingleValue", { Name: "LoadBearing", NominalValue: typed("IfcBoolean", true) });
const pset = model.create("IfcPropertySet", {
  GlobalId: newGuid(),
  OwnerHistory: owner,
  Name: "Pset_ColumnCommon",
  HasProperties: [ref(height), ref(fire), ref(loadBearing)],
});
model.create("IfcRelDefinesByProperties", {
  GlobalId: newGuid(),
  OwnerHistory: owner,
  RelatedObjects: [ref(column)],
  RelatingPropertyDefinition: ref(pset),
});
console.log(propertySets(column)); // { Pset_ColumnCommon: { Height: 3000, FireRating: 'REI 60', LoadBearing: true } }
assert.equal(propertySets(column).Pset_ColumnCommon.LoadBearing, true);

// Put the column in the wall's storey: extend the containment relationship.
const [contained] = refs(model.get(wall, "ContainedInStructure"));
model.aggregateAdd(contained, "RelatedElements", ref(column));
model.aggregateAdd(contained, "RelatedElements", ref(beam));
// Aggregates element by element.
model.aggregateInsert(pset, "HasProperties", 0, ref(fire)); // before index 0
model.aggregateRemove(pset, "HasProperties", 0);
model.aggregateSet(point, "Coordinates", 1, 250); // replace one element
assert.deepEqual(model.get(point, "Coordinates"), [1000, 250, 0]);

// Deleting removes every reference to the instance.
model.delete(beam);
assert.ok(!refs(model.get(contained, "RelatedElements")).includes(beam));

// Transactions: everything between begin and rollback is undone.
const before = model.count;
model.begin();
model.create("IfcCartesianPoint", { Coordinates: [0, 0] });
model.commit();
assert.equal(model.count, before + 1);
model.begin();
try {
  model.set(column, "Name", "temporary");
  throw new Error("cancel");
} catch {
  model.rollback();
}
assert.equal(model.get(column, "Name"), "C-01");

// Read-only access refuses every change.
model.readOnly = true;
assert.throws(() => model.set(wall, "Name", "x"), (e) => (console.log("read-only:", e.message), true));
model.readOnly = false;

// The header.
const header = model.info.header;
for (const record of header) {
  if (record.name === "FILE_NAME") {
    record.params[2] = ["Jane Designer"]; // author
    record.params[3] = ["Example Office"]; // organization
  }
}
model.setHeader(header);

// --- [validate] --------------------------------------------------------------
let report = model.validate(); // instances against the schema, and every rule
console.log("valid:", report.valid, report.instances.checked, "instances,", report.rules.evaluations, "rule evaluations");
assert.ok("valid" in model.validate({ rules: false })); // types, bounds, references only

// A problem of each kind.
model.set(column, "GlobalId", null); // mandatory attribute unset
const bad = model.create("IfcDirection", { DirectionRatios: [0, 0, 0] }); // a WHERE rule fails
report = model.validate({ maxItems: 20, progress: () => {} });
for (const d of report.instances.diagnostics) console.log(d.severity, `#${d.instance}`, d.message);
for (const f of report.rules.failures) console.log(f.kind, f.rule, f.message);
assert.equal(report.valid, false);
assert.equal(model.validateInstance(bad).rules.violations, 1); // one instance alone
model.delete(bad);
model.set(column, "GlobalId", newGuid());
assert.equal(model.validate().valid, true);

// --- [write] -----------------------------------------------------------------
// To a file (Node): the format is given, STEP by default.
model.save(path.join(OUT, "tour.ifc"));
model.save(path.join(OUT, "tour.ifcXML"), IFCXML);
model.save(path.join(OUT, "tour.ifcZIP"), IFCZIP, { progress: () => {} });

// In memory, any format (prefer writeTo or toBlob for large models).
const step = model.toBytes(); // STEP
const xml = model.toBytes(IFCXML);
const zipped = model.toBytes(IFCZIP);
const zippedXml = model.toBytes(IFCZIP_XML); // ifcZIP holding ifcXML
console.log(step.length, xml.length, zipped.length, zippedXml.length);
const blob = model.toBlob(IFCZIP); // a Blob, built a piece at a time
assert.equal(blob.size, zipped.length);

// Streamed, a piece at a time, to any sink.
const fd = openSync(path.join(OUT, "tour-streamed.ifcZIP"), "w");
model.writeTo(IFCZIP, (chunk) => writeSync(fd, chunk));
closeSync(fd);
const pieces = [];
model.writeTo(STEP, (chunk) => pieces.push(chunk)); // each chunk is a Uint8Array of its own
assert.deepEqual(Buffer.concat(pieces), Buffer.from(step));

// Read back: the same instances.
const again = ifc.open(zippedXml, schemas);
assert.equal(again.count, model.count);
again.free();

// --- [migrate] ---------------------------------------------------------------
const migration = model.migrate("IFC2X3", { validate: true });
report = migration.report;
console.log(report.source_schema, "->", report.target_schema, report.verdict);
for (const s of report.steps) console.log(s.from, "->", s.to, s.instances_written, "written");
for (const c of report.changes.filter((c) => c.loss)) console.log(c.kind, c.entity, c.attribute ?? "", c.count, c.examples);
console.log("valid after migration:", report.validation.valid);
writeFileSync(path.join(OUT, "tour-2x3.migration.html"), migration.html);
migration.model.save(path.join(OUT, "tour-2x3.ifc"));
migration.model.free();

const newer = model.migrate("IFC4X3", { memoryBudget: 64 << 20 });
assert.equal(newer.model.schema, "IFC4X3_ADD2");
newer.model.free();

for (const c of ifc.migrationPreview(schemas, "IFC4", "IFC2X3").slice(0, 5)) {
  console.log(c.kind, c.entity, c.attribute ?? "", c.loss ? "LOSS" : "");
}

// --- [geometry] --------------------------------------------------------------
{
  const scene = ifc.open(SCENE, schemas);
  const where = scene.location();
  const g = where.georeference;
  console.log(where.units.lengthName, where.coordinates, g.crs.name);
  console.log(g.eastings.toFixed(3), g.northings.toFixed(3), g.rotation.toFixed(6), g.scale);

  const shapes = scene.geometry();
  const triangles = shapes.reduce((n, s) => n + s.pieces.reduce((k, p) => k + p.indices.length / 3, 0), 0);
  console.log(shapes.length, "products,", triangles, "triangles");

  const [wall] = scene.geometry(scene.instancesOf("IfcWall").slice(0, 1));
  const m = wall.placement; // 16 numbers by column: product -> map coordinates
  const [x, y, z] = wall.pieces[0].positions;
  console.log(scene.entityName(wall.product), wall.pieces[0].color);
  console.log([
    m[0] * x + m[4] * y + m[8] * z + m[12],
    m[1] * x + m[5] * y + m[9] * z + m[13],
    m[2] * x + m[6] * y + m[10] * z + m[14],
  ].map((v) => +v.toFixed(3)));

  // A product at a time, as it is meshed: for viewers and large models.
  const sizes = [];
  scene.streamGeometry((s) => sizes.push(s.pieces.reduce((n, p) => n + p.indices.length / 3, 0)));
  console.log(sizes.length, "products streamed,", sizes.reduce((a, b) => a + b, 0), "triangles");

  const fd = openSync(path.join(OUT, "scene.glb"), "w");
  scene.writeGeometryTo(GEOMETRY_GLB, (chunk) => writeSync(fd, chunk));
  closeSync(fd);
  const obj = scene.geometryBytes(GEOMETRY_OBJ, { coordinates: "project", tolerance: 0.005 });
  assert.equal(obj[0], "#".charCodeAt(0));
  const local = scene.geometry(null, { coordinates: "project", openings: false });
  assert.equal(local.length, shapes.length);
  scene.free();
}

// --- [new] -------------------------------------------------------------------
{
  const m = ifc.create(schemas, "IFC4X3_ADD2");
  const pt = (...xyz) => ref(m.create("IfcCartesianPoint", { Coordinates: xyz }));
  const dir = (...xyz) => ref(m.create("IfcDirection", { DirectionRatios: xyz }));
  const place = (relativeTo = null, x = 0) =>
    m.create("IfcLocalPlacement", {
      ...(relativeTo ? { PlacementRelTo: ref(relativeTo) } : {}),
      RelativePlacement: ref(m.create("IfcAxis2Placement3D", { Location: pt(x, 0, 0) })),
    });
  const org = m.create("IfcOrganization", { Name: "Example Office" });
  const ownerHistory = ref(
    m.create("IfcOwnerHistory", {
      OwningUser: ref(m.create("IfcPersonAndOrganization", { ThePerson: ref(m.create("IfcPerson", { FamilyName: "Designer" })), TheOrganization: ref(org) })),
      OwningApplication: ref(
        m.create("IfcApplication", { ApplicationDeveloper: ref(org), Version: "1.0", ApplicationFullName: "ifcforge tour", ApplicationIdentifier: "tour" }),
      ),
      CreationDate: 1765324800, // seconds since 1970 (IfcTimeStamp)
    }),
  );
  const rooted = (name, more) => ({ GlobalId: newGuid(), OwnerHistory: ownerHistory, Name: name, ...more });
  const units = [
    ["LENGTHUNIT", "MILLI", "METRE"],
    ["AREAUNIT", null, "SQUARE_METRE"],
    ["VOLUMEUNIT", null, "CUBIC_METRE"],
    ["PLANEANGLEUNIT", null, "RADIAN"],
  ].map(([UnitType, Prefix, Name]) => ref(m.create("IfcSIUnit", { UnitType, Prefix, Name })));
  const context = m.create("IfcGeometricRepresentationContext", {
    ContextType: "Model",
    CoordinateSpaceDimension: 3,
    Precision: 1e-5,
    // Axis and RefDirection go together.
    WorldCoordinateSystem: ref(m.create("IfcAxis2Placement3D", { Location: pt(0, 0, 0), Axis: dir(0, 0, 1), RefDirection: dir(1, 0, 0) })),
  });
  const project = m.create(
    "IfcProject",
    rooted("Tour project", { RepresentationContexts: [ref(context)], UnitsInContext: ref(m.create("IfcUnitAssignment", { Units: units })) }),
  );
  const sitePlace = place();
  const site = m.create("IfcSite", rooted("Site", { ObjectPlacement: ref(sitePlace), CompositionType: "ELEMENT" }));
  const buildingPlace = place(sitePlace);
  const building = m.create("IfcBuilding", rooted("Building", { ObjectPlacement: ref(buildingPlace), CompositionType: "ELEMENT" }));
  const storeyPlace = place(buildingPlace);
  const storey = m.create("IfcBuildingStorey", rooted("Ground floor", { ObjectPlacement: ref(storeyPlace), CompositionType: "ELEMENT", Elevation: 0 }));
  for (const [parent, child] of [[project, site], [site, building], [building, storey]]) {
    m.create("IfcRelAggregates", rooted(null, { RelatingObject: ref(parent), RelatedObjects: [ref(child)] }));
  }
  const newWalls = [0, 1, 2].map((i) =>
    ref(m.create("IfcWall", rooted(`W-0${i + 1}`, { ObjectPlacement: ref(place(storeyPlace, 5000 * i)), PredefinedType: "STANDARD" }))),
  );
  m.create("IfcRelContainedInSpatialStructure", rooted(null, { RelatedElements: newWalls, RelatingStructure: ref(storey) }));
  const r = m.validate();
  for (const f of r.rules.failures) console.log(f.message);
  assert.equal(r.valid, true, JSON.stringify(r));
  m.save(path.join(OUT, "tour-new.ifc"));
  m.free();
}

// --- [large] -----------------------------------------------------------------
{
  const spill = await openSpill(); // a temporary file in Node, an OPFS file in a browser worker
  schemas.setSpill(spill);
  const m = ifc.open(SCENE, schemas, { memoryBudget: 1 << 20 }); // read a slice at a time
  for (const w of m.instancesOf("IfcWall")) m.set(w, "Name", "renamed");
  const out = openSync(path.join(OUT, "tour-large.ifcZIP"), "w");
  m.writeTo(IFCZIP, (chunk) => writeSync(out, chunk));
  closeSync(out);
  m.free();
  schemas.setSpill(null);
  await spill.close();
}

model.free();
schemas.free();
console.log("tour: every example ran");
