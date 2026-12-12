// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// The viewer's module Web Worker: opens the file a slice at a time (within
// the memory budget, spilling to OPFS), then streams the geometry a
// product at a time. Each product is placed in the scene's coordinates
// (map coordinates when the file is georeferenced, minus a rounded origin
// so 32-bit positions keep their precision) and packed into large batches
// that are handed to the page, which uploads them to the GPU and forgets
// them. Drawings go the same way: lines in batches of their own, texts
// placed in the scene's coordinates, and a small cross at each light. The
// model stays open to answer questions about picked products.

import { IFCX, IFCXML, IFCZIP, IFCZIP_XML, STEP, openSpill } from "./ifcforge.mjs?v=__BUILD__";
import { engine, reset, schemaText, schemasFor, start, step } from "./engine.js?v=__BUILD__";
import { describer } from "./describe.js?v=__BUILD__";

// Vertices per batch: large enough for few draw calls, small enough to
// keep the memory of a batch modest (about 20 MB). Textured batches, one
// per texture, are smaller.
const BATCH = 1 << 20;
const TEXTURED_BATCH = 1 << 16;

let model = null;
let spill = null;
// The schemas given to the model's library, and its memory budget: saving
// in another version adds the schemas it needs.
let loaded = new Set();
let budget = 0;
// The registry id of the model's schema (the base's for a federation).
let schemaId = "";
// The models federated into `model`, freed with it.
let sources = [];

/// A batch being filled: positions, colours (RGBA8), product slot per
/// vertex, indices and, for a textured batch, its texture and texture
/// coordinates.
class Batch {
  constructor(transparent, texture = null) {
    const size = texture === null ? BATCH : TEXTURED_BATCH;
    this.size = size;
    this.transparent = transparent;
    this.texture = texture;
    this.positions = new Float32Array(size * 3);
    this.colors = new Uint8Array(size * 4);
    this.slots = new Uint32Array(size);
    this.uv = texture === null ? null : new Float32Array(size * 2);
    this.indices = new Uint32Array(size * 3);
    this.vertices = 0;
    this.triangles = 0;
  }
  fits(v, t) {
    return this.vertices + v <= this.size && (this.triangles + t) * 3 <= this.indices.length;
  }
  /// Hands the batch to the page (its buffers are transferred).
  send() {
    if (this.vertices === 0) return;
    const p = this.positions.slice(0, this.vertices * 3);
    const c = this.colors.slice(0, this.vertices * 4);
    const s = this.slots.slice(0, this.vertices);
    const i = this.indices.slice(0, this.triangles * 3);
    const uv = this.uv ? this.uv.slice(0, this.vertices * 2) : null;
    postMessage(
      { type: "batch", transparent: this.transparent, texture: this.texture, positions: p, colors: c, slots: s, uv, indices: i },
      uv ? [p.buffer, c.buffer, s.buffer, uv.buffer, i.buffer] : [p.buffer, c.buffer, s.buffer, i.buffer],
    );
    this.vertices = 0;
    this.triangles = 0;
  }
}

/// A batch of line segments: positions, colours, slots, two indices a
/// segment.
class LineBatch {
  constructor() {
    this.size = BATCH >> 2;
    this.positions = new Float32Array(this.size * 3);
    this.colors = new Uint8Array(this.size * 4);
    this.slots = new Uint32Array(this.size);
    this.indices = new Uint32Array(this.size * 2);
    this.vertices = 0;
    this.segments = 0;
  }
  send() {
    if (this.vertices === 0) return;
    const p = this.positions.slice(0, this.vertices * 3);
    const c = this.colors.slice(0, this.vertices * 4);
    const s = this.slots.slice(0, this.vertices);
    const i = this.indices.slice(0, this.segments * 2);
    postMessage({ type: "lines", positions: p, colors: c, slots: s, indices: i }, [p.buffer, c.buffer, s.buffer, i.buffer]);
    this.vertices = 0;
    this.segments = 0;
  }
  /// Adds a polyline of points already in the scene's coordinates.
  add(points, rgba, slot) {
    const n = points.length / 3;
    if (n < 2) return;
    if (n > this.size) return;
    if (this.vertices + n > this.size) this.send();
    const base = this.vertices;
    this.positions.set(points, base * 3);
    for (let k = 0; k < n; k++) {
      this.colors.set(rgba, (base + k) * 4);
      this.slots[base + k] = slot;
    }
    for (let k = 0; k + 1 < n; k++) {
      this.indices[(this.segments + k) * 2] = base + k;
      this.indices[(this.segments + k) * 2 + 1] = base + k + 1;
    }
    this.vertices += n;
    this.segments += n - 1;
  }
}

