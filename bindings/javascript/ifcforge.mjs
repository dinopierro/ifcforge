// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

/**
 * ifcforge for JavaScript: open, navigate, edit, validate and write IFC
 * models (STEP, ifcXML, ifcZIP) with the ifcforge WebAssembly module, in
 * Node and in browsers, without dependencies.
 *
 *   import { load } from "ifcforge";
 *   const ifc = await load();                      // ifcforge.wasm next to this file
 *   const schemas = ifc.schemas();
 *   schemas.addText("IFC4_ADD2_TC1", expressText); // see detectSchema
 *   const model = ifc.open(file, schemas);         // a File, Blob, path or bytes
 *   for (const wall of model.instancesOf("IfcWall")) console.log(model.get(wall, "Name"));
 *
 * Files of any size: a File or Blob (in a worker) or a path (Node) is read
 * a slice at a time and never copied whole into the module's memory; with
 * a memory budget, what exceeds it goes to a spill device (OPFS in
 * browsers, a temporary file in Node, see openSpill), and writing streams
 * to a sink (writeTo, toBlob, save).
 *
 * Values follow the JSON form of the C API (ifcforge.h): null for `$`,
 * numbers, strings, arrays, {ref: 12}, {enum: "ELEMENT"},
 * {type: "IFCLABEL", value: "a"}. Ids are numbers.
 */

export const STEP = 0;
export const IFCXML = 1;
export const IFCZIP = 2;
export const IFCZIP_XML = 3;
/** IFC5 (IFCX, alpha): migrate to IFC4.3 first. */
export const IFCX = 4;
export const GEOMETRY_GLB = 0;
export const GEOMETRY_OBJ = 1;

/**
 * A parser of the binary geometry stream (ifcforge.h,
 * ifc_model_geometry_stream): `push(chunk)` takes the bytes as they come
 * and calls `onShape` with each complete product: `product`,
 * `placement`, `pieces` (triangles), `lines` (`points` in product
 * coordinates), `texts` (`text`, `placement`, `size`, `extent`, `path`,
 * `alignment`, `font`), `lights` (`kind`, `position`, `direction`,
 * `color`, `intensity`...) and `errors`.
 */
