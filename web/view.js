// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// The viewer page: a WebGL2 renderer written for ifcforge, with no other
// library. The worker streams the model in batches of triangles already
// placed in the scene's coordinates; each batch goes to the GPU and is not
// kept here. Every vertex carries its product's slot, which a small
// texture maps to hidden, shown or selected, and an offscreen pass turns a
// click into a product and a point (in map coordinates when the file is
// georeferenced). The scene is z up, like IFC.

const $ = (id) => document.getElementById(id);
const canvas = $("scene");
const gl = canvas.getContext("webgl2", { antialias: true, preserveDrawingBuffer: false });

const ROW = 4096; // slots per row of the state texture
const HIDDEN = 0, SHOWN = 1, SELECTED = 2;

// --- GPU programs ---------------------------------------------------------

const VERTEX = `#version 300 es
in vec3 position;
in vec4 color;
in uint slot;
in vec2 uv;
uniform mat4 viewProjection;
uniform highp usampler2D state;
out vec3 world;
out vec4 tint;
out vec2 st;
out float plain;
flat out uint id;
void main() {
  uint s = texelFetch(state, ivec2(int(slot % ${ROW}u), int(slot / ${ROW}u)), 0).r;
  world = position;
  id = slot;
  st = uv;
  plain = s == ${SELECTED}u ? 1.0 : 0.0;
  tint = s == ${SELECTED}u ? vec4(0.15, 0.55, 1.0, max(color.a, 0.85)) : color;
  gl_Position = s == ${HIDDEN}u ? vec4(2.0, 2.0, 2.0, 1.0) : viewProjection * vec4(position, 1.0);
}`;

const SHADE = `#version 300 es
precision highp float;
in vec3 world;
in vec4 tint;
in vec2 st;
in float plain;
flat in uint id;
uniform vec3 eye;
uniform sampler2D image;
uniform bool textured;
out vec4 outColor;
void main() {
  // Images are uploaded top row first; IFC texture coordinates have t up.
  vec4 base = textured && plain < 0.5 ? tint * texture(image, vec2(st.x, 1.0 - st.y)) : tint;
  vec3 n = normalize(cross(dFdx(world), dFdy(world)));
  if (dot(n, eye - world) < 0.0) n = -n;
  vec3 light = normalize(vec3(0.35, 0.25, 0.9));
  float diffuse = max(dot(n, light), 0.0);
  float rim = max(dot(n, normalize(eye - world)), 0.0);
  float l = 0.38 + 0.45 * diffuse + 0.17 * rim;
  outColor = vec4(base.rgb * l, base.a);
}`;

const PICK = (positions) => `#version 300 es
precision highp float;
precision highp int;
in vec3 world;
in vec4 tint;
flat in uint id;
layout(location = 0) out uint outId;
${positions ? "layout(location = 1) out vec4 outPosition;" : ""}
void main() {
  outId = id + 1u;
  ${positions ? "outPosition = vec4(world, 1.0);" : ""}
}`;

function program(vs, fs) {
  const make = (type, src) => {
    const s = gl.createShader(type);
    gl.shaderSource(s, src);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s));
    return s;
  };
  const p = gl.createProgram();
  gl.attachShader(p, make(gl.VERTEX_SHADER, vs));
  gl.attachShader(p, make(gl.FRAGMENT_SHADER, fs));
  gl.bindAttribLocation(p, 0, "position");
  gl.bindAttribLocation(p, 1, "color");
  gl.bindAttribLocation(p, 2, "slot");
  gl.bindAttribLocation(p, 3, "uv");
  gl.linkProgram(p);
  if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(p));
  const u = (n) => gl.getUniformLocation(p, n);
  return { p, viewProjection: u("viewProjection"), state: u("state"), eye: u("eye"), image: u("image"), textured: u("textured") };
}

const floatTargets = !!(gl && gl.getExtension("EXT_color_buffer_float"));
const shade = gl && program(VERTEX, SHADE);
const pick = gl && program(VERTEX, PICK(floatTargets));

// --- Scene ----------------------------------------------------------------

/// Batches on the GPU: vertex array, index count, transparency, texture.
let batches = [];
/// Textures on the GPU by IfcSurfaceTexture: a white pixel until the image
/// is decoded.
const textures = new Map();