const rgba8 = (c) => [0, 1, 2, 3].map((k) => Math.round(Math.min(1, Math.max(0, c[k])) * 255));
// Drawn lines with no colour, and the crosses marking lights.
const LINE = [38, 38, 38, 255];
const LIGHT = [245, 179, 1, 255];
// The half size of a light's cross and the height of a text with no size
// (metres).
const LIGHT_SIZE = 0.15;
const TEXT_SIZE = 0.25;

async function release() {
  try { model?.free(); } catch (e) {}
  model = null;
  for (const m of sources) {
    try { m.free(); } catch (e) {}
  }
  sources = [];
  if (spill) {
    const s = spill;
    spill = null;
    await s.close().catch(() => {});
  }
}

// The IFC generations, in order: federating models of several generations
// migrates them to the base's, through the ones in between.
/// The schemas the files need: their own and, when they are of several
/// IFC generations, the canonical schema of every generation in between
/// (from the registry, as the engine routes a migration).
function needed(registry, declared) {
  const ids = [...new Set(declared)];
  const gens = declared
    .map((id) => registry.find((e) => e.id === id)?.generation_index)
    .filter((g) => g !== undefined && g !== null);
  if (ids.length > 1 && gens.length) {
    const lo = Math.min(...gens);
    const hi = Math.max(...gens);
    for (const e of registry) {
      if (e.canonical && e.generation_index > lo && e.generation_index < hi && !ids.includes(e.id)) ids.push(e.id);
    }
  }
  return ids;
}

/// The IFCX version a file declares ("ifcx_alpha"), "" for IFCX without
/// one, null for another format: from its first bytes.
async function ifcxVersion(file) {
  try {
    const head = new TextDecoder().decode(await file.slice(0, 65536).arrayBuffer()).replace(/^\uFEFF/, "").trimStart();
    if (!head.startsWith("{") || !/"ifcx|ifcx_/i.test(head)) return null;
    return head.match(/"ifcxVersion"\s*:\s*"([^"]*)"/)?.[1] ?? "";
  } catch {
    return null;
  }
}