export function geometryParser(onShape) {
  let parts = [];
  let total = 0;
  let need = 16;
  let header = false;
  const join = () => {
    if (parts.length === 1) return parts[0];
    const out = new Uint8Array(total);
    let at = 0;
    for (const p of parts) {
      out.set(p, at);
      at += p.length;
    }
    return out;
  };
  // The length of the record at `at`, or the bytes needed to know it.
  const measure = (dv, at, end) => {
    let p = at + 136;
    if (p + 4 > end) return { need: p + 4 - at };
    const pieces = dv.getUint32(p, true);
    p += 4;
    for (let i = 0; i < pieces; i++) {
      if (p + 44 > end) return { need: p + 44 - at };
      const v = dv.getUint32(p + 36, true);
      p += 44 + v * 12 + (dv.getUint32(p + 32, true) & 1 ? v * 8 : 0) + dv.getUint32(p + 40, true) * 12;
    }
    if (p + 4 > end) return { need: p + 4 - at };
    const lines = dv.getUint32(p, true);
    p += 4;
    for (let i = 0; i < lines; i++) {
      if (p + 28 > end) return { need: p + 28 - at };
      p += 28 + dv.getUint32(p + 24, true) * 12;
    }
    // Texts (104 bytes and 3 strings), lights (92 bytes and a name),
    // errors (an instance and a message).
    for (const [fixed, strings] of [[104, 3], [92, 1], [8, 1]]) {
      if (p + 4 > end) return { need: p + 4 - at };
      const count = dv.getUint32(p, true);
      p += 4;
      for (let i = 0; i < count; i++) {
        p += fixed;
        for (let k = 0; k < strings; k++) {
          if (p + 4 > end) return { need: p + 4 - at };
          p += 4 + ((dv.getUint32(p, true) + 3) & ~3);
        }
      }
    }
    if (p > end) return { need: p - at };
    return { length: p - at };
  };
  const decoder = new TextDecoder();
  const parse = (buf, dv, at) => {
    const copy = (Type, offset, n) => new Type(buf.buffer.slice(buf.byteOffset + offset, buf.byteOffset + offset + n * 4));
    const product = Number(dv.getBigUint64(at, true));
    const placement = new Float64Array(16);
    for (let i = 0; i < 16; i++) placement[i] = dv.getFloat64(at + 8 + i * 8, true);
    let p = at + 136;
    const pieces = [];
    const pieceCount = dv.getUint32(p, true);
    p += 4;
    for (let i = 0; i < pieceCount; i++) {
      const item = Number(dv.getBigUint64(p, true));
      const c = [0, 1, 2, 3].map((k) => dv.getFloat32(p + 8 + k * 4, true));
      const texture = Number(dv.getBigUint64(p + 24, true));
      const flags = dv.getUint32(p + 32, true);
      const v = dv.getUint32(p + 36, true);
      const t = dv.getUint32(p + 40, true);
      p += 44;
      const positions = copy(Float32Array, p, v * 3);
      p += v * 12;
      let uv = null;
      if (flags & 1) {
        uv = copy(Float32Array, p, v * 2);
        p += v * 8;
      }
      const indices = copy(Uint32Array, p, t * 3);
      p += t * 12;
      const piece = { item, color: c[3] < 0 ? null : c, texture: uv ? texture : null, positions, uv, indices };
      if (uv) piece.repeat = [Boolean(flags & 2), Boolean(flags & 4)];
      pieces.push(piece);
    }
    const string = () => {
      const len = dv.getUint32(p, true);
      const text = decoder.decode(buf.subarray(p + 4, p + 4 + len));
      p += 4 + ((len + 3) & ~3);
      return text;
    };
    const opt = (v) => (v < 0 ? null : v);
    const f32s = (offset, n) => Array.from({ length: n }, (_, k) => dv.getFloat32(offset + k * 4, true));
    const lines = [];
    const lineCount = dv.getUint32(p, true);
    p += 4;
    for (let i = 0; i < lineCount; i++) {
      const item = Number(dv.getBigUint64(p, true));
      const c = f32s(p + 8, 4);
      const n = dv.getUint32(p + 24, true);
      lines.push({ item, color: c[3] < 0 ? null : c, points: copy(Float32Array, p + 28, n * 3) });
      p += 28 + n * 12;
    }
    const texts = [];
    const textCount = dv.getUint32(p, true);
    p += 4;
    for (let i = 0; i < textCount; i++) {
      const item = Number(dv.getBigUint64(p, true));
      const c = f32s(p + 8, 4);
      const placement = new Float32Array(f32s(p + 24, 16));
      const [size, w, h] = f32s(p + 88, 3);
      const path = ["left", "right", "up", "down"][dv.getUint32(p + 100, true)] ?? "right";
      p += 104;
      const text = string();
      const alignment = string() || null;
      const font = string() || null;
      texts.push({ item, color: c[3] < 0 ? null : c, text, placement, size: opt(size), extent: w < 0 ? null : [w, h], path, alignment, font });
    }
    const lights = [];
    const lightCount = dv.getUint32(p, true);
    p += 4;
    const kinds = ["ambient", "directional", "positional", "spot", "goniometric"];
    for (let i = 0; i < lightCount; i++) {
      const item = Number(dv.getBigUint64(p, true));
      const kind = kinds[dv.getUint32(p + 8, true)] ?? "ambient";
      const v = f32s(p + 12, 20);
      p += 92;
      lights.push({
        item,
        kind,
        name: string(),
        color: v.slice(0, 3),
        intensity: opt(v[3]),
        ambientIntensity: opt(v[4]),
        position: v.slice(5, 8),
        direction: v.slice(8, 11),
        radius: opt(v[11]),
        attenuation: v.slice(12, 15),
        spreadAngle: opt(v[15]),
        beamWidthAngle: opt(v[16]),
        concentrationExponent: opt(v[17]),
        luminousFlux: opt(v[18]),
        colourTemperature: opt(v[19]),
      });
    }
    const errors = [];
    const errorCount = dv.getUint32(p, true);
    p += 4;
    for (let i = 0; i < errorCount; i++) {
      const id = dv.getBigUint64(p, true);
      p += 8;
      errors.push({ instance: id === 0xffffffffffffffffn ? null : Number(id), message: string() });
    }
    return { product, placement, pieces, lines, texts, lights, errors };
  };
  return {
    push(chunk) {
      parts.push(chunk);
      total += chunk.length;
      if (total < need) return;
      const buf = join();
      const dv = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
      let at = 0;
      if (!header) {
        if (decoder.decode(buf.subarray(0, 7)) !== "IFCGEOM" || dv.getUint32(8, true) !== 3) {
          throw new Error("not an ifcforge geometry stream of version 3");
        }
        header = true;
        at = 16;
      }
      need = 0;
      for (;;) {
        const m = measure(dv, at, buf.length);
        if (m.length === undefined || at + m.length > buf.length) {
          need = m.length === undefined ? m.need : m.length;
          break;
        }
        onShape(parse(buf, dv, at));
        at += m.length;
      }
      const rest = buf.subarray(at);
      parts = rest.length ? [rest.slice()] : [];
      total = rest.length;
    },
    /** Checks that the stream ended at a record boundary. */
    end() {
      if (!header || total !== 0) throw new Error("the geometry stream ended in the middle of a record");
    },
  };
}

const KINDS = ["", "io", "read", "schema", "not found", "decode", "value", "evaluation", "argument", "internal"];

/** An error of the library; `code` is one of the IFC_ERR_* codes. */
export class IfcError extends Error {
  constructor(code, message) {
    super(message);
    this.name = "IfcError";
    this.code = code;
    this.kind = KINDS[code] ?? "unknown";
  }
}

export const ref = (id) => ({ ref: id });
export const enumItem = (item) => ({ enum: item });
export const typed = (type, value) => ({ type, value });

const isNode = typeof process !== "undefined" && !!process.versions?.node;

async function nodeFs() {
  return import("node:fs");
}