function textureEntry(id) {
  let t = textures.get(id);
  if (!t) {
    const tex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array([255, 255, 255, 255]));
    t = { tex, repeat: [true, true], ready: false };
    textures.set(id, t);
  }
  return t;
}

function wrap(t) {
  gl.bindTexture(gl.TEXTURE_2D, t.tex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, t.repeat[0] ? gl.REPEAT : gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, t.repeat[1] ? gl.REPEAT : gl.CLAMP_TO_EDGE);
}

async function addTexture(msg) {
  const t = textureEntry(msg.id);
  wrap(t);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  try {
    const image = await createImageBitmap(new Blob([msg.data], { type: msg.mime }));
    if (textures.get(msg.id) !== t) return; // another model since
    gl.bindTexture(gl.TEXTURE_2D, t.tex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, image);
    gl.generateMipmap(gl.TEXTURE_2D);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
    image.close();
    t.ready = true;
    redraw();
  } catch (e) {
    // An image the browser cannot decode: the pieces keep their colour.
  }
}
/// Per slot: product id, entity, state.
let products = [];
let entities = [];
let states = new Uint8Array(0);
let stateTexture = null;
let stateRows = 0;
let stateDirty = false;
const slotOf = new Map();
let bounds = null;
let origin = [0, 0, 0];
let location_ = null;
let selected = -1;
let userMoved = false;

function clearScene() {
  for (const b of batches) {
    gl.deleteVertexArray(b.vao);
    for (const buf of b.buffers) gl.deleteBuffer(buf);
  }
  batches = [];
  for (const t of textures.values()) gl.deleteTexture(t.tex);
  textures.clear();
  products = [];
  entities = [];
  states = new Uint8Array(0);
  slotOf.clear();
  bounds = null;
  slotBounds = new Float32Array(0);
  selected = -1;
  userMoved = false;
  stateDirty = true;
}

function addBatch(msg) {
  const vao = gl.createVertexArray();
  gl.bindVertexArray(vao);
  const buffer = (target, data) => {
    const b = gl.createBuffer();
    gl.bindBuffer(target, b);
    gl.bufferData(target, data, gl.STATIC_DRAW);
    return b;
  };
  const p = buffer(gl.ARRAY_BUFFER, msg.positions);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);
  const c = buffer(gl.ARRAY_BUFFER, msg.colors);
  gl.enableVertexAttribArray(1);
  gl.vertexAttribPointer(1, 4, gl.UNSIGNED_BYTE, true, 0, 0);
  const s = buffer(gl.ARRAY_BUFFER, msg.slots);
  gl.enableVertexAttribArray(2);
  gl.vertexAttribIPointer(2, 1, gl.UNSIGNED_INT, 0, 0);
  const buffers = [p, c, s];
  if (msg.uv) {
    buffers.push(buffer(gl.ARRAY_BUFFER, msg.uv));
    gl.enableVertexAttribArray(3);
    gl.vertexAttribPointer(3, 2, gl.FLOAT, false, 0, 0);
  }
  buffers.push(buffer(gl.ELEMENT_ARRAY_BUFFER, msg.indices));
  gl.bindVertexArray(null);
  batches.push({ vao, count: msg.indices.length, transparent: msg.transparent, texture: msg.uv ? msg.texture : null, buffers });
  // The bounds grow with each batch, so the view can follow the loading;
  // each product's own bounds serve fitting the selection or what is shown.
  const P = msg.positions;
  const S = msg.slots;
  bounds ??= { lo: [Infinity, Infinity, Infinity], hi: [-Infinity, -Infinity, -Infinity] };
  for (let k = 0, v = 0; k < P.length; k += 3, v++) {
    const o = S[v] * 6;
    if (o + 6 > slotBounds.length) growSlotBounds(o + 6);
    for (let a = 0; a < 3; a++) {
      const x = P[k + a];
      if (x < bounds.lo[a]) bounds.lo[a] = x;
      if (x > bounds.hi[a]) bounds.hi[a] = x;
      if (x < slotBounds[o + a]) slotBounds[o + a] = x;
      if (x > slotBounds[o + 3 + a]) slotBounds[o + 3 + a] = x;
    }
  }
  if (!userMoved) fit();
  redraw();
}