async function open(files, options) {
  await release();
  const ifc = await start();
  const declared = [];
  for (const file of files) {
    step("identify", 0, 0, `${file.name}: detecting the schema`);
    try {
      declared.push(ifc.detectSchema(file));
    } catch (e) {
      throw new Error(`${file.name} is not an IFC file this viewer can read (STEP, ifcXML, ifcZIP or IFCX): ${e && e.message ? e.message : e}`);
    }
  }
  step("identify", 1, 1, `schema ${[...new Set(declared)].join(", ")}`);
  const firstNeeded = needed(ifc.registry(), declared);
  const schemas = await schemasFor(firstNeeded);
  loaded = new Set(firstNeeded);
  schemaId = declared[0];
  step("storage", 0, 0, "opening a private file (OPFS) for data beyond the memory budget");
  try {
    spill = await openSpill();
    schemas.setSpill(spill);
    step("storage", 1, 1, "");
  } catch (e) {
    spill = null;
    step("storage", 1, 1, "not available: everything stays in memory");
  }
  const memoryBudget = options.memory_mib ? options.memory_mib * 1024 * 1024 : 0;
  budget = memoryBudget;
  let federation = null;
  if (files.length === 1) {
    model = ifc.open(files[0], schemas, { memoryBudget, progress: engine });
  } else if (options.layers) {
    // IFC5 (IFCX) layers composed into one model, the first the weakest.
    step("load", 0, 0, `composing ${files.length} IFCX layers`);
    model = ifc.openLayers(files, schemas, { memoryBudget, progress: engine });
  } else {
    // Several models of one project: merged into one, the first being the
    // base; the merged model is what is shown, described and saved.
    for (const file of files) {
      sources.push(ifc.open(file, schemas, { memoryBudget, progress: engine }));
    }
    const f = options.federation || {};
    const r = ifc.federate(sources, {
      spatial: f.spatial,
      elements: f.elements,
      tolerance: f.tolerance,
      names: files.map((x) => x.name),
      memoryBudget,
      progress: engine,
    });
    model = r.model;
    federation = r.report;
    for (const m of sources) m.free();
    sources = [];
  }
  const file = { name: files.length === 1 ? files[0].name : options.layers ? `${files.map((f) => f.name).join(" + ")} (layers)` : `${files[0].name} + ${files.length - 1} more` };
  const geometry = { coordinates: options.coordinates || "map", openings: options.openings !== false, spaces: !!options.spaces, drawings: options.drawings !== false };
  const location = model.location(geometry);
  const versions = await Promise.all(files.map(ifcxVersion));
  const ifcx = [...new Set(versions.filter((v) => v !== null))];
  const onlyIfcx = versions.every((v) => v !== null);
  const registry = ifc.registry().map((e) => ({ id: e.id, release: e.release, status: e.status, generation: e.generation_index }));
  postMessage({ type: "model", name: file.name, schema: model.schema, schemaId, registry, ifcx: ifcx.length ? ifcx : null, onlyIfcx, instances: model.count, location, version: ifc.version, federation });

  const opaque = new Batch(false);
  const clear = new Batch(true);
  const lineBatch = new LineBatch();
  let texts = [];
  let lineCount = 0, textCount = 0, lightCount = 0;
  const flushTexts = () => {
    if (texts.length) postMessage({ type: "texts", texts });
    texts = [];
  };
  // Textured batches by texture and transparency, and whether each
  // texture's image could be read (it is sent to the page once).
  const texturedBatches = new Map();
  const images = new Map();
  const imageOf = (id, product) => {
    if (!images.has(id)) {
      let ok = false;
      try {
        const data = model.texture(id);
        const mime = data[0] === 0xff ? "image/jpeg" : "image/png";
        postMessage({ type: "texture", id, data, mime }, [data.buffer]);
        ok = true;
      } catch (e) {
        if (errors.length < 1000) errors.push({ product, instance: id, message: `texture: ${e && e.message ? e.message : e}` });
      }
      images.set(id, ok);
    }
    return images.get(id);
  };
  // Products by slot (the per-vertex number the page uses for picking,
  // hiding and highlighting), with their entity, sent in groups.
  let slots = [];
  let entities = [];
  let next = 0;
  let origin = null;
  const lo = [Infinity, Infinity, Infinity];
  const hi = [-Infinity, -Infinity, -Infinity];
  let triangles = 0;
  const errors = [];
  const flushSlots = () => {
    if (slots.length) postMessage({ type: "products", first: next - slots.length, ids: slots, entities });
    slots = [];
    entities = [];
  };
  model.streamGeometry((shape) => {
    for (const e of shape.errors) if (errors.length < 1000) errors.push({ product: shape.product, ...e });
    if (shape.pieces.length === 0 && shape.lines.length === 0 && shape.texts.length === 0 && shape.lights.length === 0) return;
    const m = shape.placement;
    // The origin: the first product's position, rounded to 100 m, so every
    // coordinate the GPU sees is small.
    if (origin === null) origin = [12, 13, 14].map((k) => Math.round(m[k] / 100) * 100);
    const slot = next++;
    slots.push(shape.product);
    entities.push(model.entityName(shape.product));
    const tx = m[12] - origin[0];
    const ty = m[13] - origin[1];
    const tz = m[14] - origin[2];
    for (const piece of shape.pieces) {
      const textured = piece.uv !== null && piece.texture !== null && imageOf(piece.texture, shape.product);
      const c = piece.color ?? (textured ? [1, 1, 1, 1] : [0.8, 0.8, 0.8, 1]);
      let target = c[3] < 0.999 ? clear : opaque;
      if (textured) {
        const key = `${piece.texture}:${target.transparent}`;
        if (!texturedBatches.has(key)) {
          texturedBatches.set(key, new Batch(target.transparent, piece.texture));
          postMessage({ type: "repeat", id: piece.texture, repeat: piece.repeat });
        }
        target = texturedBatches.get(key);
      }
      const v = piece.positions.length / 3;
      const t = piece.indices.length / 3;
      if (v === 0 || t === 0) continue;
      if (v > target.size || t > target.size) {
        errors.push({ product: shape.product, instance: piece.item, message: "too large to draw" });
        continue;
      }
      if (!target.fits(v, t)) target.send();
      const base = target.vertices;
      const P = target.positions;
      const src = piece.positions;
      for (let k = 0; k < v; k++) {
        const x = src[3 * k], y = src[3 * k + 1], z = src[3 * k + 2];
        const wx = m[0] * x + m[4] * y + m[8] * z + tx;
        const wy = m[1] * x + m[5] * y + m[9] * z + ty;
        const wz = m[2] * x + m[6] * y + m[10] * z + tz;
        const o = 3 * (base + k);
        P[o] = wx; P[o + 1] = wy; P[o + 2] = wz;
        if (wx < lo[0]) lo[0] = wx; if (wx > hi[0]) hi[0] = wx;
        if (wy < lo[1]) lo[1] = wy; if (wy > hi[1]) hi[1] = wy;
        if (wz < lo[2]) lo[2] = wz; if (wz > hi[2]) hi[2] = wz;
      }
      const r = Math.round(c[0] * 255), g = Math.round(c[1] * 255), b = Math.round(c[2] * 255), a = Math.round(c[3] * 255);
      for (let k = 0; k < v; k++) {
        const o = 4 * (base + k);
        target.colors[o] = r; target.colors[o + 1] = g; target.colors[o + 2] = b; target.colors[o + 3] = a;
        target.slots[base + k] = slot;
      }
      if (textured) target.uv.set(piece.uv, base * 2);
      // Mirrored placements turn the triangles inside out: flip them.
      const det = m[0] * (m[5] * m[10] - m[9] * m[6]) - m[4] * (m[1] * m[10] - m[9] * m[2]) + m[8] * (m[1] * m[6] - m[5] * m[2]);
      const I = target.indices;
      const at = target.triangles * 3;
      const src2 = piece.indices;
      for (let k = 0; k < t; k++) {
        const a0 = src2[3 * k] + base, a1 = src2[3 * k + 1] + base, a2 = src2[3 * k + 2] + base;
        I[at + 3 * k] = a0;
        I[at + 3 * k + 1] = det < 0 ? a2 : a1;
        I[at + 3 * k + 2] = det < 0 ? a1 : a2;
      }
      target.vertices += v;
      target.triangles += t;
      triangles += t;
    }
    // Drawings, in the scene's coordinates.
    const place = (x, y, z) => [
      m[0] * x + m[4] * y + m[8] * z + tx,
      m[1] * x + m[5] * y + m[9] * z + ty,
      m[2] * x + m[6] * y + m[10] * z + tz,
    ];
    const turn = (x, y, z) => [m[0] * x + m[4] * y + m[8] * z, m[1] * x + m[5] * y + m[9] * z, m[2] * x + m[6] * y + m[10] * z];
    const grow = (p) => {
      for (let a = 0; a < 3; a++) {
        if (p[a] < lo[a]) lo[a] = p[a];
        if (p[a] > hi[a]) hi[a] = p[a];
      }
    };
    for (const line of shape.lines) {
      const src = line.points;
      const out = new Float32Array(src.length);
      for (let k = 0; k < src.length; k += 3) {
        const w = place(src[k], src[k + 1], src[k + 2]);
        out.set(w, k);
        grow(w);
      }
      lineBatch.add(out, line.color ? rgba8(line.color) : LINE, slot);
      lineCount++;
    }
    for (const t of shape.texts) {
      const q = t.placement;
      const at = place(q[12], q[13], q[14]);
      grow(at);
      texts.push({
        slot,
        text: t.text,
        origin: at,
        x: turn(q[0], q[1], q[2]),
        y: turn(q[4], q[5], q[6]),
        size: t.size ?? (t.extent ? Math.min(t.extent[1], TEXT_SIZE) : TEXT_SIZE),
        color: t.color ? rgba8(t.color) : LINE,
        path: t.path,
        alignment: t.alignment,
        font: t.font,
      });
      textCount++;
      if (texts.length >= 4096) flushTexts();
    }
    for (const l of shape.lights) {
      lightCount++;
      if (l.kind === "ambient" || l.kind === "directional") continue;
      const c = place(l.position[0], l.position[1], l.position[2]);
      grow(c);
      for (let a = 0; a < 3; a++) {
        const p = new Float32Array([...c, ...c]);
        p[a] -= LIGHT_SIZE;
        p[3 + a] += LIGHT_SIZE;
        lineBatch.add(p, LIGHT, slot);
      }
    }
    if (slots.length >= 4096) flushSlots();
  }, { ...geometry, progress: engine });
  flushSlots();
  flushTexts();
  lineBatch.send();
  opaque.send();
  clear.send();
  for (const b of texturedBatches.values()) b.send();
  postMessage({
    type: "done",
    products: next,
    triangles,
    lines: lineCount,
    texts: textCount,
    lights: lightCount,
    origin: origin ?? [0, 0, 0],
    bounds: next ? { lo, hi } : null,
    errors,
  });
}

