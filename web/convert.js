// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// Conversion, in a module Web Worker: the file is read a slice at a time
// (FileReaderSync), migrated to another schema version if asked, and
// written to a file of the Origin Private File System, which the page then
// saves. Data beyond the memory budget spills to another OPFS file. Uses
// the module of the JavaScript binding (ifcforge.mjs, ifcforge.wasm).

import { load, openSpill, IFCXML, IFCZIP, IFCZIP_XML, STEP } from "./ifcforge.mjs?v=__BUILD__";

const FORMATS = {
  step: { code: STEP, ext: "ifc", type: "application/x-step" },
  ifcxml: { code: IFCXML, ext: "ifcXML", type: "application/xml" },
  ifczip: { code: IFCZIP, ext: "ifcZIP", type: "application/zip" },
  "ifczip-xml": { code: IFCZIP_XML, ext: "ifcZIP", type: "application/zip" },
};
// The IFC generations, in order, and the schema a migration goes through.
const GENERATIONS = [
  { key: "IFC2X3", id: "IFC2X3_TC1", match: /^IFC2X3|^IFC2X_|^IFC2X2|^IFC20|^IFC1/ },
  { key: "IFC4", id: "IFC4_ADD2_TC1", match: /^IFC4($|_)|^IFC2X4/ },
  { key: "IFC4X3", id: "IFC4X3_ADD2", match: /^IFC4X3|^IFC4X4/ },
];
const generation = (id) => GENERATIONS.findIndex((g) => g.match.test(id));
const OUTPUT = "ifcforge-output";
const decoder = new TextDecoder();

let ifc = null;
let last = { key: "", detail: "", at: 0 };

/// Tells the page about a step: at most every 50 ms, except when the step
/// or its detail changes or it ends.
function step(key, done, total, detail) {
  const now = performance.now();
  if (key === last.key && detail === last.detail && now - last.at < 50 && !(total > 0 && done >= total)) return;
  last = { key, detail, at: now };
  postMessage({ type: "step", key, done, total, detail });
}
const engine = (stage, done, total, detail) => step(stage, done, total, detail);

/// The body of `response`, reporting the bytes received as `key`.
async function download(response, key, detail) {
  const total = Number(response.headers.get("content-length")) || 0;
  if (!response.body) {
    const b = new Uint8Array(await response.arrayBuffer());
    step(key, b.length, b.length, detail);
    return b;
  }
  const r = response.body.getReader();
  const parts = [];
  let got = 0;
  step(key, 0, total, detail);
  for (;;) {
    const { done, value } = await r.read();
    if (done) break;
    parts.push(value);
    got += value.length;
    step(key, got, total >= got ? total : 0, detail);
  }
  const out = new Uint8Array(got);
  let at = 0;
  for (const p of parts) { out.set(p, at); at += p.length; }
  step(key, got, got, detail);
  return out;
}

async function start() {
  if (ifc) return;
  step("load", 0, 0, "ifcforge.wasm");
  const response = await fetch(new URL("ifcforge.wasm?v=__BUILD__", self.location.href));
  if (!response.ok) throw new Error(`loading the engine failed (${response.status})`);
  const bytes = await download(response, "load", "ifcforge.wasm");
  step("start", 0, 0, "compiling the WebAssembly module");
  ifc = await load(bytes);
  step("start", 1, 1, "");
}

const hex = (buf) => Array.from(new Uint8Array(buf), (b) => b.toString(16).padStart(2, "0")).join("");

/// The EXPRESS text of a registered schema: from the cache, else from its
/// pinned URL, checked against its SHA-256.
async function schemaText(entry) {
  const cache = "caches" in self ? await caches.open("ifcforge-schemas") : null;
  let response = cache ? await cache.match(entry.url) : null;
  let bytes;
  if (response) {
    bytes = await download(response, "schema-download", `${entry.id}, from the browser cache`);
  } else {
    step("schema-download", 0, 0, `${entry.id}: connecting to ${new URL(entry.url).host}`);
    response = await fetch(entry.url);
    if (!response.ok) throw new Error(`downloading ${entry.url} failed (${response.status})`);
    bytes = await download(response, "schema-download", `${entry.id} from ${new URL(entry.url).host}`);
  }
  step("schema-download", bytes.length, bytes.length, `${entry.id}: checking its SHA-256`);
  const sum = hex(await crypto.subtle.digest("SHA-256", bytes));
  if (entry.sha256 && sum !== entry.sha256) {
    if (cache) await cache.delete(entry.url);
    throw new Error(`${entry.id}: the downloaded schema does not match its pinned SHA-256`);
  }
  if (cache && !(await cache.match(entry.url))) {
    await cache.put(entry.url, new Response(bytes, { headers: { "content-type": "text/plain", "content-length": String(bytes.length) } }));
  }
  return decoder.decode(bytes);
}