async function wasmBytes(source) {
  if (source instanceof Uint8Array || source instanceof ArrayBuffer) return source;
  const url = source ?? new URL("./ifcforge.wasm", import.meta.url);
  if (isNode && String(url).startsWith("file:")) {
    const { readFile } = await import("node:fs/promises");
    return readFile(url);
  }
  const r = await fetch(url);
  if (!r.ok) throw new Error(`cannot load ${url}: ${r.status}`);
  return new Uint8Array(await r.arrayBuffer());
}

/**
 * A spill device for models that exceed their memory budget, to give to
 * `schemas.setSpill`: in a browser worker, an OPFS file (`name` in the
 * origin's private file system); in Node, a temporary file (or `name`).
 * Call `close()` when the models using it are freed.
 */
export async function openSpill(name) {
  if (isNode) {
    const fs = await nodeFs();
    const os = await import("node:os");
    const path = await import("node:path");
    const file = name ?? path.join(os.tmpdir(), `ifcforge-${process.pid}-${Date.now()}.spill`);
    const fd = fs.openSync(file, "w+");
    return {
      write(offset, bytes) {
        let done = 0;
        while (done < bytes.length) done += fs.writeSync(fd, bytes, done, bytes.length - done, offset + done);
      },
      read(offset, bytes) {
        let done = 0;
        while (done < bytes.length) {
          const n = fs.readSync(fd, bytes, done, bytes.length - done, offset + done);
          if (n === 0) throw new Error("the spill file is shorter than expected");
          done += n;
        }
      },
      close() {
        fs.closeSync(fd);
        fs.rmSync(file, { force: true });
      },
    };
  }
  const root = await navigator.storage.getDirectory();
  const fileName = name ?? `ifcforge-${Date.now()}-${Math.random().toString(36).slice(2)}.spill`;
  const handle = await root.getFileHandle(fileName, { create: true });
  // Synchronous access handles exist in dedicated workers only.
  const sync = await handle.createSyncAccessHandle();
  return {
    write(offset, bytes) {
      let done = 0;
      while (done < bytes.length) done += sync.write(bytes.subarray(done), { at: offset + done });
    },
    read(offset, bytes) {
      let done = 0;
      while (done < bytes.length) {
        const n = sync.read(bytes.subarray(done), { at: offset + done });
        if (n === 0) throw new Error("the spill file is shorter than expected");
        done += n;
      }
    },
    async close() {
      sync.close();
      await root.removeEntry(fileName).catch(() => {});
    },
  };
}

/**
 * Loads the WebAssembly module: from `source` (bytes, or a URL), else
 * `ifcforge.wasm` next to this file.
 */