/// Writes the model shown (federated or not) to a private file (OPFS) and
/// hands it to the page to download: in `format`, and migrated to `target`
/// first when another IFC version is asked (IFC5 takes the classes of
/// IFC4.3, so an earlier model goes to IFC4.3).
async function save(name, format, target) {
  if (!model) throw new Error("no model to save");
  const ifc = await start();
  const FORMATS = { step: STEP, ifcxml: IFCXML, ifczip: IFCZIP, "ifczip-xml": IFCZIP_XML, ifcx: IFCX };
  const code = FORMATS[format] ?? STEP;
  const registry = ifc.registry();
  const gen = (id) => registry.find((e) => e.id === id)?.generation_index ?? -1;
  const ownId = schemaId || model.schema;
  if (format === "ifcx" && gen(target || ownId) < gen("IFC4X3_ADD2")) target = "IFC4X3_ADD2";
  let out = model;
  let migrated = null;
  let migration = null;
  try {
    if (target && target !== ownId) {
      for (const id of needed(registry, [ownId, target])) {
        if (loaded.has(id)) continue;
        const entry = registry.find((e) => e.id === id);
        if (!entry) throw new Error(`${id} is not a registered schema`);
        const text = await schemaText(entry);
        step("schema-load", 0, 0, `${id}: compiling`);
        model.schemas.addText(id, text);
        step("schema-load", 1, 1, "");
        loaded.add(id);
      }
      const m = model.migrate(target, { memoryBudget: budget, progress: engine });
      migrated = m.model;
      out = migrated;
      migration = { source: ownId, target, verdict: m.report?.verdict ?? null, losses: m.report?.losses ?? 0 };
    }
    const root = await navigator.storage.getDirectory();
    const entry = `ifcforge-save-${name}`;
    for await (const [n] of root.entries()) {
      if (n.startsWith("ifcforge-save-")) await root.removeEntry(n).catch(() => {});
    }
    const handle = await root.getFileHandle(entry, { create: true });
    const sync = await handle.createSyncAccessHandle();
    sync.truncate(0);
    let at = 0;
    try {
      out.writeTo(code, (chunk) => {
        let done = 0;
        while (done < chunk.length) done += sync.write(chunk.subarray(done), { at: at + done });
        at += chunk.length;
      }, { progress: engine });
      sync.flush();
    } finally {
      sync.close();
    }
    postMessage({ type: "saved", name, file: await handle.getFile(), migration });
  } finally {
    migrated?.free();
  }
}