/// The schemas a conversion needs: the file's, and every generation up
/// to the target.
function needed(source, target) {
  const ids = [source];
  if (!target) return ids;
  const a = generation(source);
  const b = GENERATIONS.findIndex((g) => g.key === target);
  if (a < 0 || b < 0) return ids;
  const [lo, hi] = a < b ? [a, b] : [b, a];
  for (let i = lo; i <= hi; i++) if (!ids.includes(GENERATIONS[i].id)) ids.push(GENERATIONS[i].id);
  return ids;
}

/// An OPFS file to write the result to, replacing any earlier one.
async function outputFile(name) {
  const root = await navigator.storage.getDirectory();
  for await (const [entry] of root.entries()) {
    if (entry.startsWith(OUTPUT)) await root.removeEntry(entry).catch(() => {});
  }
  const handle = await root.getFileHandle(name, { create: true });
  const sync = await handle.createSyncAccessHandle();
  sync.truncate(0);
  return { handle, sync };
}

onmessage = async (event) => {
  const { file, options } = event.data;
  let spill = null;
  let model = null;
  let migrated = null;
  try {
    await start();
    step("identify", 0, 0, `${file.name}: detecting the schema`);
    const declared = ifc.detectSchema(file);
    step("identify", 1, 1, `schema ${declared}`);
    const registry = ifc.registry();
    const schemas = ifc.schemas();
    for (const id of needed(declared, options.target)) {
      const entry = registry.find((e) => e.id === id);
      if (!entry) throw new Error(`${id} is not a registered schema`);
      const text = await schemaText(entry);
      step("schema-load", 0, 0, `${id}: compiling`);
      schemas.addText(id, text);
      step("schema-load", 1, 1, "");
    }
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
    model = ifc.open(file, schemas, { memoryBudget, progress: engine });
    let report = null;
    let html = null;
    let result = model;
    const source = model.schema;
    const wanted = GENERATIONS.find((g) => g.key === options.target);
    if (wanted && wanted.id !== declared) {
      const m = model.migrate(options.target, {
        memoryBudget,
        validate: options.validate,
        progress: engine,
      });
      migrated = m.model;
      result = migrated;
      report = m.report;
      html = m.html;
    }
    let validation = null;
    if (options.validate && !report) {
      const v = result.validate({ rules: true, maxItems: 20, progress: engine });
      validation = {
        valid: v.valid,
        errors: v.instances?.errors ?? 0,
        rules_violated: v.rules?.violations ?? 0,
      };
    }
    const format = FORMATS[options.format] || FORMATS.step;
    const base = file.name.replace(/\.(ifc|ifcxml|ifczip|xml|zip|stp|step|p21)$/i, "");
    const name = `${base}${report ? "." + result.schema : ""}.${format.ext}`;
    step("output", 0, 0, "opening a private file (OPFS) for the result");
    const out = await outputFile(`${OUTPUT}-${name}`);
    let at = 0;
    result.writeTo(format.code, (chunk) => {
      let done = 0;
      while (done < chunk.length) done += out.sync.write(chunk.subarray(done), { at: at + done });
      at += chunk.length;
    }, { progress: engine });
    out.sync.flush();
    out.sync.close();
    const written = await out.handle.getFile();
    step("output", 1, 1, "");
    const done = {
      file: written,
      name,
      mime: format.type,
      bytes: written.size,
      source,
      target: result.schema,
      instances: result.count,
      report: report ? JSON.stringify(report, null, 2) : null,
      verdict: report?.verdict ?? null,
      losses: report?.losses ?? 0,
      validation: report?.validation ?? validation,
      html,
      spill: spill !== null,
      version: ifc.version,
    };
    await release();
    postMessage({ type: "converted", ...done });
  } catch (e) {
    try { await release(); } catch (x) {}
    // A trap leaves the module unusable: load a fresh one next time.
    ifc = null;
    postMessage({ type: "error", message: String(e && e.message ? e.message : e) });
  }

  /// Frees the models and deletes the spill file (once).
  async function release() {
    try { migrated?.free(); } catch (e) {}
    try { model?.free(); } catch (e) {}
    migrated = model = null;
    if (spill) {
      const s = spill;
      spill = null;
      step("cleanup", 0, 0, "deleting the spill file");
      await s.close();
      step("cleanup", 1, 1, "");
    }
  }
};