/// Per slot: lowest x, y, z, then highest.
let slotBounds = new Float32Array(0);
function growSlotBounds(n) {
  const grown = new Float32Array(Math.max(n, slotBounds.length * 2, 6 * 1024));
  grown.set(slotBounds);
  for (let i = slotBounds.length; i < grown.length; i += 6) {
    grown.fill(Infinity, i, i + 3);
    grown.fill(-Infinity, i + 3, i + 6);
  }
  slotBounds = grown;
}

function addProducts(msg) {
  for (let k = 0; k < msg.ids.length; k++) {
    const slot = msg.first + k;
    products[slot] = msg.ids[k];
    entities[slot] = msg.entities[k];
    slotOf.set(msg.ids[k], slot);
  }
  const n = msg.first + msg.ids.length;
  if (states.length < n) {
    const grown = new Uint8Array(Math.max(n, states.length * 2, ROW));
    grown.set(states);
    grown.fill(SHOWN, states.length);
    states = grown;
  }
  stateDirty = true;
  listEntities();
}

function uploadStates() {
  if (!stateDirty) return;
  stateDirty = false;
  const rows = Math.max(1, Math.ceil(states.length / ROW));
  const data = new Uint8Array(rows * ROW);
  data.set(states);
  if (!stateTexture || rows !== stateRows) {
    if (stateTexture) gl.deleteTexture(stateTexture);
    stateTexture = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, stateTexture);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.R8UI, ROW, rows);
    stateRows = rows;
  }
  gl.bindTexture(gl.TEXTURE_2D, stateTexture);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
  gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, ROW, rows, gl.RED_INTEGER, gl.UNSIGNED_BYTE, data);
}

// --- Camera ---------------------------------------------------------------

const camera = { target: [0, 0, 0], yaw: -2.2, pitch: 0.55, distance: 10 };

function eye() {
  const c = Math.cos(camera.pitch);
  return [
    camera.target[0] + camera.distance * c * Math.cos(camera.yaw),
    camera.target[1] + camera.distance * c * Math.sin(camera.yaw),
    camera.target[2] + camera.distance * Math.sin(camera.pitch),
  ];
}

function size() {
  if (!bounds) return 10;
  return Math.hypot(bounds.hi[0] - bounds.lo[0], bounds.hi[1] - bounds.lo[1], bounds.hi[2] - bounds.lo[2]) || 1;
}

/// The bounds of the selection, else of what is shown, else of all.
function framed() {
  const box = { lo: [Infinity, Infinity, Infinity], hi: [-Infinity, -Infinity, -Infinity] };
  const add = (s) => {
    const o = s * 6;
    if (o + 6 > slotBounds.length) return;
    for (let a = 0; a < 3; a++) {
      box.lo[a] = Math.min(box.lo[a], slotBounds[o + a]);
      box.hi[a] = Math.max(box.hi[a], slotBounds[o + 3 + a]);
    }
  };
  if (selected >= 0) add(selected);
  else if (states.subarray(0, products.length).includes(HIDDEN)) {
    for (let s = 0; s < products.length; s++) if (states[s] !== HIDDEN) add(s);
  }
  return Number.isFinite(box.lo[0]) ? box : bounds;
}

function fit() {
  if (!bounds) return;
  const box = framed();
  camera.target = [0, 1, 2].map((a) => (box.lo[a] + box.hi[a]) / 2);
  const span = Math.hypot(box.hi[0] - box.lo[0], box.hi[1] - box.lo[1], box.hi[2] - box.lo[2]) || 1;
  // The bounding sphere fills the narrower of the two fields of view.
  const aspect = canvas.clientWidth / canvas.clientHeight || 1;
  const half = Math.min(FOV / 2, Math.atan(Math.tan(FOV / 2) * aspect));
  camera.distance = (span / 2 / Math.sin(half)) * 1.05;
  redraw();
}