/// What the page shows about a picked product (describe.js), with a
/// reader made once per model.
let reader = null;
function treeReader() {
  if (!reader || reader.model !== model) reader = { model, ...describer(model) };
  return reader;
}

function describe(id) {
  return treeReader().describe(id);
}

onmessage = async (event) => {
  const msg = event.data;
  try {
    if (msg.type === "open") {
      await open(msg.files ?? [msg.file], msg.options);
    } else if (msg.type === "save") {
      // A failed save leaves the model shown as it is.
      await save(msg.name, msg.format, msg.target).catch((e) => postMessage({ type: "save-failed", message: String(e && e.message ? e.message : e) }));
    } else if (msg.type === "tree") {
      // A failure here leaves the model shown as it is.
      let r = { nodes: [], more: 0 };
      try {
        if (model) r = treeReader().children(msg.id);
      } catch (e) {}
      postMessage({ type: "tree", id: msg.id, ...r });
    } else if (msg.type === "subtree") {
      let ids = [];
      try {
        if (model) ids = treeReader().subtree(msg.ids);
      } catch (e) {}
      postMessage({ type: "subtree", key: msg.key, ids });
    } else if (msg.type === "describe") {
      postMessage({ type: "described", info: describe(msg.id) });
    } else if (msg.type === "close") {
      await release();
    }
  } catch (e) {
    try { await release(); } catch (x) {}
    // A trap leaves the module unusable: load a fresh one next time.
    reset();
    postMessage({ type: "error", message: String(e && e.message ? e.message : e) });
  }
};
