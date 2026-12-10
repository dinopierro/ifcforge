// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// What the module workers (conversion, viewer) share: loading the
// WebAssembly module of the JavaScript binding, downloading and caching
// schemas (checked against their pinned SHA-256), and telling the page
// about each step.

import { load } from "./ifcforge.mjs?v=__BUILD__";

const decoder = new TextDecoder();
let ifc = null;
let last = { key: "", detail: "", at: 0 };

/// Tells the page about a step: at most every 50 ms, except when the step
/// or its detail changes or it ends.
export function step(key, done, total, detail) {
  const now = performance.now();
  if (key === last.key && detail === last.detail && now - last.at < 50 && !(total > 0 && done >= total)) return;
  last = { key, detail, at: now };
  postMessage({ type: "step", key, done, total, detail });
}

/// Progress of the engine's own stages.
export const engine = (stage, done, total, detail) => step(stage, done, total, detail);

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

/// The library, loaded once.
export async function start() {
  if (ifc) return ifc;
  step("load", 0, 0, "ifcforge.wasm");
  const response = await fetch(new URL("ifcforge.wasm?v=__BUILD__", self.location.href));
  if (!response.ok) throw new Error(`loading the engine failed (${response.status})`);
  const bytes = await download(response, "load", "ifcforge.wasm");
  step("start", 0, 0, "compiling the WebAssembly module");
  ifc = await load(bytes);
  step("start", 1, 1, "");
  return ifc;
}

/// Forgets the library (after a trap, which leaves it unusable).
export function reset() {
  ifc = null;
}

const hex = (buf) => Array.from(new Uint8Array(buf), (b) => b.toString(16).padStart(2, "0")).join("");

/// The EXPRESS text of a registered schema: from the cache, else from its
/// pinned URL, checked against its SHA-256.
export async function schemaText(entry) {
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

/// A schema library with the registered schemas `ids`, downloaded (or
/// taken from the cache) and compiled.
export async function schemasFor(ids) {
  const lib = await start();
  const registry = lib.registry();
  const schemas = lib.schemas();
  for (const id of ids) {
    const entry = registry.find((e) => e.id === id);
    if (!entry) throw new Error(`${id} is not a registered schema`);
    const text = await schemaText(entry);
    step("schema-load", 0, 0, `${id}: compiling`);
    schemas.addText(id, text);
    step("schema-load", 1, 1, "");
  }
  return schemas;
}
