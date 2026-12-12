// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// Conversion, in a module Web Worker: the file is read a slice at a time
// (FileReaderSync), migrated to another schema version if asked, and
// written to a file of the Origin Private File System, which the page then
// saves. Data beyond the memory budget spills to another OPFS file. Uses
// the module of the JavaScript binding (ifcforge.mjs, ifcforge.wasm).

import { openSpill, IFCX, IFCXML, IFCZIP, IFCZIP_XML, STEP } from "./ifcforge.mjs?v=__BUILD__";
import { engine, reset, schemasFor, start, step } from "./engine.js?v=__BUILD__";

const FORMATS = {
  step: { code: STEP, ext: "ifc", type: "application/x-step" },
  ifcxml: { code: IFCXML, ext: "ifcXML", type: "application/xml" },
  ifczip: { code: IFCZIP, ext: "ifcZIP", type: "application/zip" },
  "ifczip-xml": { code: IFCZIP_XML, ext: "ifcZIP", type: "application/zip" },
  ifcx: { code: IFCX, ext: "ifcx", type: "application/json" },
};
const OUTPUT = "ifcforge-output";

/// The schemas a conversion needs: the file's, the target, and the
/// canonical schema of every IFC generation in between (from the registry,
/// as the engine routes a migration).
function needed(registry, source, target) {
  const ids = [source];
  if (!target || target === source) return ids;
  const gen = (id) => registry.find((e) => e.id === id)?.generation_index ?? null;
  const a = gen(source);
  const b = gen(target);
  if (a !== null && b !== null && Math.abs(a - b) > 1) {
    const [lo, hi] = a < b ? [a, b] : [b, a];
    for (const e of registry) {
      if (e.canonical && e.generation_index > lo && e.generation_index < hi && !ids.includes(e.id)) ids.push(e.id);
    }
  }
  if (!ids.includes(target)) ids.push(target);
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
    const ifc = await start();
    step("identify", 0, 0, `${file.name}: detecting the schema`);
    const declared = ifc.detectSchema(file);
    step("identify", 1, 1, `schema ${declared}`);
    const registry = ifc.registry();
    // IFCX follows IFC4.3: earlier versions are migrated to it first.
    let target = options.target;
    if (options.format === "ifcx") {
      const gen = (id) => registry.find((e) => e.id === id)?.generation_index ?? -1;
      if (gen(target || declared) < gen("IFC4X3_ADD2")) target = "IFC4X3_ADD2";
    }
    const schemas = await schemasFor(needed(registry, declared, target));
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
    if (target && target !== declared) {
      const m = model.migrate(target, {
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
    const base = file.name.replace(/\.(ifc|ifcxml|ifczip|ifcx|xml|zip|stp|step|p21)$/i, "");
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
      ifcx: options.format === "ifcx",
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
    reset();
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