export async function load(source) {
  const fs = isNode ? await nodeFs() : null;
  // Host objects reached by the module through a token.
  const hosts = new Map();
  let nextToken = 1;
  const withHost = (object, f) => {
    if (!object) return f(0);
    const token = nextToken++;
    hosts.set(token, object);
    try {
      return f(token);
    } finally {
      hosts.delete(token);
    }
  };
  const keepHost = (object) => {
    const token = nextToken++;
    hosts.set(token, object);
    return token;
  };
  let exports;
  const decoder = new TextDecoder();
  const encoder = new TextEncoder();
  const view = () => new Uint8Array(exports.memory.buffer);
  const readBytes = (p, n) => view().slice(p, p + n);
  const imports = {
    ifcforge: {
      progress(stage, stageLen, done, total, detail, detailLen, user) {
        const cb = hosts.get(user)?.progress;
        if (!cb) return;
        try {
          cb(decoder.decode(readBytes(stage, stageLen)), done, total, decoder.decode(readBytes(detail, detailLen)));
        } catch {
          // Never throw into the module.
        }
      },
      read(user, offset, ptr, len) {
        try {
          const bytes = hosts.get(user).read(offset, len);
          view().set(bytes, ptr);
          return bytes.length;
        } catch {
          return -1;
        }
      },
      spill_write(user, offset, ptr, len) {
        try {
          hosts.get(user).write(offset, new Uint8Array(exports.memory.buffer, ptr, len));
          return 0;
        } catch {
          return -1;
        }
      },
      spill_read(user, offset, ptr, len) {
        try {
          hosts.get(user).read(offset, new Uint8Array(exports.memory.buffer, ptr, len));
          return 0;
        } catch {
          return -1;
        }
      },
      write(user, ptr, len) {
        try {
          hosts.get(user).sink(readBytes(ptr, len));
          return 0;
        } catch {
          return -1;
        }
      },
    },
  };
  const { instance } = await WebAssembly.instantiate(await wasmBytes(source), imports);
  exports = instance.exports;
  const x = exports;

  const cString = (p) => {
    const m = view();
    let e = p;
    while (m[e] !== 0) e++;
    return decoder.decode(m.subarray(p, e));
  };
  const lastError = () => new IfcError(x.ifc_last_error_code(), cString(x.ifc_last_error()));
  const check = (status) => {
    if (status !== 0) throw lastError();
  };
  /** Runs `f` with byte buffers placed in the module's memory. */
  const withBytes = (list, f) => {
    const placed = [];
    try {
      for (const b of list) {
        const n = b.length;
        const p = x.ifc_alloc(n);
        if (p === 0) throw lastError();
        view().set(b, p);
        placed.push([p, n]);
      }
      return f(...placed);
    } finally {
      for (const [p, n] of placed) x.ifc_dealloc(p, n);
    }
  };
  const cstr = (s) => {
    const b = encoder.encode(s);
    const z = new Uint8Array(b.length + 1);
    z.set(b);
    return z;
  };
  /** Calls `f` with each string given as a C string pointer. */
  const withStrings = (strings, f) => withBytes(strings.map(cstr), (...placed) => f(...placed.map(([p]) => p)));
  /** A string returned by the module, freed. */
  const text = (p) => {
    if (p === 0) throw lastError();
    try {
      return cString(p);
    } finally {
      x.ifc_string_free(p);
    }
  };
  const json = (p) => JSON.parse(text(p));
  /** Calls `f(out, cap)` for the size, then for the ids. */
  const ids = (f) => {
    const n = Number(f(0, 0));
    if (n < 0) throw lastError();
    if (n === 0) return [];
    const p = x.ifc_alloc(n * 8);
    try {
      const m = Number(f(p, n));
      if (m < 0) throw lastError();
      return Array.from(new BigUint64Array(exports.memory.buffer, p, Math.min(n, m)), Number);
    } finally {
      x.ifc_dealloc(p, n * 8);
    }
  };
  const big = (id) => BigInt(id);
  /** Typed arrays as plain arrays, for JSON. */
  const plain = (v) => {
    if (ArrayBuffer.isView(v)) return Array.from(v);
    if (Array.isArray(v)) return v.map(plain);
    if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, e]) => [k, plain(e)]));
    return v;
  };
  const crsRun = (op, args) => withStrings([op, JSON.stringify(args)], (o, a) => json(x.ifc_crs_json(o, a)));
  /** Geometry options as a C string to place, or nothing for the defaults. */
  const optionsOf = (options) =>
    options && Object.keys(options).length ? [cstr(JSON.stringify(options))] : [];

  /** What `open` reads: a host reader, or bytes. */
  const readerOf = (source) => {
    if (source instanceof ArrayBuffer) return { bytes: new Uint8Array(source) };
    if (ArrayBuffer.isView(source)) return { bytes: new Uint8Array(source.buffer, source.byteOffset, source.byteLength) };
    if (typeof source === "string" || source instanceof URL) {
      if (!fs) throw new Error("paths can be opened in Node only: give a File or Blob");
      const fd = fs.openSync(source, "r");
      const size = fs.fstatSync(fd).size;
      return {
        size,
        read(offset, len) {
          const buf = new Uint8Array(len);
          const n = fs.readSync(fd, buf, 0, len, offset);
          return n === len ? buf : buf.subarray(0, n);
        },
        close: () => fs.closeSync(fd),
        own: true,
      };
    }
    if (typeof Blob !== "undefined" && source instanceof Blob) {
      if (typeof FileReaderSync === "undefined") {
        throw new Error("a File or Blob is read synchronously, in a worker: open it in a Web Worker");
      }
      const reader = new FileReaderSync();
      return {
        size: source.size,
        read: (offset, len) => new Uint8Array(reader.readAsArrayBuffer(source.slice(offset, offset + len))),
      };
    }
    if (source && typeof source.size === "number" && typeof source.read === "function") return source;
    throw new TypeError("open: give bytes, a File or Blob, a path (Node), or {size, read(offset, length)}");
  };

  class Schemas {
    constructor() {
      this.handle = x.ifc_schemas_new(0);
      if (this.handle === 0) throw lastError();
      this.spillToken = 0;
    }

    /** Gives the EXPRESS text of registered schema `id`. */
    addText(id, express) {
      const b = typeof express === "string" ? encoder.encode(express) : express;
      withStrings([id], (pid) => withBytes([b], ([p, n]) => check(x.ifc_schemas_add_text(this.handle, pid, p, n))));
    }

    /**
     * Where the models opened or created from now on spill beyond their
     * memory budget: `{write(offset, bytes), read(offset, bytes)}`, both
     * synchronous (see openSpill); null: nowhere (everything in memory).
     */
    setSpill(device) {
      // A device given earlier stays registered: models opened with it
      // keep using it.
      this.spillToken = device ? keepHost(device) : 0;
      check(x.ifc_schemas_set_spill(this.handle, 0, 0, this.spillToken));
    }

    free() {
      if (this.handle) x.ifc_schemas_free(this.handle);
      this.handle = 0;
    }
  }

  class Model {
    constructor(handle, schemas, reader) {
      if (handle === 0) {
        const e = lastError();
        reader?.release?.();
        throw e;
      }
      this.handle = handle;
      this.schemas = schemas;
      this.reader = reader;
    }

    get info() {
      return json(x.ifc_model_info_json(this.handle));
    }

    get schema() {
      return this.info.schema;
    }

    setHeader(records) {
      withStrings([JSON.stringify(records)], (p) => check(x.ifc_model_set_header_json(this.handle, p)));
    }

    get count() {
      const n = Number(x.ifc_model_count(this.handle));
      if (n < 0) throw lastError();
      return n;
    }

    ids() {
      return ids((o, c) => x.ifc_model_ids(this.handle, o, c));
    }

    instancesOf(entity, subtypes = true) {
      return withStrings([entity], (e) => ids((o, c) => x.ifc_model_instances_of(this.handle, e, subtypes ? 1 : 0, o, c)));
    }

    contains(id) {
      const r = x.ifc_model_contains(this.handle, big(id));
      if (r < 0) throw lastError();
      return r === 1;
    }

    entityName(id) {
      return text(x.ifc_model_entity_name(this.handle, big(id)));
    }

    isKindOf(id, entity) {
      const r = withStrings([entity], (e) => x.ifc_model_is_kind_of(this.handle, big(id), e));
      if (r < 0) throw lastError();
      return r === 1;
    }

    attributes(entity) {
      return withStrings([entity], (e) => json(x.ifc_model_attributes_json(this.handle, e)));
    }

    instance(id) {
      return json(x.ifc_model_instance_json(this.handle, big(id)));
    }

    /** Any attribute: explicit, derived or inverse (`ENTITY.name` allowed). */
    get(id, attribute) {
      return withStrings([attribute], (a) => json(x.ifc_model_get_json(this.handle, big(id), a)));
    }

    /** Sets an explicit attribute (null unsets it), checked against the schema. */
    set(id, attribute, value) {
      withStrings([attribute, JSON.stringify(value ?? null)], (a, v) =>
        check(x.ifc_model_set_json(this.handle, big(id), a, v)),
      );
    }

    unset(id, attribute) {
      withStrings([attribute], (a) => check(x.ifc_model_unset(this.handle, big(id), a)));
    }

    /** Elements of an aggregate attribute (0 when unset). */
    aggregateLength(id, attribute) {
      const n = Number(withStrings([attribute], (a) => x.ifc_model_aggregate_len(this.handle, big(id), a)));
      if (n < 0) throw lastError();
      return n;
    }

    /** Element `index` (from 0) of an aggregate attribute. */
    aggregateGet(id, attribute, index) {
      return withStrings([attribute], (a) => json(x.ifc_model_aggregate_get_json(this.handle, big(id), a, index)));
    }

    /** Appends an element (checked against the element type). */
    aggregateAdd(id, attribute, value) {
      withStrings([attribute, JSON.stringify(value)], (a, v) =>
        check(x.ifc_model_aggregate_add_json(this.handle, big(id), a, v)),
      );
    }

    /** Inserts an element before `index`. */
    aggregateInsert(id, attribute, index, value) {
      withStrings([attribute, JSON.stringify(value)], (a, v) =>
        check(x.ifc_model_aggregate_insert_json(this.handle, big(id), a, index, v)),
      );
    }

    /** Replaces element `index`. */
    aggregateSet(id, attribute, index, value) {
      withStrings([attribute, JSON.stringify(value)], (a, v) =>
        check(x.ifc_model_aggregate_set_json(this.handle, big(id), a, index, v)),
      );
    }

    aggregateRemove(id, attribute, index) {
      withStrings([attribute], (a) => check(x.ifc_model_aggregate_remove(this.handle, big(id), a, index)));
    }

    /** Creates an instance; returns its id. */
    create(entity, attributes = {}) {
      const id = withStrings([entity, JSON.stringify(attributes)], (e, a) => x.ifc_model_create_json(this.handle, e, a));
      if (id === 0n) throw lastError();
      return Number(id);
    }

    /** Deletes an instance and removes the references to it. */
    delete(id) {
      check(x.ifc_model_delete(this.handle, big(id)));
    }

    usedIn(id, role = "") {
      return withStrings([role], (r) => ids((o, c) => x.ifc_model_used_in(this.handle, big(id), r, o, c)));
    }

    /** Refuses (true) or allows (false) every change. */
    set readOnly(value) {
      check(x.ifc_model_set_read_only(this.handle, value ? 1 : 0));
    }

    get readOnly() {
      return this.info.read_only;
    }

    /** Starts a transaction, undone as a whole by rollback(). */
    begin() {
      check(x.ifc_model_begin(this.handle));
    }

    commit() {
      check(x.ifc_model_commit(this.handle));
    }

    rollback() {
      check(x.ifc_model_rollback(this.handle));
    }

    validate({ rules = true, maxItems = 1000, progress } = {}) {
      return withHost(progress && { progress }, (token) =>
        json(x.ifc_model_validate_json(this.handle, rules ? 1 : 0, maxItems, 0, token)),
      );
    }

    /**
     * The model migrated to another schema version ("IFC2X3", "IFC4",
     * "IFC4X3" or a registry id): `{model, report, html}`, the report
     * saying what changed and what was lost. This model is unchanged.
     */
    migrate(target, { tables = true, memoryBudget = 0, validate = false, progress } = {}) {
      const out = x.ifc_alloc(8);
      if (out === 0) throw lastError();
      try {
        new Uint32Array(exports.memory.buffer, out, 2).fill(0);
        const handle = withHost(progress && { progress }, (token) =>
          withStrings([target], (t) =>
            x.ifc_model_migrate(
              this.handle,
              this.schemas.handle,
              t,
              tables ? 1 : 0,
              BigInt(memoryBudget),
              validate ? 1 : 0,
              0,
              token,
              out,
              out + 4,
            ),
          ),
        );
        if (handle === 0) throw lastError();
        const [pj, ph] = new Uint32Array(exports.memory.buffer, out, 2);
        const model = new Model(handle, this.schemas);
        return { model, report: json(pj), html: text(ph) };
      } finally {
        x.ifc_dealloc(out, 8);
      }
    }

    /** One instance alone: schema, WHERE rules, inverse cardinalities... */
    validateInstance(id, { maxItems = 1000 } = {}) {
      return json(x.ifc_model_validate_instance_json(this.handle, big(id), maxItems));
    }

    /** The schema: name, entities, types, global rules. */
    schemaInfo() {
      return json(x.ifc_model_schema_json(this.handle));
    }

    entityInfo(entity) {
      return withStrings([entity], (e) => json(x.ifc_model_entity_info_json(this.handle, e)));
    }

    typeInfo(name) {
      return withStrings([name], (n) => json(x.ifc_model_type_info_json(this.handle, n)));
    }

    /**
     * Streams the model in `format` to `sink(chunk)`, a piece at a time;
     * `progress("writing", done, total)` counts the instances written.
     */
    writeTo(format, sink, { progress } = {}) {
      withHost({ sink, progress }, (token) =>
        check(x.ifc_model_write_to(this.handle, format, 0, token, 0, progress ? token : 0)),
      );
    }

    /** The model in `format` as a Blob, built a piece at a time. */
    toBlob(format = STEP, options = {}) {
      const parts = [];
      this.writeTo(format, (chunk) => parts.push(chunk), options);
      const types = ["application/x-step", "application/xml", "application/zip", "application/zip"];
      return new Blob(parts, { type: types[format] });
    }

    /** The model in `format` as bytes (held whole in memory: prefer writeTo). */
    toBytes(format = STEP) {
      const parts = [];
      let size = 0;
      this.writeTo(format, (chunk) => {
        parts.push(chunk);
        size += chunk.length;
      });
      const out = new Uint8Array(size);
      let at = 0;
      for (const p of parts) {
        out.set(p, at);
        at += p.length;
      }
      return out;
    }

    /**
     * The shapes of products (`ids`, or every product): per product the
     * placement (16 numbers by column) and pieces with item, color
     * [r, g, b, a] or null, texture (an IfcSurfaceTexture, see texture())
     * or null, positions [x, y, z, ...] in product coordinates (metres),
     * uv [s, t, ...] when textured and indices [i, j, k, ...], and errors.
     * Options: coordinates ("map" or "project"), tolerance (metres), angle
     * (radians), openings, spaces, textureDir (where a file system exists).
     */
    geometry(ids = null, options = null) {
      const list = ids ? Array.from(ids, big) : [];
      const bytes = new Uint8Array(new BigUint64Array(list).buffer);
      return withBytes([bytes, ...optionsOf(options)], ([p], o) =>
        json(x.ifc_model_geometry_json(this.handle, list.length ? p : 0, list.length, o ? o[0] : 0)),
      );
    }

    /** The image of a texture (an IfcSurfaceTexture id): PNG or JPEG bytes. */
    texture(id, options = null) {
      const out = x.ifc_alloc(8);
      if (out === 0) throw lastError();
      try {
        new Uint32Array(exports.memory.buffer, out, 2).fill(0);
        withBytes(optionsOf(options), (o) => check(x.ifc_model_texture(this.handle, big(id), o ? o[0] : 0, out, out + 4)));
        const [p, n] = new Uint32Array(exports.memory.buffer, out, 2);
        const bytes = new Uint8Array(exports.memory.buffer, p, n).slice();
        x.ifc_bytes_free(p, n);
        return bytes;
      } finally {
        x.ifc_dealloc(out, 8);
      }
    }

    /**
     * Authoring (docs/authoring.md): `project`, `spatial`, `extrusion`,
     * `mesh`, `element`, `opening`, `fill`, `color`, `properties`,
     * `georeference`, and `run(op, args)` for any. Each takes an object of
     * arguments (lengths in metres) and returns the ids it created.
     */
    get author() {
      if (!this._author) {
        let ready = false;
        const run = (op, args = {}) => {
          if (!ready) {
            ready = true;
            const bytes = new Uint8Array(16);
            if (globalThis.crypto?.getRandomValues) globalThis.crypto.getRandomValues(bytes);
            else for (let i = 0; i < 16; i++) bytes[i] = Math.floor(Math.random() * 256);
            const seed = Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
            const setup = JSON.stringify({ seed, time: Math.floor(Date.now() / 1000) });
            withStrings(["setup", setup], (o, a) => text(x.ifc_model_author_json(this.handle, o, a)));
          }
          return withStrings([op, JSON.stringify(plain(args))], (o, a) => json(x.ifc_model_author_json(this.handle, o, a)));
        };
        const author = { run, fill: (opening, element) => run("fill", { opening, element }) };
        for (const op of [
          "project", "spatial", "extrusion", "mesh", "element", "opening", "color", "properties", "georeference",
          "box", "cylinder", "cone", "sphere", "pyramid", "revolution", "sweep", "pipe",
          "polyline", "circle", "nurbsCurve", "compositeCurve", "nurbsSurface", "brep", "advancedBrep",
          "transform", "boolean", "halfSpace", "clip", "instance", "tessellate", "measure", "itemMesh",
        ]) {
          author[op] = (args) => run(op, args);
        }
        this._author = author;
      }
      return this._author;
    }

    /**
     * The shape of a product as one triangle mesh: `{positions` ([x, y, z,
     * ...], metres, in the coordinates the options ask for), `indices,
     * closed, volume, area}`.
     */
    mesh(product, options = null) {
      return withBytes(optionsOf(options), (o) => json(x.ifc_model_mesh_json(this.handle, big(product), o ? o[0] : 0)));
    }

    /** Units, georeferencing (map conversion, CRS, offsets, rotation, scale), site and the frame of the results. */
    location(options = null) {
      return withBytes(optionsOf(options), (o) => json(x.ifc_model_location_json(this.handle, o ? o[0] : 0)));
    }

    /**
     * Streams every product's geometry as GLB or OBJ to `sink(chunk)`;
     * `progress("geometry", done, total)` counts the products.
     */
    writeGeometryTo(format, sink, { progress, ...options } = {}) {
      withBytes(optionsOf(options), (o) =>
        withHost({ sink, progress }, (token) =>
          check(x.ifc_model_geometry_write_to(this.handle, format, o ? o[0] : 0, 0, token, 0, progress ? token : 0)),
        ),
      );
    }

    /**
     * Calls `onShape` with each product's shape, a product at a time, as
     * it is meshed: `{product, placement (Float64Array(16), by column),
     * pieces: [{item, color, texture, positions (Float32Array, product
     * coordinates), uv (Float32Array, s and t, or null), repeat ([s, t],
     * when textured), indices (Uint32Array)}], errors}`. One engine serves the whole model,
     * and only one product is held at a time.
     */
    streamGeometry(onShape, { progress, ...options } = {}) {
      let failure = null;
      const parser = geometryParser((shape) => {
        try {
          onShape(shape);
        } catch (e) {
          failure ??= e;
          throw e;
        }
      });
      const sink = (chunk) => {
        try {
          parser.push(chunk);
        } catch (e) {
          failure ??= e;
          throw e;
        }
      };
      try {
        withBytes(optionsOf(options), (o) =>
          withHost({ sink, progress }, (token) =>
            check(x.ifc_model_geometry_stream(this.handle, o ? o[0] : 0, 0, token, 0, progress ? token : 0)),
          ),
        );
      } catch (e) {
        throw failure ?? e;
      }
      parser.end();
    }

    /** Every product's geometry as GLB or OBJ bytes. */
    geometryBytes(format = GEOMETRY_GLB, options = {}) {
      const parts = [];
      let size = 0;
      this.writeGeometryTo(format, (chunk) => {
        parts.push(chunk);
        size += chunk.length;
      }, options);
      const out = new Uint8Array(size);
      let at = 0;
      for (const p of parts) {
        out.set(p, at);
        at += p.length;
      }
      return out;
    }

    /** Writes the model to a file (Node). */
    save(path, format = STEP, options = {}) {
      if (!fs) throw new Error("save works in Node: use writeTo or toBlob in browsers");
      const fd = fs.openSync(path, "w");
      try {
        this.writeTo(format, (chunk) => {
          let done = 0;
          while (done < chunk.length) done += fs.writeSync(fd, chunk, done);
        }, options);
      } finally {
        fs.closeSync(fd);
      }
    }

    free() {
      if (this.handle) x.ifc_model_free(this.handle);
      this.handle = 0;
      this.reader?.release?.();
      this.reader = null;
    }
  }

  return {
    version: cString(x.ifc_version()),
    registry: () => json(x.ifc_schema_registry_json()),
    /**
     * The registry id of the schema a file declares: bytes, or a file read
     * where needed (its header; the directory at the end of an ifcZIP).
     */
    detectSchema(source) {
      const r = readerOf(source);
      try {
        if (r.bytes) return withBytes([r.bytes], ([p, n]) => text(x.ifc_detect_schema(p, n)));
        return withHost(r, (token) => text(x.ifc_detect_schema_reader(BigInt(r.size), 0, token)));
      } finally {
        // A reader given by the caller stays open for open().
        if (r.own) r.close();
      }
    },
    schemas: () => new Schemas(),
    /**
     * Opens STEP, ifcXML or ifcZIP: bytes, a File or Blob (read a slice at
     * a time, in a worker), a path (Node), or {size, read(offset, length)}.
     */
    open(source, schemas, { strict = false, memoryBudget = 0, progress } = {}) {
      const r = readerOf(source);
      const budget = BigInt(memoryBudget);
      return withHost(progress && { progress }, (token) => {
        if (r.bytes) {
          // Placed once in the module's memory, which the model then owns.
          const n = r.bytes.length;
          const p = x.ifc_alloc(n);
          if (p === 0) throw lastError();
          view().set(r.bytes, p);
          return new Model(x.ifc_model_open_buffer(schemas.handle, p, n, strict ? 1 : 0, budget, 0, token), schemas);
        }
        // Read while the model lives: the reader stays registered until free().
        const readToken = keepHost(r);
        const handle = x.ifc_model_open_reader(schemas.handle, BigInt(r.size), 0, readToken, strict ? 1 : 0, budget, 0, token);
        return new Model(handle, schemas, {
          release() {
            hosts.delete(readToken);
            r.close?.();
          },
        });
      });
    },
    /**
     * Opens IFC5 (IFCX) files as layers of one model (IFC4.3): the first the
     * weakest, a later one adding to and overriding the earlier ones. Each
     * as `open` takes it; read while the model is built.
     */
    openLayers(sources, schemas, { strict = false, memoryBudget = 0, progress } = {}) {
      const readers = sources.map((source) => {
        const r = readerOf(source);
        return r.bytes ? { size: r.bytes.length, read: (offset, len) => r.bytes.subarray(offset, offset + len) } : r;
      });
      const tokens = readers.map(keepHost);
      try {
        const lens = new Uint8Array(new BigUint64Array(readers.map((r) => BigInt(r.size))).buffer);
        const users = new Uint8Array(new Uint32Array(tokens).buffer);
        return withHost(progress && { progress }, (token) =>
          withBytes([lens, users], ([pl], [pu]) =>
            new Model(x.ifc_model_open_layers_reader(schemas.handle, readers.length, pl, 0, pu, strict ? 1 : 0, BigInt(memoryBudget), 0, token), schemas),
          ),
        );
      } finally {
        for (const t of tokens) hosts.delete(t);
        for (const r of readers) if (r.own) r.close();
      }
    },
    /**
     * What migrating a model of schema `source` to `target` changes, from
     * the schemas alone: a list of changes.
     */
    migrationPreview: (schemas, source, target, { tables = true } = {}) =>
      withStrings([source, target], (a, b) =>
        json(x.ifc_migration_preview_json(schemas.handle, a, b, tables ? 1 : 0)),
      ),
    /**
     * `a op b` of two triangle meshes (`{positions, indices}`, as
     * `model.mesh` gives them; typed arrays too): `op` is "difference",
     * "union" or "intersection". The result has the same form, with
     * `closed`, `volume` and `area`.
     */
    meshBoolean: (a, b, op = "difference") =>
      withStrings(
        [JSON.stringify({ positions: plain(a.positions), indices: plain(a.indices) }), JSON.stringify({ positions: plain(b.positions), indices: plain(b.indices) }), op],
        (pa, pb, po) => json(x.ifc_mesh_boolean_json(pa, pb, po)),
      ),
    /** Coordinate reference systems of the EPSG Dataset (docs/crs.md). */
    crs: {
      /** A CRS ("EPSG:32632", 32632 or a name): kind, datum, ellipsoid, projection, unit, axes, area of use, transformation to WGS 84. */
      info: (crs) => crsRun("info", { crs: String(crs) }),
      /** The projected CRS usable at a place, the most local first, and the UTM zone. */
      find: (latitude, longitude, { allUnits = false, limit = 20 } = {}) => crsRun("find", { latitude, longitude, allUnits, limit }),
      /** Map coordinates of a CRS to WGS 84 latitude and longitude. */
      toLatLon: (crs, easting, northing) => crsRun("toLatLon", { crs: String(crs), easting, northing }),
      /** WGS 84 latitude and longitude to map coordinates, with the meridian convergence and the scale factor. */
      toMap: (crs, latitude, longitude) => crsRun("toMap", { crs: String(crs), latitude, longitude }),
      /** The IfcProjectedCRS, IfcMapConversion and IfcSite values for a project origin at a place. */
      mapConversion: (crs, latitude, longitude, { height = 0, trueNorth = 0, unit = "m" } = {}) =>
        crsRun("mapConversion", { crs: String(crs), latitude, longitude, height, trueNorth, unit }),
    },
    /**
     * Models of one project merged into a new model, the first being the
     * base (docs/federation.md): `{model, report}`. Options: `spatial`
     * ("separate", "globalid", "name"), `elements` ("keep", "globalid",
     * "position", "shape"), `tolerance` (metres), `names` (file names, for the
     * report), `memoryBudget`, `progress`. The models are unchanged.
     */
    federate(models, { spatial, elements, tolerance, names, memoryBudget = 0, progress } = {}) {
      if (!models.length) throw new Error("no model to federate");
      const schemas = models[0].schemas;
      const options = JSON.stringify({ spatial, elements, tolerance, names });
      const list = x.ifc_alloc(models.length * 4);
      const out = x.ifc_alloc(4);
      if (list === 0 || out === 0) throw lastError();
      try {
        new Uint32Array(exports.memory.buffer, list, models.length).set(models.map((m) => m.handle));
        new Uint32Array(exports.memory.buffer, out, 1).fill(0);
        const handle = withHost(progress && { progress }, (token) =>
          withStrings([options], (o) =>
            x.ifc_model_federate(list, models.length, schemas.handle, o, BigInt(memoryBudget), 0, token, out),
          ),
        );
        if (handle === 0) throw lastError();
        const [pj] = new Uint32Array(exports.memory.buffer, out, 1);
        return { model: new Model(handle, schemas), report: json(pj) };
      } finally {
        x.ifc_dealloc(list, models.length * 4);
        x.ifc_dealloc(out, 4);
      }
    },
    /** An empty model of `schema` ("IFC4X3_ADD2", "IFC4"...). */
    create: (schemas, schema, { memoryBudget = 0 } = {}) =>
      withStrings([schema], (s) => new Model(x.ifc_model_new(schemas.handle, s, BigInt(memoryBudget)), schemas)),
  };
}