const FOV = 0.8;
const sub = (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const unit = (a) => { const l = Math.hypot(...a) || 1; return a.map((v) => v / l); };

/// The view-projection matrix (by column) and the camera axes.
function matrices() {
  const e = eye();
  const f = unit(sub(camera.target, e));
  let r = cross(f, [0, 0, 1]);
  if (Math.hypot(...r) < 1e-9) r = [1, 0, 0];
  r = unit(r);
  const u = cross(r, f);
  const view = [r[0], u[0], -f[0], 0, r[1], u[1], -f[1], 0, r[2], u[2], -f[2], 0, -dot(r, e), -dot(u, e), dot(f, e), 1];
  const s = size();
  const near = Math.max(camera.distance - s * 2, camera.distance * 0.001, 0.01);
  const far = camera.distance + s * 2;
  const t = 1 / Math.tan(FOV / 2);
  const aspect = canvas.width / canvas.height || 1;
  const proj = [t / aspect, 0, 0, 0, 0, t, 0, 0, 0, 0, (far + near) / (near - far), -1, 0, 0, (2 * far * near) / (near - far), 0];
  const m = new Array(16).fill(0);
  for (let c = 0; c < 4; c++) for (let rr = 0; rr < 4; rr++) for (let k = 0; k < 4; k++) m[c * 4 + rr] += proj[k * 4 + rr] * view[c * 4 + k];
  return { viewProjection: m, eye: e, right: r, up: u, forward: f };
}

// --- Drawing --------------------------------------------------------------

let pending = false;
function redraw() {
  if (pending) return;
  pending = true;
  requestAnimationFrame(draw);
}

function resize() {
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  const w = Math.round(canvas.clientWidth * dpr), h = Math.round(canvas.clientHeight * dpr);
  if (canvas.width !== w || canvas.height !== h) {
    canvas.width = w;
    canvas.height = h;
  }
}

function drawWith(prog, mats, opaqueOnly) {
  gl.useProgram(prog.p);
  gl.uniformMatrix4fv(prog.viewProjection, false, mats.viewProjection);
  if (prog.eye) gl.uniform3fv(prog.eye, mats.eye);
  gl.activeTexture(gl.TEXTURE0);
  gl.bindTexture(gl.TEXTURE_2D, stateTexture);
  gl.uniform1i(prog.state, 0);
  // Two samplers of different kinds never share a unit.
  if (prog.image) gl.uniform1i(prog.image, 1);
  for (const pass of opaqueOnly ? [false] : [false, true]) {
    if (pass) {
      gl.enable(gl.BLEND);
      gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
      gl.depthMask(false);
    }
    for (const b of batches) {
      if (!opaqueOnly && b.transparent !== pass) continue;
      if (prog.textured) {
        const t = b.texture === null ? null : textures.get(b.texture);
        gl.uniform1i(prog.textured, t ? 1 : 0);
        if (t) {
          gl.activeTexture(gl.TEXTURE1);
          gl.bindTexture(gl.TEXTURE_2D, t.tex);
          gl.activeTexture(gl.TEXTURE0);
        }
      }
      gl.bindVertexArray(b.vao);
      gl.drawElements(gl.TRIANGLES, b.count, gl.UNSIGNED_INT, 0);
    }
    gl.disable(gl.BLEND);
    gl.depthMask(true);
  }
  gl.bindVertexArray(null);
}

function draw() {
  pending = false;
  resize();
  uploadStates();
  const dark = matchMedia("(prefers-color-scheme: dark)").matches;
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  gl.viewport(0, 0, canvas.width, canvas.height);
  if (dark) gl.clearColor(0.086, 0.086, 0.082, 1);
  else gl.clearColor(0.984, 0.984, 0.98, 1);
  gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
  if (!stateTexture) return;
  gl.enable(gl.DEPTH_TEST);
  gl.disable(gl.CULL_FACE);
  drawWith(shade, matrices(), false);
}

// --- Picking --------------------------------------------------------------

let pickTarget = null;
function pickAt(clientX, clientY) {
  if (!stateTexture || batches.length === 0) return null;
  const w = canvas.width, h = canvas.height;
  if (!pickTarget || pickTarget.w !== w || pickTarget.h !== h) {
    if (pickTarget) {
      gl.deleteFramebuffer(pickTarget.fb);
      for (const t of pickTarget.textures) gl.deleteTexture(t);
      gl.deleteRenderbuffer(pickTarget.depth);
    }
    const fb = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, fb);
    const tex = (format) => {
      const t = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, t);
      gl.texStorage2D(gl.TEXTURE_2D, 1, format, w, h);
      return t;
    };
    const textures = [tex(gl.R32UI)];
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, textures[0], 0);
    if (floatTargets) {
      textures.push(tex(gl.RGBA32F));
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT1, gl.TEXTURE_2D, textures[1], 0);
      gl.drawBuffers([gl.COLOR_ATTACHMENT0, gl.COLOR_ATTACHMENT1]);
    }
    const depth = gl.createRenderbuffer();
    gl.bindRenderbuffer(gl.RENDERBUFFER, depth);
    gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT24, w, h);
    gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, depth);
    pickTarget = { fb, textures, depth, w, h };
  }
  uploadStates();
  gl.bindFramebuffer(gl.FRAMEBUFFER, pickTarget.fb);
  gl.viewport(0, 0, w, h);
  gl.clearBufferuiv(gl.COLOR, 0, new Uint32Array([0, 0, 0, 0]));
  if (floatTargets) gl.clearBufferfv(gl.COLOR, 1, new Float32Array([0, 0, 0, 0]));
  gl.clear(gl.DEPTH_BUFFER_BIT);
  gl.enable(gl.DEPTH_TEST);
  drawWith(pick, matrices(), true);
  const rect = canvas.getBoundingClientRect();
  const x = Math.floor(((clientX - rect.left) / rect.width) * w);
  const y = h - 1 - Math.floor(((clientY - rect.top) / rect.height) * h);
  gl.readBuffer(gl.COLOR_ATTACHMENT0);
  const id = new Uint32Array(4);
  gl.readPixels(x, y, 1, 1, gl.RGBA_INTEGER, gl.UNSIGNED_INT, id);
  let point = null;
  if (floatTargets && id[0] > 0) {
    gl.readBuffer(gl.COLOR_ATTACHMENT1);
    const p = new Float32Array(4);
    gl.readPixels(x, y, 1, 1, gl.RGBA, gl.FLOAT, p);
    if (p[3] > 0) point = [p[0], p[1], p[2]];
  }
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  return id[0] > 0 ? { slot: id[0] - 1, point } : null;
}

