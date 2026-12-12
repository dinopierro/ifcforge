// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// The library: models and federated models kept in this browser
// (IndexedDB), never sent anywhere. Each item has its description in the
// store "items" and its file in the store "files", read only when the
// item is opened, checked or converted. A file the application wrote
// itself to the browser's private storage (a conversion, a federation) is
// first copied, streamed, to a file of the library there ("library/<id>"):
// the browser keeps such files by reference, and the next conversion
// replaces the one it came from.

const DB = "ifcforge";
const VERSION = 1;

let opening = null;
function db() {
  if (!opening) {
    opening = new Promise((resolve, reject) => {
      if (!("indexedDB" in self)) {
        reject(new Error("this browser has no storage for the library (IndexedDB)"));
        return;
      }
      const r = indexedDB.open(DB, VERSION);
      r.onupgradeneeded = () => {
        const d = r.result;
        if (!d.objectStoreNames.contains("items")) d.createObjectStore("items", { keyPath: "id" });
        if (!d.objectStoreNames.contains("files")) d.createObjectStore("files");
      };
      r.onsuccess = () => resolve(r.result);
      r.onerror = () => reject(r.error);
      r.onblocked = () => reject(new Error("the library is open in an older page: close it and try again"));
    });
    opening.catch(() => (opening = null));
  }
  return opening;
}

function request(r) {
  return new Promise((resolve, reject) => {
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });
}

function done(tx) {
  return new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
    tx.onabort = () => reject(tx.error || new Error("the browser refused to store the file (storage full?)"));
  });
}

const newId = () =>
  (crypto.randomUUID ? crypto.randomUUID() : `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`);

/// What a file is, from its name and first bytes: format and schema.
export async function describe(file) {
  const name = file.name || "model.ifc";
  let head = "";
  try {
    head = new TextDecoder().decode(await file.slice(0, 65536).arrayBuffer()).replace(/^﻿/, "").trimStart();
  } catch {}
  if (head.startsWith("PK")) return { format: "ifcZIP", schema: null };
  if (head.startsWith("{")) return { format: "IFCX", schema: "IFC5" };
  if (head.startsWith("<")) {
    const m = head.match(/(IFC[0-9A-Z_]+)(?:\.xsd|["/])/i);
    return { format: "ifcXML", schema: m ? m[1].toUpperCase() : null };
  }
  const m = head.match(/FILE_SCHEMA\s*\(\s*\(\s*'([^']+)'/i);
  return { format: /\.(stp|step|p21)$/i.test(name) ? "STEP" : "IFC", schema: m ? m[1].toUpperCase() : null };
}

/// Every item, the latest first.
export async function list() {
  const d = await db();
  const items = await request(d.transaction("items").objectStore("items").getAll());
  return items.sort((a, b) => b.added - a.added);
}

/// The library's folder of the private storage (OPFS), if the browser has one.
async function folder(create) {
  const root = await navigator.storage?.getDirectory?.();
  if (!root) return null;
  return root.getDirectoryHandle("library", { create }).catch(() => null);
}

/// A copy of `file` that no later write can change: streamed to the
/// library's folder when the browser can, else read into memory.
async function owned(file, id) {
  try {
    const dir = await folder(true);
    if (dir) {
      const handle = await dir.getFileHandle(id, { create: true });
      if (handle.createWritable) {
        const w = await handle.createWritable();
        await file.stream().pipeTo(w);
        return handle.getFile();
      }
    }
  } catch {}
  const parts = [];
  for (let at = 0; at < file.size; at += 1 << 24) parts.push(await file.slice(at, at + (1 << 24)).arrayBuffer());
  return new Blob(parts);
}

/// Keeps a file: kind "model" or "federation", with what describes it.
/// `own`: the file is one the application wrote to its private storage.
export async function add(file, extra = {}, own = false) {
  const d = await db();
  const id = newId();
  if (own) file = new File([await owned(file, id)], file.name || "model.ifc");
  const item = {
    id,
    kind: "model",
    name: file.name || "model.ifc",
    size: file.size,
    added: Date.now(),
    ...(await describe(file)),
    ...extra,
  };
  const tx = d.transaction(["items", "files"], "readwrite");
  tx.objectStore("files").put(file instanceof File ? file : new File([file], item.name), id);
  tx.objectStore("items").put(item);
  await done(tx);
  // Ask the browser to keep the library when space runs low.
  navigator.storage?.persist?.().catch(() => {});
  return item;
}

export async function get(id) {
  const d = await db();
  return request(d.transaction("items").objectStore("items").get(id));
}

/// The file of an item, as a File with its name.
export async function file(id) {
  const d = await db();
  const tx = d.transaction(["items", "files"]);
  const [item, blob] = await Promise.all([
    request(tx.objectStore("items").get(id)),
    request(tx.objectStore("files").get(id)),
  ]);
  if (!item || !blob) throw new Error("this model is no longer in the library");
  return blob instanceof File && blob.name === item.name ? blob : new File([blob], item.name);
}

export async function update(id, changes) {
  const d = await db();
  const tx = d.transaction("items", "readwrite");
  const store = tx.objectStore("items");
  const item = await request(store.get(id));
  if (item) store.put({ ...item, ...changes, id });
  await done(tx);
}

export async function remove(id) {
  const d = await db();
  const tx = d.transaction(["items", "files"], "readwrite");
  tx.objectStore("items").delete(id);
  tx.objectStore("files").delete(id);
  await done(tx);
  const dir = await folder(false).catch(() => null);
  if (dir) await dir.removeEntry(id).catch(() => {});
}

/// The space the browser gives this site and what it uses, if it says.
export async function space() {
  try {
    return (await navigator.storage?.estimate?.()) ?? null;
  } catch {
    return null;
  }
}
