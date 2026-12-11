// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// The ifcforge WebAssembly module runs here, in a Web Worker: the file is
// read synchronously a slice at a time (FileReaderSync), so files of any
// size are never loaded whole, and the part of the indexes beyond the
// memory budget is spilled to a file of the Origin Private File System.

let wasm = null;
let file = null;
let spill = null;
const reader = new FileReaderSync();

// The engine's steps, in the order of `Stage` (crates/ifcforge-check).
const ENGINE_STEPS = ["identify", "decompress", "schema", "transcode", "scan", "validate",
  "rules", "reverse", "unique", "global", "lines", "buildingsmart", "geometry"];
const decoder = new TextDecoder();
let last = { key: "", detail: "", at: 0 };

/// Tells the page about a step: at most every 50 ms, except when the step
/// or its detail changes or it ends.
function step(key, done, total, detail) {
  const now = performance.now();
  if (key === last.key && detail === last.detail && now - last.at < 50 && !(total > 0 && done >= total)) return;
  last = { key, detail, at: now };
  postMessage({ type: "step", key, done, total, detail });
}

const mem = () => new Uint8Array(wasm.exports.memory.buffer);

const imports = {
  host: {
    file_len: () => file.size,
    file_read: (offset, ptr, len) => {
      try {
        const end = Math.min(file.size, offset + len);
        if (offset >= end) return 0;
        const ab = reader.readAsArrayBuffer(file.slice(offset, end));
        mem().set(new Uint8Array(ab), ptr);
        return ab.byteLength;
      } catch (e) {
        return -1;
      }
    },
    progress: (stage, done, total, ptr, len) => {
      const detail = len ? decoder.decode(new Uint8Array(wasm.exports.memory.buffer, ptr, len)) : "";
      step(ENGINE_STEPS[stage] || "step " + stage, done, total, detail);
    },
    now: () => performance.now(),
    spill_write: (offset, ptr, len) => {
      try {
        const n = spill.write(new Uint8Array(wasm.exports.memory.buffer, ptr, len), { at: offset });
        return n === len ? 0 : -1;
      } catch (e) {
        return -1;
      }
    },
    spill_read: (offset, ptr, len) => {
      try {
        const n = spill.read(new Uint8Array(wasm.exports.memory.buffer, ptr, len), { at: offset });
        return n === len ? 0 : -1;
      } catch (e) {
        return -1;
      }
    },
  },
};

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
    // Compressed transfers announce the compressed size: never exceed it.
    step(key, got, total >= got ? total : 0, detail);
  }
  const out = new Uint8Array(got);
  let at = 0;
  for (const p of parts) { out.set(p, at); at += p.length; }
  step(key, got, got, detail);
  return out;
}

async function load() {
  if (wasm) return;
  step("load", 0, 0, "ifcforge_web.wasm");
  const response = await fetch(new URL("ifcforge_web.wasm?v=__BUILD__", self.location.href));
  if (!response.ok) throw new Error(`loading the engine failed (${response.status})`);
  const bytes = await download(response, "load", "ifcforge_web.wasm");
  step("start", 0, 0, "compiling the WebAssembly module");
  const { instance } = await WebAssembly.instantiate(bytes, imports);
  wasm = instance;
  step("start", 1, 1, "");
}

/// A string returned by the module (pointer, then result_len), freed.
function text(ptr) {
  const len = wasm.exports.result_len();
  const s = new TextDecoder().decode(mem().slice(ptr, ptr + len));
  wasm.exports.release(ptr, len);
  return s;
}

/// A buffer of the module filled with `bytes`: [ptr, len].
function buffer(bytes) {
  const ptr = wasm.exports.alloc(bytes.length);
  mem().set(bytes, ptr);
  return [ptr, bytes.length];
}

/// The EXPRESS text of a registered schema: from the cache, else from its
/// pinned URL (the module checks its SHA-256).
async function schemaText(ref) {
  const cache = "caches" in self ? await caches.open("ifcforge-schemas") : null;
  let response = cache ? await cache.match(ref.url) : null;
  if (response) {
    const bytes = await download(response, "schema-download", `${ref.id}, from the browser cache`);
    return { text: decoder.decode(bytes), source: ref.url + " (cached)" };
  }
  step("schema-download", 0, 0, `${ref.id}: connecting to ${new URL(ref.url).host}`);
  response = await fetch(ref.url);
  if (!response.ok) throw new Error(`downloading ${ref.url} failed (${response.status})`);
  const bytes = await download(response, "schema-download", `${ref.id} from ${new URL(ref.url).host}`);
  if (cache) {
    step("schema-download", bytes.length, bytes.length, "keeping it in the browser cache");
    await cache.put(ref.url, new Response(bytes, { headers: { "content-type": "text/plain", "content-length": String(bytes.length) } }));
  }
  return { text: decoder.decode(bytes), source: ref.url };
}

async function openSpill() {
  try {
    const root = await navigator.storage.getDirectory();
    const handle = await root.getFileHandle("ifcforge-spill.bin", { create: true });
    const sync = await handle.createSyncAccessHandle();
    sync.truncate(0);
    return sync;
  } catch (e) {
    return null;
  }
}

async function closeSpill() {
  if (!spill) return;
  try {
    spill.truncate(0);
    spill.close();
    const root = await navigator.storage.getDirectory();
    await root.removeEntry("ifcforge-spill.bin");
  } catch (e) {}
  spill = null;
}

onmessage = async (event) => {
  const { options, userSchema } = event.data;
  file = event.data.file;
  try {
    await load();
    step("identify", 0, 0, `${file.name}: detecting the format`);
    const identity = JSON.parse(text(wasm.exports.identify()));
    step("identify", 1, 1, `${identity.format}${identity.declared_schema ? ", schema " + identity.declared_schema : ""}`);
    let schema = { text: "", source: "" };
    let schemaId = null;
    if (userSchema) {
      schema = { text: await userSchema.text(), source: userSchema.name };
      schemaId = userSchema.name;
    } else if (identity.schema) {
      try {
        schema = await schemaText(identity.schema);
        schemaId = identity.schema.id;
      } catch (e) {
        postMessage({ type: "note", text: `The schema could not be downloaded: ${e.message}` });
      }
    }
    step("storage", 0, 0, "opening a private file (OPFS) for data beyond the memory budget");
    spill = await openSpill();
    step("storage", 1, 1, spill ? "" : "not available: everything stays in memory");
    const all = {
      ...options,
      file_name: file.name,
      spill: spill !== null,
      started_at: new Date().toISOString(),
      schema_id: schemaId,
      schema_source: schema.source,
      user_schema: !!userSchema,
    };
    const [op, ol] = buffer(new TextEncoder().encode(JSON.stringify(all)));
    const [sp, sl] = buffer(new TextEncoder().encode(schema.text));
    const json = text(wasm.exports.run(op, ol, sp, sl));
    step("report", 0, 0, "writing the HTML page");
    const html = text(wasm.exports.html());
    step("report", 1, 1, "");
    if (spill) {
      step("cleanup", 0, 0, "deleting the spill file");
      await closeSpill();
      step("cleanup", 1, 1, "");
    }
    postMessage({ type: "done", json, html, spill: all.spill });
  } catch (e) {
    // A trap leaves the module unusable: load a fresh one next time.
    wasm = null;
    await closeSpill();
    postMessage({ type: "error", message: String(e && e.message ? e.message : e) });
  }
};