// --- Selection and visibility --------------------------------------------

function select(slot) {
  if (selected >= 0 && states[selected] === SELECTED) states[selected] = SHOWN;
  selected = slot;
  if (slot >= 0) {
    if (states[slot] === HIDDEN) states[slot] = SHOWN;
    states[slot] = SELECTED;
    worker?.postMessage({ type: "describe", id: products[slot] });
  }
  $("selection-box").hidden = slot < 0;
  $("hide").disabled = $("isolate").disabled = slot < 0;
  stateDirty = true;
  redraw();
}

function hideSelected() {
  if (selected < 0) return;
  states[selected] = HIDDEN;
  selected = -1;
  select(-1);
}

function isolateSelected() {
  if (selected < 0) return;
  for (let s = 0; s < products.length; s++) if (s !== selected) states[s] = HIDDEN;
  stateDirty = true;
  redraw();
  listEntities();
}

function showAll() {
  for (let s = 0; s < products.length; s++) states[s] = s === selected ? SELECTED : SHOWN;
  stateDirty = true;
  redraw();
  listEntities();
}

function listEntities() {
  const counts = new Map();
  for (let s = 0; s < entities.length; s++) {
    const e = entities[s];
    if (e === undefined) continue;
    const c = counts.get(e) ?? { n: 0, shown: 0 };
    c.n++;
    if (states[s] !== HIDDEN) c.shown++;
    counts.set(e, c);
  }
  const list = $("entities");
  list.textContent = "";
  for (const [e, c] of [...counts].sort((a, b) => a[0].localeCompare(b[0]))) {
    const li = document.createElement("li");
    const box = document.createElement("input");
    box.type = "checkbox";
    box.checked = c.shown > 0;
    box.indeterminate = c.shown > 0 && c.shown < c.n;
    box.id = `entity-${e}`;
    box.addEventListener("change", () => {
      for (let s = 0; s < entities.length; s++) {
        if (entities[s] !== e) continue;
        if (!box.checked && s === selected) select(-1);
        states[s] = box.checked ? (s === selected ? SELECTED : SHOWN) : HIDDEN;
      }
      stateDirty = true;
      redraw();
    });
    const label = document.createElement("label");
    label.htmlFor = box.id;
    label.textContent = e;
    const n = document.createElement("span");
    n.className = "n";
    n.textContent = c.n;
    li.append(box, label, n);
    list.append(li);
  }
}

// --- Panels ---------------------------------------------------------------

function fill(dl, rows) {
  const el = $(dl);
  el.textContent = "";
  for (const [k, v] of rows) {
    if (v === undefined || v === null || v === "") continue;
    const dt = document.createElement("dt");
    dt.textContent = k;
    const dd = document.createElement("dd");
    dd.textContent = v;
    el.append(dt, dd);
  }
}

const fmt = (v, d = 3) => (Number.isFinite(v) ? v.toLocaleString("en-US", { maximumFractionDigits: d, minimumFractionDigits: 0 }) : "");
const deg = (r) => (Number.isFinite(r) ? `${fmt((r * 180) / Math.PI, 6)}°` : "");

function showLocation(loc) {
  location_ = loc;
  const g = loc.georeference;
  const rows = [
    ["Units", `${loc.units.lengthName.toLowerCase()} (${loc.units.length} m)`],
    ["Coordinates", loc.coordinates === "map" ? "map (georeferenced)" : "project"],
  ];
  if (g) {
    rows.push(
      ["Method", g.method],
      ["CRS", g.crs ? [g.crs.name, g.crs.description].filter(Boolean).join(" - ") : "not given"],
      ["Datum", g.crs ? [g.crs.geodeticDatum, g.crs.verticalDatum].filter(Boolean).join(", ") : ""],
      ["Eastings", `${fmt(g.eastings)} m`],
      ["Northings", `${fmt(g.northings)} m`],
      ["Height", `${fmt(g.orthogonalHeight)} m`],
      ["Rotation", `${deg(g.rotation)} anticlockwise from grid east`],
      ["Scale", fmt(g.scale, 9)],
    );
    for (const n of g.notes ?? []) rows.push(["Note", n]);
  } else {
    rows.push(["Georeferencing", "none in the file"]);
  }
  if (loc.site) {
    rows.push(["Site latitude", fmt(loc.site.latitude, 7)], ["Site longitude", fmt(loc.site.longitude, 7)], ["Site elevation", loc.site.elevation != null ? `${fmt(loc.site.elevation)} m` : ""]);
  }
  fill("location", rows);
}

function showPoint(p) {
  const box = $("point");
  if (!p) {
    box.hidden = true;
    return;
  }
  const w = [p[0] + origin[0], p[1] + origin[1], p[2] + origin[2]];
  box.hidden = false;
  box.textContent = location_?.coordinates === "map"
    ? `E ${fmt(w[0])}  N ${fmt(w[1])}  H ${fmt(w[2])} m`
    : `x ${fmt(w[0])}  y ${fmt(w[1])}  z ${fmt(w[2])} m`;
}

// --- Worker ---------------------------------------------------------------

const LABELS = {
  load: "Loading the engine",
  start: "Starting the engine",
  identify: "Identifying the file",
  "schema-download": "Downloading the schema",
  "schema-load": "Compiling the schema",
  storage: "Preparing browser storage",
  geometry: "Meshing",
};

let worker = null;
let opened = 0;
let fileName = "";

function status(text) {
  $("status").textContent = text;
}

function openFile(file) {
  if (!gl) {
    status("This browser has no WebGL2.");
    return;
  }
  worker?.terminate();
  clearScene();
  fileName = file.name;
  $("empty").hidden = true;
  $("bar").hidden = false;
  setPanel(!matchMedia("(max-width: 700px)").matches);
  $("title").textContent = file.name;
  $("errors-box").hidden = true;
  $("selection-box").hidden = true;
  showPoint(null);
  fill("model-info", [["File", file.name]]);
  fill("location", []);
  $("entities").textContent = "";
  opened = performance.now();
  worker = new Worker("view-worker.js?v=__BUILD__", { type: "module" });
  worker.onmessage = onMessage;
  worker.onerror = (e) => status(`error: ${e.message}`);
  const memory = Number($("memory").value) || 0;
  worker.postMessage({
    type: "open",
    file,
    options: {
      coordinates: $("coordinates").value,
      openings: $("openings").checked,
      spaces: $("spaces").checked,
      memory_mib: memory,
    },
  });
  redraw();
}

function onMessage(event) {
  const m = event.data;
  if (m.type === "step") {
    const label = LABELS[m.key] ?? m.key.charAt(0).toUpperCase() + m.key.slice(1);
    const pct = m.total > 0 ? ` ${Math.floor((100 * m.done) / m.total)}%` : "";
    const amount = m.key === "geometry" && m.total > 0 ? ` (${m.done.toLocaleString("en-US")} of ${m.total.toLocaleString("en-US")} products)` : "";
    status(`${label}${pct}${amount}${m.detail && !amount ? ` - ${m.detail}` : ""}`);
  } else if (m.type === "model") {
    fill("model-info", [
      ["File", m.name],
      ["Schema", m.schema],
      ["Instances", m.instances.toLocaleString("en-US")],
    ]);
    showLocation(m.location);
  } else if (m.type === "products") {
    addProducts(m);
  } else if (m.type === "batch") {
    addBatch(m);
  } else if (m.type === "texture") {
    addTexture(m);
  } else if (m.type === "repeat") {
    const t = textureEntry(m.id);
    if (m.repeat) t.repeat = m.repeat;
    wrap(t);
  } else if (m.type === "done") {
    origin = m.origin;
    const seconds = ((performance.now() - opened) / 1000).toFixed(1);
    const rows = [...$("model-info").children].reduce((acc, el, i, all) => (i % 2 ? acc : [...acc, [el.textContent, all[i + 1].textContent]]), []);
    rows.push(["Products", m.products.toLocaleString("en-US")], ["Triangles", m.triangles.toLocaleString("en-US")], ["Origin", origin.map((v) => fmt(v, 0)).join(", ")], ["Loaded in", `${seconds} s`]);
    fill("model-info", rows);
    status(`${m.products.toLocaleString("en-US")} products, ${m.triangles.toLocaleString("en-US")} triangles in ${seconds} s${m.errors.length ? `, ${m.errors.length} problems` : ""}`);
    if (m.errors.length) {
      $("errors-box").hidden = false;
      const list = $("errors");
      list.textContent = "";
      for (const e of m.errors.slice(0, 200)) {
        const li = document.createElement("li");
        li.textContent = `#${e.product}${e.instance != null && e.instance !== e.product ? ` (#${e.instance})` : ""}: ${e.message}`;
        const slot = slotOf.get(e.product);
        if (slot !== undefined) {
          li.style.cursor = "pointer";
          li.addEventListener("click", () => select(slot));
        }
        list.append(li);
      }
    }
    if (!userMoved) fit();
  } else if (m.type === "described") {
    const i = m.info;
    const a = i.attributes?.attributes ?? {};
    const text = (v) => (v && typeof v === "object" && "value" in v ? v.value : v);
    fill("selection", [
      ["Entity", i.entity],
      ["Instance", `#${i.id}`],
      ["Name", text(a.Name)],
      ["Description", text(a.Description)],
      ["Object type", text(a.ObjectType)],
      ["Tag", text(a.Tag)],
      ["GlobalId", text(a.GlobalId)],
      ["Predefined type", a.PredefinedType && typeof a.PredefinedType === "object" ? a.PredefinedType.enum : a.PredefinedType],
    ]);
    $("attributes").textContent = JSON.stringify(i.attributes, null, 2);
  } else if (m.type === "error") {
    status(`error: ${m.message}`);
  }
}

// --- Input ----------------------------------------------------------------

const pointers = new Map();
let gesture = null;

canvas.addEventListener("pointerdown", (e) => {
  canvas.setPointerCapture(e.pointerId);
  pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
  gesture = { moved: 0, pan: e.button === 2 || e.shiftKey || e.button === 1, x: e.clientX, y: e.clientY };
});

canvas.addEventListener("pointermove", (e) => {
  const prev = pointers.get(e.pointerId);
  if (!prev || !gesture) return;
  const dx = e.clientX - prev.x, dy = e.clientY - prev.y;
  gesture.moved += Math.abs(dx) + Math.abs(dy);
  if (pointers.size === 2) {
    // Two fingers: pinch to zoom, move together to pan.
    const [a, b] = [...pointers.values()];
    const before = Math.hypot(a.x - b.x, a.y - b.y);
    pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    const [c, d] = [...pointers.values()];
    const after = Math.hypot(c.x - d.x, c.y - d.y);
    if (before > 0 && after > 0) camera.distance *= before / after;
    pan(dx / 2, dy / 2);
  } else {
    pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (gesture.pan) {
      pan(dx, dy);
    } else {
      camera.yaw -= dx * 0.008;
      camera.pitch = Math.max(-1.55, Math.min(1.55, camera.pitch + dy * 0.008));
    }
  }
  userMoved = true;
  redraw();
});

function pan(dx, dy) {
  const { right, up } = matrices();
  const k = (2 * camera.distance * Math.tan(FOV / 2)) / canvas.clientHeight;
  for (let a = 0; a < 3; a++) camera.target[a] += (-right[a] * dx + up[a] * dy) * k;
}

const endPointer = (e) => {
  pointers.delete(e.pointerId);
  if (pointers.size === 0 && gesture) {
    if (gesture.moved < 6 && e.type === "pointerup" && e.button === 0) {
      const hit = pickAt(e.clientX, e.clientY);
      select(hit ? hit.slot : -1);
      showPoint(hit?.point ?? null);
    }
    gesture = null;
  }
};
canvas.addEventListener("pointerup", endPointer);
canvas.addEventListener("pointercancel", endPointer);
canvas.addEventListener("contextmenu", (e) => e.preventDefault());

canvas.addEventListener("dblclick", (e) => {
  const hit = pickAt(e.clientX, e.clientY);
  if (hit?.point) {
    camera.target = hit.point;
    camera.distance = Math.max(camera.distance * 0.6, size() * 0.01);
    userMoved = true;
    redraw();
  }
});

canvas.addEventListener("wheel", (e) => {
  e.preventDefault();
  camera.distance *= Math.exp(e.deltaY * (e.deltaMode === 1 ? 0.05 : 0.0015));
  camera.distance = Math.max(camera.distance, size() * 0.0005);
  userMoved = true;
  redraw();
}, { passive: false });

window.addEventListener("keydown", (e) => {
  if (e.target instanceof HTMLInputElement || e.target instanceof HTMLSelectElement) return;
  const k = e.key.toLowerCase();
  if (k === "f") fit();
  else if (k === "t") topView();
  else if (k === "h") hideSelected();
  else if (k === "i") isolateSelected();
  else if (k === "a") showAll();
  else if (k === "o") $("file").click();
  else if (k === "escape") select(-1);
  else return;
  e.preventDefault();
});

function topView() {
  camera.pitch = 1.55;
  camera.yaw = -Math.PI / 2;
  fit();
}

$("fit").addEventListener("click", fit);
$("top").addEventListener("click", topView);
$("hide").addEventListener("click", hideSelected);
$("isolate").addEventListener("click", isolateSelected);
$("show").addEventListener("click", showAll);
$("open").addEventListener("click", () => $("file").click());
function setPanel(open) {
  $("panel").hidden = !open;
  document.body.classList.toggle("panel-open", open);
  $("panel-toggle").setAttribute("aria-expanded", String(open));
  redraw();
}
$("panel-toggle").addEventListener("click", () => setPanel($("panel").hidden));
$("file").addEventListener("change", () => {
  if ($("file").files[0]) openFile($("file").files[0]);
});
const drop = $("drop");
for (const target of [drop, canvas]) {
  target.addEventListener("dragover", (e) => {
    e.preventDefault();
    drop.classList.add("over");
  });
  target.addEventListener("dragleave", () => drop.classList.remove("over"));
  target.addEventListener("drop", (e) => {
    e.preventDefault();
    drop.classList.remove("over");
    if (e.dataTransfer.files[0]) openFile(e.dataTransfer.files[0]);
  });
}
window.addEventListener("resize", redraw);
matchMedia("(prefers-color-scheme: dark)").addEventListener?.("change", redraw);
if (!gl) $("drop").querySelector("span").textContent = "This browser has no WebGL2: the viewer cannot run here.";
// For automated checks: the camera, the scene and the selection.
window.ifcforgeViewer = { camera, fit, topView, select, pickAt, get products() { return products.length; }, get batches() { return batches.length; } };
