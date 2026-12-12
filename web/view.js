// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// The viewer page, written for ifcforge with no other library. It draws
// with WebGPU (render-gpu.js) where the browser has it, else with WebGL2
// (render-gl.js); `?renderer=webgl2` asks for the second. Other
// parameters: `src` (a file to open), `background` (a CSS colour),
// `coordinates`, `details`, and `embed` for a page inside another site's
// page (embed.js), which sends the file with postMessage. The worker
// streams the model in batches of triangles and lines already placed in
// the scene's coordinates; each batch goes to the GPU and is not kept
// here. Every vertex carries its product's slot, whose state (hidden,
// shown, selected) the GPU reads, and a picking pass turns a click into a
// product and a point (in map coordinates when the file is georeferenced).
// Texts are drawn on a 2D canvas above the scene, in their own plane. The
// scene is z up, like IFC.

import { createGpuRenderer } from "./render-gpu.js?v=__BUILD__";
import { createGlRenderer } from "./render-gl.js?v=__BUILD__";
import * as store from "./store.js?v=__BUILD__";
import { load as loadSettings, save as saveSettings } from "./settings.js?v=__BUILD__";

const $ = (id) => document.getElementById(id);
const canvas = $("scene");
const labels = $("labels");
const ink = labels.getContext("2d");

const HIDDEN = 0, SHOWN = 1, SELECTED = 2;

// --- Renderer -------------------------------------------------------------

let renderer = null;
const params = new URLSearchParams(location.search);
const wanted = params.get("renderer");
const embedded = params.has("embed") && window.parent !== window;
if (params.has("embed")) document.body.classList.add("embed");
const ready = (async () => {
  if (wanted !== "webgl2") {
    try {
      renderer = await createGpuRenderer(canvas, (message) => status(`The GPU was lost (${message}): open the file again.`));
    } catch (e) {
      renderer = null;
    }
  }
  if (!renderer && wanted !== "webgpu") renderer = createGlRenderer(canvas);
  if (!renderer) $("drop").querySelector("span").textContent = "This browser has neither WebGPU nor WebGL2: the viewer cannot run here.";
  return renderer;
})();

// --- Scene ----------------------------------------------------------------

/// Per slot: product id, entity, state.
let products = [];
let entities = [];
let states = new Uint8Array(0);
let stateDirty = false;
const slotOf = new Map();
/// Texts: slot, text, origin, axes x and y (scene coordinates), size,
/// colour, path, alignment, font.
let texts = [];
let bounds = null;
let origin = [0, 0, 0];
let location_ = null;
let selected = -1;
let userMoved = false;
/// The scenes opened so far: an image decoded for an earlier one is dropped.
let generation = 0;

function clearScene() {
  renderer?.clear();
  products = [];
  entities = [];
  states = new Uint8Array(0);
  slotOf.clear();
  texts = [];
  bounds = null;
  slotBounds = new Float32Array(0);
  selected = -1;
  userMoved = false;
  stateDirty = true;
  generation++;
}

async function addTexture(msg) {
  const g = generation;
  try {
    const image = await createImageBitmap(new Blob([msg.data], { type: msg.mime }));
    if (g === generation) {
      await renderer.setImage(msg.id, image);
      redraw();
    }
    image.close();
  } catch (e) {
    // An image the browser cannot decode: the pieces keep their colour.
  }
}

/// Grows the bounds of the scene and of each product with positions.
function grow(P, S) {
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

function addBatch(msg) {
  renderer.addBatch(msg);
  grow(msg.positions, msg.slots);
}

function addLines(msg) {
  renderer.addLines(msg);
  grow(msg.positions, msg.slots);
}

function addTexts(msg) {
  for (const t of msg.texts) {
    t.font = t.font ? `"${t.font.replace(/["\\]/g, "")}", ` : "";
    texts.push(t);
    grow(new Float32Array(t.origin), new Uint32Array([t.slot]));
  }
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
    const grown = new Uint8Array(Math.max(n, states.length * 2, 4096));
    grown.set(states);
    grown.fill(SHOWN, states.length);
    states = grown;
  }
  stateDirty = true;
  listEntities();
}

function uploadStates() {
  if (!stateDirty || !renderer) return;
  stateDirty = false;
  renderer.setStates(states);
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

/// What the renderers need of the camera: the view matrix (by column),
/// the field of view, aspect, near and far distances, the eye, and the
/// camera axes.
function frame() {
  const e = eye();
  const f = unit(sub(camera.target, e));
  let r = cross(f, [0, 0, 1]);
  if (Math.hypot(...r) < 1e-9) r = [1, 0, 0];
  r = unit(r);
  const u = cross(r, f);
  const view = [r[0], u[0], -f[0], 0, r[1], u[1], -f[1], 0, r[2], u[2], -f[2], 0, -dot(r, e), -dot(u, e), dot(f, e), 1];
  const s = size();
  // Zooming brings the eye up to 2 mm from a surface (zoomTo): the near
  // plane stays closer, or the surface would be cut away. `nearest` is for
  // the reversed float depth of WebGPU, precise at any distance; `near`
  // keeps WebGL's fixed-point depth precise far away.
  const near = Math.max(camera.distance - s * 2, camera.distance * 0.001, 0.001);
  const nearest = Math.max(Math.min(near, camera.distance * 1e-4), 1e-4);
  const far = camera.distance + s * 2;
  const dark = isDark();
  return {
    view,
    fov: FOV,
    aspect: canvas.width / canvas.height || 1,
    near,
    nearest,
    far,
    eye: e,
    right: r,
    up: u,
    forward: f,
    background: background ?? (dark ? [0.086, 0.086, 0.082] : [0.984, 0.984, 0.98]),
  };
}

// --- Background -------------------------------------------------------------

/// The scene's background as [r, g, b] from 0 to 1, or null for the theme's.
let background = null;

/// A CSS colour ("#fff", "white", "rgb(...)", or hex digits alone) as
/// [r, g, b] from 0 to 1, or null.
function parseColor(text) {
  let css = String(text ?? "").trim();
  if (/^[0-9a-f]{3}([0-9a-f]{3})?$/i.test(css)) css = `#${css}`;
  if (!css || !CSS.supports("color", css)) return null;
  const c = document.createElement("canvas").getContext("2d");
  c.fillStyle = css;
  const v = c.fillStyle;
  if (v.startsWith("#")) return [1, 3, 5].map((i) => parseInt(v.slice(i, i + 2), 16) / 255);
  const n = v.match(/[\d.]+/g)?.map(Number);
  return n && n.length >= 3 ? n.slice(0, 3).map((x) => x / 255) : null;
}

/// The theme drawn: the one chosen in the settings, else the system's.
function isDark() {
  const chosen = document.documentElement.dataset.theme;
  return chosen ? chosen === "dark" : matchMedia("(prefers-color-scheme: dark)").matches;
}

function setBackground(css) {
  background = parseColor(css);
  canvas.style.background = background ? `rgb(${background.map((x) => Math.round(x * 255)).join(",")})` : "";
  redraw();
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
  if (labels.width !== w || labels.height !== h) {
    labels.width = w;
    labels.height = h;
  }
}

function draw() {
  pending = false;
  if (!renderer) return;
  resize();
  uploadStates();
  const f = frame();
  renderer.draw(f);
  drawTexts(f);
}

// Texts at most drawn in a frame, and their smallest and largest height
// on screen (pixels).
const MAX_TEXTS = 5000;
const MIN_PIXELS = 4;
const MAX_PIXELS = 4000;
const FONT = 64;

/// Draws the texts shown, each in its own plane: its origin and the ends
/// of its axes are projected, and the 2D canvas maps the text onto them.
function drawTexts(f) {
  ink.setTransform(1, 0, 0, 1, 0, 0);
  ink.clearRect(0, 0, labels.width, labels.height);
  if (texts.length === 0) return;
  const t = 1 / Math.tan(f.fov / 2);
  const W = labels.width, H = labels.height;
  const v = f.view;
  // Scene to screen pixels; null behind the near plane.
  const screen = (p) => {
    const x = v[0] * p[0] + v[4] * p[1] + v[8] * p[2] + v[12];
    const y = v[1] * p[0] + v[5] * p[1] + v[9] * p[2] + v[13];
    const z = v[2] * p[0] + v[6] * p[1] + v[10] * p[2] + v[14];
    if (-z < f.near) return null;
    return [((t / f.aspect) * x / -z + 1) * 0.5 * W, (1 - (t * y) / -z) * 0.5 * H];
  };
  let drawn = 0;
  for (const text of texts) {
    if (drawn >= MAX_TEXTS) break;
    const st = states[text.slot];
    if (st === HIDDEN) continue;
    const o = text.origin, s = text.size;
    // The direction of writing and the up of the characters.
    let along = text.x, up = text.y;
    if (text.path === "up") [along, up] = [text.y, text.x.map((c) => -c)];
    else if (text.path === "down") [along, up] = [text.y.map((c) => -c), text.x];
    const p0 = screen(o);
    const pa = screen([o[0] + along[0] * s, o[1] + along[1] * s, o[2] + along[2] * s]);
    const pu = screen([o[0] + up[0] * s, o[1] + up[1] * s, o[2] + up[2] * s]);
    if (!p0 || !pa || !pu) continue;
    const ax = pa[0] - p0[0], ay = pa[1] - p0[1];
    const ux = pu[0] - p0[0], uy = pu[1] - p0[1];
    const h = Math.hypot(ux, uy);
    if (h < MIN_PIXELS || h > MAX_PIXELS) continue;
    if (p0[0] < -W || p0[0] > 2 * W || p0[1] < -H || p0[1] > 2 * H) continue;
    ink.setTransform(ax / FONT, ay / FONT, -ux / FONT, -uy / FONT, p0[0], p0[1]);
    const c = st === SELECTED ? [38, 140, 255, 255] : text.color;
    ink.fillStyle = `rgba(${c[0]},${c[1]},${c[2]},${c[3] / 255})`;
    ink.font = `${FONT}px ${text.font}system-ui, sans-serif`;
    const a = (text.alignment || "").toLowerCase();
    ink.textAlign = a.includes("right") ? "right" : a.includes("middle") || a === "center" ? "center" : "left";
    ink.textBaseline = a.startsWith("top") ? "top" : a.startsWith("center") || a.startsWith("middle") ? "middle" : a.startsWith("bottom") ? "bottom" : "alphabetic";
    ink.fillText(text.text, 0, 0);
    drawn++;
  }
}

// --- Picking --------------------------------------------------------------

/// The product and the point under a pointer, or null; with `radius`
/// (CSS pixels), the nearest one within it when none is under it.
async function pickAt(clientX, clientY, radius = 0) {
  if (!renderer) return null;
  uploadStates();
  const rect = canvas.getBoundingClientRect();
  const k = canvas.width / (rect.width || 1);
  const x = ((clientX - rect.left) / rect.width) * canvas.width;
  const y = ((clientY - rect.top) / rect.height) * canvas.height;
  return renderer.pick(frame(), x, y, radius * k);
}

/// The ray through a pointer: the eye and a unit direction.
function rayAt(clientX, clientY) {
  const f = frame();
  const rect = canvas.getBoundingClientRect();
  const nx = ((clientX - rect.left) / (rect.width || 1)) * 2 - 1;
  const ny = 1 - ((clientY - rect.top) / (rect.height || 1)) * 2;
  const t = Math.tan(FOV / 2);
  const aspect = rect.width / (rect.height || 1) || 1;
  const d = unit([0, 1, 2].map((a) => f.forward[a] + f.right[a] * nx * t * aspect + f.up[a] * ny * t));
  return { eye: f.eye, dir: d, forward: f.forward };
}

/// The point of the ray through a pointer at the depth of the target.
function pointOnRay(clientX, clientY, depth = camera.distance) {
  const { eye: e, dir, forward } = rayAt(clientX, clientY);
  const along = depth / Math.max(dot(dir, forward), 1e-6);
  return [0, 1, 2].map((a) => e[a] + dir[a] * along);
}

/// The point of a visible product nearest to the ray through a pointer
/// (by the angle seen from the eye), from the bounds of the products: for
/// a pointer on the void, a point of the scene, never the empty space.
function nearestProduct(clientX, clientY) {
  const { eye: e, dir } = rayAt(clientX, clientY);
  let best = null, bestA = Infinity;
  const n = Math.min(products.length, Math.floor(slotBounds.length / 6));
  for (let s = 0; s < n; s++) {
    if (states[s] === HIDDEN) continue;
    const o = s * 6;
    const lo = [slotBounds[o], slotBounds[o + 1], slotBounds[o + 2]];
    const hi = [slotBounds[o + 3], slotBounds[o + 4], slotBounds[o + 5]];
    if (!(lo[0] <= hi[0])) continue;
    // The point of the ray nearest to the centre, brought into the box.
    const c = [0, 1, 2].map((a) => (lo[a] + hi[a]) / 2);
    const t = Math.max(dot(sub(c, e), dir), 0);
    const q = [0, 1, 2].map((a) => Math.min(hi[a], Math.max(lo[a], e[a] + dir[a] * t)));
    const v = sub(q, e);
    const len = Math.hypot(...v);
    if (len < 1e-9 || dot(v, dir) <= 0) continue;
    const angle = Math.acos(Math.min(1, dot(v, dir) / len));
    if (angle < bestA) { bestA = angle; best = q; }
  }
  return best;
}

/// The point of the scene to turn about or zoom to for a pointer: the
/// surface under it, else the nearest surface within 48 pixels, else the
/// nearest point of a visible product.
async function pivotAt(clientX, clientY) {
  const hit = await pickAt(clientX, clientY, 48);
  return hit?.point ?? nearestProduct(clientX, clientY);
}

// --- Selection and visibility --------------------------------------------

/**
 * Selects a product of the scene (-1: none) and shows its details. `keep`:
 * the details were reached by following a link, so the trail stays.
 */
function select(slot, keep = false) {
  if (selected >= 0 && states[selected] === SELECTED) states[selected] = SHOWN;
  selected = slot;
  if (slot >= 0) {
    if (states[slot] === HIDDEN) states[slot] = SHOWN;
    states[slot] = SELECTED;
    if (!keep) {
      trail = [products[slot]];
      describe(products[slot]);
    }
  } else if (!keep) {
    trail = [];
  }
  $("selection-box").hidden = trail.length === 0;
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
  open: "Reading",
  "converting instances": "Converting to the base schema",
  matching: "Matching the models",
  "matching elements": "Matching elements",
  "merging data": "Merging the models",
  writing: "Writing the federated model",
  geometry: "Meshing",
};

let worker = null;
let opened = 0;
let fileName = "";
// The files in the scene (several when federated) and how they were
// federated, for Add and Save.
let sceneFiles = [];
let federation = null;

function status(text) {
  $("status").textContent = text;
}

// --- Loading card ---------------------------------------------------------
//
// One bar for the whole load: the download (when the file comes from an
// address), the engine and the schema, then the meshing, which takes the
// largest part. It never goes back.

const SETUP = ["load", "start", "identify", "schema-download", "schema-load", "storage", "open", "converting instances", "matching", "matching elements", "merging data", "writing"];
const loading = { downloaded: false, value: 0, timer: 0 };

function showLoader(name) {
  clearTimeout(loading.timer);
  const box = $("loader");
  box.hidden = false;
  box.classList.remove("out", "error", "waiting");
  $("loader-name").textContent = name;
}

function setLoader(stage, fraction, detail = "") {
  const box = $("loader");
  if (box.hidden) return;
  box.classList.toggle("waiting", fraction == null);
  if (fraction != null) {
    loading.value = Math.max(loading.value, Math.min(1, fraction));
    const pct = Math.floor(loading.value * 100);
    $("loader-fill").style.width = `${pct}%`;
    $("loader-pct").textContent = `${pct}%`;
    $("loader-bar").setAttribute("aria-valuenow", String(pct));
  } else {
    $("loader-pct").textContent = "";
    $("loader-bar").removeAttribute("aria-valuenow");
  }
  $("loader-stage").textContent = stage;
  $("loader-detail").textContent = detail;
}

/// The share of the bar a step of the worker reaches.
function overall(key, done, total) {
  const [setupStart, setupEnd] = loading.downloaded ? [0.3, 0.4] : [0, 0.1];
  const inner = total > 0 ? Math.min(1, done / total) : 0;
  if (key === "geometry") return setupEnd + (1 - setupEnd) * inner;
  const i = Math.max(0, SETUP.indexOf(key));
  return setupStart + ((setupEnd - setupStart) * (i + inner)) / SETUP.length;
}

function downloadProgress(name, done, total) {
  if ($("loader").hidden || $("loader-name").textContent !== name) {
    loading.value = 0;
    showLoader(name);
  }
  loading.downloaded = true;
  // A page with an older embed.js may send the compressed size.
  if (done > total) total = 0;
  const mib = (n) => (n / 1048576).toFixed(1);
  setLoader("Downloading", total > 0 ? (0.3 * done) / total : null, total > 0 ? `${mib(done)} of ${mib(total)} MiB` : `${mib(done)} MiB`);
}

function hideLoader() {
  const box = $("loader");
  setLoader("Done", 1);
  box.classList.add("out");
  loading.timer = setTimeout(() => {
    box.hidden = true;
    loading.value = 0;
    loading.downloaded = false;
  }, matchMedia("(prefers-reduced-motion: reduce)").matches ? 0 : 250);
}

function loaderError(message) {
  finishThumb();
  clearTimeout(loading.timer);
  const box = $("loader");
  box.hidden = false;
  box.classList.remove("out", "waiting");
  box.classList.add("error");
  $("loader-stage").textContent = "The model could not be shown";
  $("loader-detail").textContent = message;
  loading.value = 0;
  loading.downloaded = false;
}

// --- Spatial structure tree -----------------------------------------------
//
// Project, sites, buildings, storeys and spaces, and under each what it
// contains, grouped by class; parts under what they make up. Nodes are read
// from the worker when opened. Clicking a node opens its details and
// selects it in the scene; selecting a product in the scene opens the tree
// down to it.

// Per id: its node (li), whether its children were read, and the callbacks
// waiting for them.
let treeNodes = new Map();
let treeWaits = new Map();
let treeKey = 0;
let treeCurrent = null;
// Opened up to here when a model is loaded: while there is one child.
const TREE_OPEN = 4;

function resetTree() {
  treeNodes = new Map();
  for (const done of treeWaits.values()) done(null);
  treeWaits = new Map();
  treeCurrent = null;
  $("tree").textContent = "";
  $("tree-box").hidden = true;
}

async function loadTree() {
  const list = $("tree");
  list.textContent = "";
  const r = await treeChildren(null);
  if (!r || !r.nodes.length) return;
  $("tree-box").hidden = false;
  fillTree(list, r, 1);
  // Open the single chain of project, site and building.
  let nodes = r.nodes;
  for (let depth = 0; depth < TREE_OPEN && nodes.length === 1 && nodes[0].open; depth++) {
    const next = await openNode(nodes[0].id);
    nodes = next?.nodes ?? [];
  }
}

/** The children of `id` (null: the roots), read once by the worker. */
function treeChildren(id) {
  return new Promise((resolve) => {
    const key = `tree:${id}`;
    const waiting = treeWaits.get(key);
    treeWaits.set(key, (r) => {
      waiting?.(r);
      resolve(r);
    });
    if (!waiting) worker?.postMessage({ type: "tree", id });
  });
}

function treeLoaded(m) {
  const key = `tree:${m.id}`;
  const done = treeWaits.get(key);
  treeWaits.delete(key);
  done?.(m);
}

/** The products under some nodes, at any depth. */
function treeSubtree(ids) {
  return new Promise((resolve) => {
    const key = `subtree:${++treeKey}`;
    treeWaits.set(key, resolve);
    worker?.postMessage({ type: "subtree", key, ids });
  });
}

/** Shows only the products under some nodes. */
async function isolateTree(ids) {
  const under = await treeSubtree(ids);
  if (!under) return;
  const keep = new Set(under);
  let shown = 0;
  for (let s = 0; s < products.length; s++) {
    const on = keep.has(products[s]);
    states[s] = on ? (s === selected ? SELECTED : SHOWN) : HIDDEN;
    if (on) shown++;
  }
  if (selected >= 0 && states[selected] === HIDDEN) select(-1);
  stateDirty = true;
  redraw();
  listEntities();
  status(`${shown.toLocaleString("en-US")} products shown`);
}

/** Fills a list with nodes: spatial ones, then the others by class. */
function fillTree(list, r, level) {
  const others = new Map();
  for (const n of r.nodes) {
    if (n.spatial || r.nodes.length <= 12) list.append(treeNode(n, level));
    else {
      if (!others.has(n.entity)) others.set(n.entity, []);
      others.get(n.entity).push(n);
    }
  }
  for (const [entity, nodes] of others) {
    const li = el("li", "tree-group");
    li.setAttribute("role", "treeitem");
    li.setAttribute("aria-expanded", "false");
    const sub = el("ul");
    sub.setAttribute("role", "group");
    sub.hidden = true;
    const toggle = el("button", "tree-toggle", "▸");
    toggle.type = "button";
    toggle.setAttribute("aria-label", `Open ${entity}`);
    const name = el("button", "tree-label", entity, el("small", "", ` ${nodes.length.toLocaleString("en-US")}`));
    name.type = "button";
    name.title = `${nodes.length} ${entity}: open the list`;
    const flip = () => {
      if (!sub.childElementCount) for (const n of nodes) sub.append(treeNode(n, level + 1));
      sub.hidden = !sub.hidden;
      toggle.textContent = sub.hidden ? "▸" : "▾";
      li.setAttribute("aria-expanded", String(!sub.hidden));
    };
    toggle.addEventListener("click", flip);
    name.addEventListener("click", flip);
    const only = el("button", "tree-only", "Show only");
    only.type = "button";
    only.title = `Show only the ${entity} of this list`;
    only.addEventListener("click", () => isolateTree(nodes.map((n) => n.id)));
    li.append(el("div", "tree-row", toggle, name, only), sub);
    list.append(li);
  }
  if (r.more) list.append(el("li", "muted small", `and ${r.more.toLocaleString("en-US")} more`));
}

function treeNode(n, level) {
  const li = el("li", n.spatial ? "tree-spatial" : "");
  li.setAttribute("role", "treeitem");
  li.dataset.id = n.id;
  const toggle = el("button", "tree-toggle", n.open ? "▸" : "");
  toggle.type = "button";
  if (n.open) {
    toggle.setAttribute("aria-label", `Open ${n.name || n.entity}`);
    li.setAttribute("aria-expanded", "false");
    toggle.addEventListener("click", () => (li.getAttribute("aria-expanded") === "true" ? closeNode(n.id) : openNode(n.id)));
  } else {
    toggle.disabled = true;
    toggle.setAttribute("aria-hidden", "true");
  }
  const text = n.name || `#${n.id}`;
  const name = el("button", "tree-label", text, el("small", "", ` ${n.entity}`));
  name.type = "button";
  name.title = `${n.entity} #${n.id}${n.elevation !== null ? `, elevation ${fmt(n.elevation, 2)}` : ""}: open its details${slotOf.has(n.id) ? " and select it" : ""}`;
  name.addEventListener("click", () => pickInTree(n.id));
  const row = el("div", "tree-row", toggle, name);
  if (n.spatial) {
    const only = el("button", "tree-only", "Show only");
    only.type = "button";
    only.title = `Show only what is in ${text}`;
    only.addEventListener("click", () => isolateTree([n.id]));
    row.append(only);
  }
  li.append(row);
  treeNodes.set(n.id, { li, loaded: false, level });
  return li;
}

async function openNode(id) {
  const node = treeNodes.get(id);
  if (!node) return null;
  let sub = node.li.querySelector(":scope > ul");
  let r = null;
  if (!node.loaded) {
    node.loaded = true;
    sub = el("ul");
    sub.setAttribute("role", "group");
    node.li.append(sub);
    sub.append(el("li", "muted small", "Reading…"));
    r = await treeChildren(id);
    sub.textContent = "";
    if (r) fillTree(sub, r, node.level + 1);
    node.children = r;
  }
  sub.hidden = false;
  node.li.setAttribute("aria-expanded", "true");
  node.li.querySelector(":scope > .tree-row > .tree-toggle").textContent = "▾";
  return node.children;
}

function closeNode(id) {
  const node = treeNodes.get(id);
  const sub = node?.li.querySelector(":scope > ul");
  if (!sub) return;
  sub.hidden = true;
  node.li.setAttribute("aria-expanded", "false");
  node.li.querySelector(":scope > .tree-row > .tree-toggle").textContent = "▸";
}

/** A node clicked: its details, and the product selected in the scene. */
function pickInTree(id) {
  const slot = slotOf.get(id);
  trail = [id];
  if (slot !== undefined) select(slot, true);
  else select(-1, true);
  $("selection-box").hidden = false;
  describe(id);
  if (!$("panel").hidden) $("selection-box").scrollIntoView({ block: "start", behavior: "smooth" });
}

/** Opens the tree down to the product described and marks it. */
async function revealInTree(info) {
  if ($("tree-box").hidden || !info) return;
  // The node of `p` under the node `last` (opened), in the group of its
  // class when there is one.
  const find = (p, last) => {
    if (treeNodes.has(p.id)) return treeNodes.get(p.id);
    const group = last && [...last.li.querySelectorAll(":scope > ul > li.tree-group")].find((g) => g.querySelector(".tree-label").firstChild.textContent === p.entity);
    if (group && group.getAttribute("aria-expanded") !== "true") group.querySelector(".tree-toggle").click();
    return treeNodes.get(p.id) ?? null;
  };
  let last = null;
  for (const p of info.path) {
    // The path also goes through openings and walls, which the tree
    // does not: those are skipped.
    const node = find(p, last);
    if (!node) continue;
    await openNode(p.id);
    last = node;
  }
  const node = find(info, last);
  treeCurrent?.classList.remove("current");
  treeCurrent = node ? node.li.querySelector(":scope > .tree-row") : null;
  if (treeCurrent) {
    treeCurrent.classList.add("current");
    const box = $("tree");
    const top = treeCurrent.offsetTop - box.offsetTop;
    if (top < box.scrollTop || top > box.scrollTop + box.clientHeight - 30) box.scrollTop = Math.max(0, top - box.clientHeight / 3);
  }
}

// --- Federation -----------------------------------------------------------

/// Asks how to federate `files`: which is the base, how to merge the
/// spatial structure and the elements. Resolves to the options, or null.
function askFederation(files) {
  const dialog = $("federate");
  const list = $("federate-files");
  let order = [...files];
  const draw = () => {
    list.textContent = "";
    order.forEach((f, i) => {
      const li = document.createElement("li");
      const name = document.createElement("span");
      name.textContent = f.name;
      li.append(name);
      if (i === 0) {
        const tag = document.createElement("em");
        tag.className = "muted";
        tag.textContent = " (base)";
        name.append(tag);
      } else {
        const up = document.createElement("button");
        up.type = "button";
        up.className = "small";
        up.textContent = "Make base";
        up.addEventListener("click", () => {
          order = [f, ...order.filter((x) => x !== f)];
          draw();
        });
        const remove = document.createElement("button");
        remove.type = "button";
        remove.className = "small";
        remove.textContent = "Remove";
        remove.addEventListener("click", () => {
          order = order.filter((x) => x !== f);
          draw();
        });
        li.append(up, remove);
      }
      list.append(li);
    });
    $("federate-go").disabled = order.length < 1;
    $("federate-go").textContent = order.length > 1 ? "Federate and show" : "Show";
  };
  draw();
  const form = dialog.querySelector("form");
  if (federation) {
    form.spatial.value = federation.spatial;
    form.elements.value = federation.elements;
    $("tolerance").value = federation.tolerance;
  }
  return new Promise((resolve) => {
    dialog.addEventListener("close", () => {
      if (dialog.returnValue !== "go" || !order.length) return resolve(null);
      const tolerance = Number($("tolerance").value);
      resolve({
        files: order,
        spatial: form.spatial.value,
        elements: form.elements.value,
        tolerance: Number.isFinite(tolerance) && tolerance >= 0 ? tolerance : 0.01,
      });
    }, { once: true });
    dialog.returnValue = "";
    dialog.showModal();
  });
}

/// The federation report in the panel: per model what was merged.
function showFederation(report) {
  const box = $("federation-box");
  const out = $("federation");
  out.textContent = "";
  if (!report) {
    box.hidden = true;
    return;
  }
  box.hidden = false;
  const n = (v) => Number(v || 0).toLocaleString("en-US");
  const head = document.createElement("p");
  head.className = "muted";
  head.textContent = `${report.files.length} models, spatial structure: ${report.spatial}, elements: ${report.elements}.`;
  out.append(head);
  for (const [i, f] of report.files.entries()) {
    const dl = document.createElement("dl");
    const rows = [["Model", f.name || "-"]];
    if (f.migratedFrom) rows.push(["Converted from", f.migratedFrom]);
    const UNITS = { 1: "metre", 0.1: "decimetre", 0.01: "centimetre", 0.001: "millimetre", 0.3048: "foot", 0.0254: "inch" };
    const unit = UNITS[f.lengthUnit] ?? `${f.lengthUnit} m`;
    if (i === 0) rows.push(["Length unit", unit]);
    else if (f.converted) rows.push(["Length unit", `${unit}, converted`]);
    if (f.georeferenced) rows.push(["Coordinates", "moved to the base's by the georeferencing"]);
    if (i === 0) rows.push(["Role", "base"]);
    else {
      rows.push(["Merged", `${n(f.spatialMerged)} spatial, ${n(f.elementsMerged)} elements, ${n(f.typesMerged)} types`]);
      if (f.propertiesAdded || f.setsAdded) rows.push(["Data added", `${n(f.setsAdded)} sets, ${n(f.propertiesAdded)} properties`]);
      if (f.globalIdsRenewed) rows.push(["New GlobalIds", n(f.globalIdsRenewed)]);
    }
    for (const [k, v] of rows) {
      const dt = document.createElement("dt");
      dt.textContent = k;
      const dd = document.createElement("dd");
      dd.textContent = v;
      dl.append(dt, dd);
    }
    out.append(dl);
  }
  if (report.warnings?.length) {
    const ul = document.createElement("ul");
    ul.className = "errors";
    for (const w of report.warnings.slice(0, 50)) {
      const li = document.createElement("li");
      li.textContent = w;
      ul.append(li);
    }
    out.append(ul);
  }
}

/// Tells the page around an embedded viewer.
function tellParent(message) {
  if (embedded) window.parent.postMessage(message, "*");
}

async function openFile(file) {
  return openFiles([file]);
}

/// Opens one file, or several federated into one model after asking how.
/// Whether a file is IFC5 (IFCX), from its first bytes.
async function isIfcx(file) {
  try {
    const head = new TextDecoder().decode(await file.slice(0, 65536).arrayBuffer()).replace(/^\uFEFF/, "").trimStart();
    return head.startsWith("{") && /"ifcx|ifcx_/i.test(head);
  } catch {
    return false;
  }
}

async function openFiles(files, options = null) {
  files = [...files];
  if (!files.length) return;
  if (files.length > 1 && !options) {
    // IFC5 files are layers of one model, the first the weakest; models of
    // other formats are federated.
    if ((await Promise.all(files.map(isIfcx))).every(Boolean)) {
      options = { layers: true, files };
    } else {
      options = await askFederation(files);
      if (!options) return;
      files = options.files;
    }
  }
  const file = { name: files.length === 1 ? files[0].name : `${files[0].name} + ${files.length - 1} more` };
  if (!(await ready)) {
    status("This browser has neither WebGPU nor WebGL2.");
    loaderError("This browser has neither WebGPU nor WebGL2.");
    return;
  }
  worker?.terminate();
  clearScene();
  fileName = file.name;
  sceneFiles = files;
  federation = files.length > 1 && !options?.layers ? options : null;
  $("save").hidden = true;
  $("save").disabled = false;
  $("keep").hidden = true;
  resetTree();
  $("federation-box").hidden = true;
  $("empty").hidden = true;
  $("bar").hidden = false;
  setPanel(embedded ? params.has("details") : !matchMedia("(max-width: 700px)").matches);
  $("title").textContent = file.name;
  $("errors-box").hidden = true;
  $("selection-box").hidden = true;
  showPoint(null);
  fill("model-info", [["File", file.name]]);
  fill("location", []);
  $("entities").textContent = "";
  opened = performance.now();
  if (!loading.downloaded) loading.value = 0;
  showLoader(file.name);
  setLoader(LABELS.load, overall("load", 0, 0));
  worker = new Worker("view-worker.js?v=__BUILD__", { type: "module" });
  worker.onmessage = onMessage;
  worker.onerror = (e) => {
    status(`error: ${e.message}`);
    loaderError(e.message);
  };
  const memory = Number($("memory").value) || 0;
  worker.postMessage({
    type: "open",
    files,
    options: {
      layers: files.length > 1 && !!options?.layers,
      federation: federation && { spatial: federation.spatial, elements: federation.elements, tolerance: federation.tolerance },
      coordinates: params.get("coordinates") === "project" || params.get("coordinates") === "map" ? params.get("coordinates") : $("coordinates").value,
      openings: $("openings").checked,
      spaces: $("spaces").checked,
      drawings: $("drawings").checked,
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
    const count = m.key === "geometry" && m.total > 0 ? `${m.done.toLocaleString("en-US")} of ${m.total.toLocaleString("en-US")} products` : "";
    setLoader(label, overall(m.key, m.done, m.total), count || m.detail || "");
  } else if (m.type === "model") {
    registry = m.registry ?? [];
    modelSchema = m.schemaId || m.schema;
    // IFC5 (IFCX) is not EXPRESS-based: it is read into the IFC4.3 schema,
    // whose classes it follows.
    const ifcx = m.ifcx ? `IFC5 (IFCX ${m.ifcx.map((v) => v || "version not given").join(", ")}, in development)` : null;
    fill("model-info", [
      ["File", m.name],
      ...(ifcx && m.onlyIfcx
        ? [["Schema", ifcx], ["Read as", `${m.schema} (the IFC5 classes follow IFC4.3)`]]
        : ifcx
          ? [["Schema", m.schema], ["IFC5 models", `${ifcx}, read as ${m.schema}`]]
          : [["Schema", m.schema]]),
      ["Instances", m.instances.toLocaleString("en-US")],
    ]);
    showLocation(m.location);
    showFederation(m.federation);
    tellParent({ type: "ifcforge-loaded", name: m.name, schema: m.schema, instances: m.instances });
  } else if (m.type === "products") {
    addProducts(m);
  } else if (m.type === "batch") {
    addBatch(m);
  } else if (m.type === "lines") {
    addLines(m);
  } else if (m.type === "texts") {
    addTexts(m);
  } else if (m.type === "texture") {
    addTexture(m);
  } else if (m.type === "repeat") {
    if (m.repeat) renderer.setRepeat(m.id, m.repeat);
  } else if (m.type === "done") {
    origin = m.origin;
    const seconds = ((performance.now() - opened) / 1000).toFixed(1);
    const rows = [...$("model-info").children].reduce((acc, el, i, all) => (i % 2 ? acc : [...acc, [el.textContent, all[i + 1].textContent]]), []);
    rows.push(["Products", m.products.toLocaleString("en-US")], ["Triangles", m.triangles.toLocaleString("en-US")], ["Drawing", `${m.lines.toLocaleString("en-US")} lines, ${m.texts.toLocaleString("en-US")} texts, ${m.lights.toLocaleString("en-US")} lights`], ["Renderer", renderer.name], ["Origin", origin.map((v) => fmt(v, 0)).join(", ")], ["Loaded in", `${seconds} s`]);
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
    figures = { products: m.products, triangles: m.triangles };
    if (libraryIds) setTimeout(keepPicture, 300);
    hideLoader();
    loadTree();
    $("save").hidden = embedded && !params.has("save");
    $("keep").hidden = embedded || !federation;
    $("keep").disabled = false;
    $("keep").textContent = "Keep in the library";
  } else if (m.type === "saved" && keeping) {
    keeping = false;
    const sources = sceneFiles.map((f) => f.name);
    const fed = federation ? { spatial: federation.spatial, elements: federation.elements, tolerance: federation.tolerance } : null;
    const thumb = picture();
    store.add(new File([m.file], m.name), { kind: "federation", sources, options: fed, ...(figures || {}), ...(thumb ? { thumb } : {}) }, true).then(
      () => {
        status(`kept ${m.name} in the library (${(m.file.size / 1048576).toFixed(1)} MiB)`);
        $("keep").textContent = "Kept in the library";
      },
      (e) => {
        status(`the model could not be kept: ${e.message || e}`);
        $("keep").disabled = false;
      },
    );
    $("save").disabled = false;
  } else if (m.type === "saved") {
    const url = URL.createObjectURL(m.file);
    const a = document.createElement("a");
    a.href = url;
    a.download = m.name;
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 60000);
    const moved = m.migration
      ? `, converted from ${m.migration.source} to ${m.migration.target}${m.migration.losses ? ` (${m.migration.losses.toLocaleString("en-US")} occurrences of changes that lose information)` : ", nothing lost"}`
      : "";
    status(`saved ${m.name} (${(m.file.size / 1048576).toFixed(1)} MiB)${moved}`);
    $("save").disabled = false;
  } else if (m.type === "tree") {
    treeLoaded(m);
  } else if (m.type === "subtree") {
    const done = treeWaits.get(m.key);
    treeWaits.delete(m.key);
    done?.(m.ids);
  } else if (m.type === "save-failed") {
    status(`the file could not be saved: ${m.message}`);
    $("save").disabled = false;
    if (keeping) {
      keeping = false;
      $("keep").disabled = false;
    }
  } else if (m.type === "described") {
    if (m.info.id === describing) showSelection(m.info);
  } else if (m.type === "error") {
    status(`error: ${m.message}`);
    loaderError(m.message);
    tellParent({ type: "ifcforge-error", message: m.message });
  }
}

// --- The selected product ----------------------------------------------------

let describing = -1;
// The instances whose details were opened, from the selected product to the
// one shown: following a link adds one, Back removes it.
let trail = [];
const titles = new Map();

function describe(id) {
  describing = id;
  showSelection(null);
  worker?.postMessage({ type: "describe", id });
}

/** Opens the details of any instance; a product of the scene is selected too. */
function browse(id) {
  if (id === trail[trail.length - 1]) return;
  trail.push(id);
  const slot = slotOf.get(id);
  if (slot !== undefined) select(slot, true);
  describe(id);
}

function back() {
  if (trail.length < 2) return;
  trail.pop();
  const id = trail[trail.length - 1];
  const slot = slotOf.get(id);
  if (slot !== undefined) select(slot, true);
  describe(id);
}

/** An element with text or children. */
function el(tag, className, ...children) {
  const e = document.createElement(tag);
  if (className) e.className = className;
  for (const c of children) if (c !== null && c !== undefined && c !== "") e.append(c);
  return e;
}

/** An instance as a link that opens its details (and selects it in the scene). */
function productLink(p) {
  const text = p.name ? `${p.name}` : `#${p.id}`;
  const b = el("button", "link", text);
  b.type = "button";
  b.title = `${p.entity} #${p.id}: open its details${slotOf.has(p.id) ? " and select it" : ""}`;
  b.addEventListener("click", () => browse(p.id));
  return el("span", "ref", b, el("small", "", ` ${p.entity}`));
}

/** A link with any text to an instance's details. */
function idLink(id, text) {
  const b = el("button", "link", text);
  b.type = "button";
  b.title = `#${id}: open its details`;
  b.addEventListener("click", () => browse(id));
  return b;
}

/** Name and value rows; an empty value is left out. */
function rows(list) {
  const dl = el("dl");
  for (const [k, v] of list) {
    if (v === undefined || v === null || v === "") continue;
    dl.append(el("dt", "", k), el("dd", "", v));
  }
  return dl;
}

/** A group that opens and closes, with a count. */
function group(title, count, open, ...content) {
  const d = el("details", "group");
  d.open = open;
  d.append(el("summary", "", title, count !== null ? el("span", "n", String(count)) : ""), ...content);
  return d;
}

function showSelection(info) {
  const box = $("selection");
  box.textContent = "";
  if (!info) {
    box.append(el("p", "muted", "Reading the product…"));
    return;
  }
  const attr = Object.fromEntries(info.attributes.map((a) => [a.name, a.text]));
  const title = attr.Name || attr.LongName || `${info.entity} #${info.id}`;
  titles.set(info.id, title);
  if (trail.length > 1) {
    const nav = el("div", "trail");
    const b = el("button", "", "← Back");
    b.type = "button";
    b.addEventListener("click", back);
    const steps = el("span", "steps");
    trail.slice(0, -1).forEach((id, k) => {
      if (k) steps.append(" › ");
      const step = el("button", "link", titles.get(id) || `#${id}`);
      step.type = "button";
      step.addEventListener("click", () => {
        trail = trail.slice(0, k + 1);
        const slot = slotOf.get(id);
        if (slot !== undefined) select(slot, true);
        describe(id);
      });
      steps.append(step);
    });
    nav.append(b, steps);
    box.append(nav);
  }
  box.append(el("div", "sel-name", title));
  box.append(rows([
    ["Entity", `${info.entity} #${info.id}`],
    ["Type", info.type ? productLink(info.type) : ""],
    ["Predefined type", attr.PredefinedType],
    ["Object type", attr.ObjectType],
    ["Description", attr.Description],
    ["Tag", attr.Tag],
    ["GlobalId", attr.GlobalId],
  ]));

  revealInTree(info);
  if (info.path.length) {
    const ol = el("ol", "path");
    for (const p of info.path) ol.append(el("li", "", productLink(p)));
    box.append(group("Location in the model", null, true, ol));
  }

  // The first sets open, the others closed: a Revit door has a dozen.
  const setGroup = (s, k) => {
    const name = el("span", "", s.title);
    const d = group(name, s.rows.length, k < 3, rows(s.rows.map(([n, v]) => [n, v === "" ? "—" : v])), el("div", "more", idLink(s.id, `${s.entity} #${s.id} ›`)));
    d.classList.add("set");
    if (s.from === "type") d.querySelector("summary").append(el("span", "tag", "type"));
    return d;
  };
  const psets = info.sets.filter((s) => !s.quantities && s.rows.length);
  const qsets = info.sets.filter((s) => s.quantities && s.rows.length);
  if (psets.length) box.append(group("Properties", psets.length, true, ...psets.map(setGroup)));
  if (qsets.length) box.append(group("Quantities", qsets.length, true, ...qsets.map(setGroup)));

  if (info.materials.length) {
    const ul = el("ul", "lines");
    for (const m of info.materials) {
      for (const l of m.lines) {
        const li = el("li", "", l.material !== undefined ? idLink(l.material, l.text) : l.text, m.from === "type" && l.depth === 0 ? el("span", "tag", "type") : "");
        li.style.paddingLeft = `${l.depth * 14}px`;
        ul.append(li);
      }
    }
    box.append(group("Materials", null, true, ul));
  }
  if (info.appearance) {
    const a = info.appearance;
    const ul = el("ul", "appearance");
    const colour = (c) => {
      const li = el("li");
      const head = el("div", "rel-head");
      if (c.rgb && c.rgb.every(Number.isFinite)) {
        const [r, g, b] = c.rgb.map((x) => Math.round(Math.min(1, Math.max(0, x)) * 255));
        const sw = el("span", "swatch");
        sw.style.background = `rgba(${r},${g},${b},${1 - (c.transparency || 0)})`;
        head.append(sw, `rgb ${r} ${g} ${b}`);
        if (c.transparency) head.append(el("small", "", ` · transparency ${Math.round(c.transparency * 100)}%`));
      } else {
        head.append(el("small", "", c.unstyled ? "no style" : "no colour"));
      }
      head.append(el("small", "", ` · ${c.source === "material" ? (c.byName ? "from the surface style named as the material (no link in the file)" : "from the material") : c.kind || "on the geometry"}`));
      const way = el("div", "rel-line way");
      c.chain.forEach((p, k) => {
        if (k) way.append(" › ");
        way.append(idLink(p.id, p.name ? `${p.name}` : `${p.entity} #${p.id}`));
      });
      li.append(head, way);
      return li;
    };
    for (const c of a.items) ul.append(colour(c));
    // Hatchings and curve styles of a material say nothing about its colour:
    // left out when the material has one.
    const mats = a.materials.some((c) => c.rgb) ? a.materials.filter((c) => c.rgb && !c.lines) : a.materials;
    for (const c of mats) ul.append(colour(c));
    const note = el("p", "note", a.drawn, a.partial ? " Only the first items were read." : "");
    box.append(group("Appearance", a.items.filter((c) => c.rgb).length + a.materials.filter((c) => c.rgb).length, true, note, ul));
  }
  if (info.classifications.length) {
    const ul = el("ul", "lines");
    for (const c of info.classifications) {
      ul.append(el("li", "", idLink(c.id, [c.system, c.code, c.name].filter(Boolean).join(" · ") || "classification"), c.from === "type" ? el("span", "tag", "type") : ""));
    }
    box.append(group("Classification", info.classifications.length, true, ul));
  }
  if (info.documents.length) {
    const ul = el("ul", "lines");
    for (const d of info.documents) {
      ul.append(el("li", "", idLink(d.id, [d.name, d.code, d.location].filter(Boolean).join(" · ")), d.from === "type" ? el("span", "tag", "type") : ""));
    }
    box.append(group("Documents", info.documents.length, true, ul));
  }

  const value = (a) => {
    if (!a.links || !a.links.length) return a.text || "—";
    const span = el("span");
    a.links.forEach((p, k) => {
      if (k) span.append(", ");
      span.append(productLink(p));
    });
    if (a.count > a.links.length) span.append(el("small", "", ` and ${(a.count - a.links.length).toLocaleString("en-US")} more`));
    return span;
  };
  box.append(group("Attributes", info.attributes.length, !info.sets.length && !info.path.length, rows(info.attributes.map((a) => [a.name, value(a)]))));
  if (info.type) {
    box.append(group(`Type: ${info.type.name || info.type.entity}`, null, false, rows([["Entity", `${info.type.entity} #${info.type.id}`], ...info.type.attributes.map((a) => [a.name, a.text])])));
  }

  if (info.usedBy?.length) {
    const ul = el("ul", "relations");
    for (const g of info.usedBy) {
      const line = el("div", "rel-line");
      g.items.forEach((p, k) => {
        if (k) line.append(", ");
        line.append(productLink(p));
      });
      if (g.count > g.items.length) line.append(el("small", "", ` and ${(g.count - g.items.length).toLocaleString("en-US")} more`));
      ul.append(el("li", "", el("div", "rel-head", el("b", "", g.role), el("small", "", ` (${g.entity}) ${g.count.toLocaleString("en-US")}`)), line));
    }
    const total = info.usedBy.reduce((n, g) => n + g.count, 0);
    box.append(group("Holds and relates", `${info.usedByPartial ? "at least " : ""}${total.toLocaleString("en-US")}`, true, ul));
  }
  if (info.relations.length) {
    const ul = el("ul", "relations");
    for (const r of info.relations) {
      const li = el("li", "", el("div", "rel-head", idLink(r.id, r.entity), r.name ? ` ${r.name}` : "", el("small", "", ` as ${r.roles.join(", ") || "—"}`)));
      for (const o of r.others) {
        const line = el("div", "rel-line", el("span", "role", `${o.role}: `));
        o.items.forEach((p, k) => {
          if (k) line.append(", ");
          line.append(productLink(p));
        });
        if (o.count > o.items.length) line.append(el("small", "", ` and ${(o.count - o.items.length).toLocaleString("en-US")} more`));
        li.append(line);
      }
      ul.append(li);
    }
    const more = info.moreRelations ? el("p", "muted", `and ${info.moreRelations.toLocaleString("en-US")} more relationships`) : "";
    box.append(group("Referenced by", info.relations.length + info.moreRelations, false, ul, more));
  }
  $("panel").scrollTop = 0;
}

// --- Input ----------------------------------------------------------------

const pointers = new Map();
let gesture = null;

/// The camera set from an eye and a target.
function lookFrom(e, t) {
  const d = sub(e, t);
  const len = Math.hypot(...d);
  if (!(len > 1e-9) || !Number.isFinite(len)) return;
  camera.target = t;
  camera.distance = len;
  camera.pitch = Math.asin(Math.max(-1, Math.min(1, d[2] / len)));
  camera.yaw = Math.atan2(d[1], d[0]);
}

/// `v` turned by `angle` about the unit axis `k` through `p`.
function turn(v, p, k, angle) {
  const r = sub(v, p);
  const c = Math.cos(angle), s = Math.sin(angle);
  const kxr = cross(k, r);
  const kr = dot(k, r);
  return [0, 1, 2].map((a) => p[a] + r[a] * c + kxr[a] * s + k[a] * kr * (1 - c));
}

/// Turns the camera about `pivot` (the target when null): about the
/// vertical, then about the horizontal axis of the view.
function orbit(dx, dy, pivot) {
  const p = pivot ?? camera.target;
  const pitch = Math.max(-1.55, Math.min(1.55, camera.pitch + dy * 0.008));
  const dpitch = pitch - camera.pitch;
  const dyaw = -dx * 0.008;
  let e = turn(eye(), p, [0, 0, 1], dyaw);
  let t = turn(camera.target, p, [0, 0, 1], dyaw);
  if (dpitch !== 0) {
    let r = cross(unit(sub(t, e)), [0, 0, 1]);
    if (Math.hypot(...r) > 1e-9) {
      r = unit(r);
      // Raising the eye: a turn about the right axis.
      e = turn(e, p, r, -dpitch);
      t = turn(t, p, r, -dpitch);
    }
  }
  lookFrom(e, t);
  camera.pitch = Math.max(-1.55, Math.min(1.55, camera.pitch));
}

/// Moves the camera towards `p` (factor below 1) or away from it, the
/// direction of view unchanged: zooming to the point of the scene.
function zoomTo(p, factor) {
  const e = eye();
  const away = Math.hypot(...sub(e, p));
  const lo = Math.max(size() * 1e-6, 0.002);
  const hi = size() * 50;
  let k = factor;
  if (away * k < lo) k = lo / Math.max(away, 1e-12);
  if (away * k > hi && k > 1) k = Math.max(1, hi / Math.max(away, 1e-12));
  if (!(k > 0) || !Number.isFinite(k)) return;
  const ne = [0, 1, 2].map((a) => p[a] + (e[a] - p[a]) * k);
  const nt = [0, 1, 2].map((a) => p[a] + (camera.target[a] - p[a]) * k);
  lookFrom(ne, nt);
}

/// The depth of `p` along the view (the target's when null).
function depthOf(p) {
  if (!p) return camera.distance;
  const f = frame();
  return Math.max(dot(sub(p, f.eye), f.forward), camera.distance * 1e-3);
}

/// Looks for the pivot of the gesture `g` at a pointer: until it is
/// known, the camera turns about its target and zooms to the pointer's ray.
function seekPivot(g, clientX, clientY) {
  pivotAt(clientX, clientY).then((p) => {
    if (gesture === g && p) g.pivot = p;
  });
}

const middle = () => {
  const [a, b] = [...pointers.values()];
  return { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
};

canvas.addEventListener("pointerdown", (e) => {
  canvas.setPointerCapture(e.pointerId);
  pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
  gesture = { moved: 0, pan: e.button === 2 || e.shiftKey || e.button === 1, x: e.clientX, y: e.clientY, pivot: null };
  if (pointers.size === 2) {
    const m = middle();
    seekPivot(gesture, m.x, m.y);
  } else if (pointers.size === 1) {
    seekPivot(gesture, e.clientX, e.clientY);
  }
});

canvas.addEventListener("pointermove", (e) => {
  const prev = pointers.get(e.pointerId);
  if (!prev || !gesture) return;
  const dx = e.clientX - prev.x, dy = e.clientY - prev.y;
  gesture.moved += Math.abs(dx) + Math.abs(dy);
  if (pointers.size === 2) {
    // Two fingers: pinch to zoom to the point between them, move together
    // to pan.
    const [a, b] = [...pointers.values()];
    const before = Math.hypot(a.x - b.x, a.y - b.y);
    pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    const [c, d] = [...pointers.values()];
    const after = Math.hypot(c.x - d.x, c.y - d.y);
    const m = middle();
    if (before > 0 && after > 0) zoomTo(gesture.pivot ?? pointOnRay(m.x, m.y), before / after);
    pan(dx / 2, dy / 2, depthOf(gesture.pivot));
  } else {
    pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (gesture.pan) {
      pan(dx, dy, depthOf(gesture.pivot));
    } else {
      orbit(dx, dy, gesture.pivot);
    }
  }
  userMoved = true;
  redraw();
});

/// Moves the camera with the pointer: a point at `depth` follows it.
function pan(dx, dy, depth = camera.distance) {
  const { right, up } = frame();
  const k = (2 * depth * Math.tan(FOV / 2)) / canvas.clientHeight;
  for (let a = 0; a < 3; a++) camera.target[a] += (-right[a] * dx + up[a] * dy) * k;
}

const endPointer = (e) => {
  pointers.delete(e.pointerId);
  if (pointers.size === 0 && gesture) {
    if (gesture.moved < 6 && e.type === "pointerup" && e.button === 0) {
      pickAt(e.clientX, e.clientY).then((hit) => {
        select(hit ? hit.slot : -1);
        showPoint(hit?.point ?? null);
      });
    }
    gesture = null;
  } else if (pointers.size === 1 && gesture) {
    // From two fingers to one: turning goes on about the same point.
    const [p] = [...pointers.values()];
    gesture = { moved: gesture.moved, pan: false, x: p.x, y: p.y, pivot: gesture.pivot };
  }
};
canvas.addEventListener("pointerup", endPointer);
canvas.addEventListener("pointercancel", endPointer);
canvas.addEventListener("contextmenu", (e) => e.preventDefault());

canvas.addEventListener("dblclick", async (e) => {
  const hit = await pickAt(e.clientX, e.clientY);
  if (hit?.point) {
    camera.target = hit.point;
    camera.distance = Math.max(camera.distance * 0.6, size() * 0.01);
    userMoved = true;
    redraw();
  }
});

/// The point the wheel zooms to: found at the first turn of the wheel,
/// kept while the pointer stays and the wheel keeps turning.
let wheel = null;

canvas.addEventListener("wheel", (e) => {
  e.preventDefault();
  const now = performance.now();
  if (!wheel || now - wheel.time > 400 || Math.hypot(e.clientX - wheel.x, e.clientY - wheel.y) > 4) {
    const w = { x: e.clientX, y: e.clientY, time: now, point: null };
    wheel = w;
    pivotAt(e.clientX, e.clientY).then((p) => {
      if (p) w.point = p;
    });
  }
  wheel.time = now;
  const factor = Math.exp(e.deltaY * (e.deltaMode === 1 ? 0.05 : 0.0015));
  zoomTo(wheel.point ?? pointOnRay(e.clientX, e.clientY), factor);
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
// The bar's height (it wraps on narrow screens), for a panel placed under it.
new ResizeObserver(() => {
  document.documentElement.style.setProperty("--bar", `${document.querySelector(".bar").offsetHeight}px`);
}).observe(document.querySelector(".bar"));
// iOS and iPadOS map `accept` to known file types: extensions they do not
// know (.ifc, .ifcXML, .ifcZIP) would be greyed out and could not be
// picked. There, accept any file: the format is detected from the content.
const appleTouch = /iPad|iPhone|iPod/.test(navigator.userAgent) || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
if (appleTouch) $("file").removeAttribute("accept");
$("file").addEventListener("change", () => {
  if ($("file").files.length) openFiles($("file").files);
  $("file").value = "";
});
$("add-file").addEventListener("change", () => {
  const added = [...$("add-file").files];
  $("add-file").value = "";
  if (added.length) openFiles([...sceneFiles, ...added]);
});
$("add").addEventListener("click", () => $("add-file").click());
/// The registered IFC versions (from the module) and the schema of the
/// model shown, for saving.
let registry = [];
let modelSchema = "";

const STATUS_GROUPS = [
  ["current", "Current releases"],
  ["retired", "Earlier releases"],
  ["historic", "Earlier releases"],
  ["candidate", "Candidates, previews and extensions"],
  ["extension", "Candidates, previews and extensions"],
  ["development", "Candidates, previews and extensions"],
];

/// Fills the versions of the save dialog: the model's first, then every
/// registered one; IFC5 takes the classes of IFC4.3 or later.
function saveVersions() {
  const format = $("save-format").value;
  const select = $("save-target");
  const kept = select.value;
  const ifcx = format === "ifcx";
  const g43 = registry.find((e) => e.id === "IFC4X3_ADD2")?.generation ?? 3;
  const own = registry.find((e) => e.id === modelSchema);
  const ownOk = !ifcx || (own?.generation ?? -1) >= g43;
  select.textContent = "";
  const first = document.createElement("option");
  first.value = "";
  first.textContent = ifcx && !ownOk
    ? "IFC5 (IFCX alpha): classes of IFC4.3, the model migrated to it"
    : ifcx
      ? `IFC5 (IFCX alpha): classes of the model's ${modelSchema}`
      : `Keep the model's (${modelSchema})`;
  select.append(first);
  const groups = new Map();
  for (const [status, label] of STATUS_GROUPS) {
    if (!groups.has(label)) {
      const g = document.createElement("optgroup");
      g.label = label;
      groups.set(label, g);
    }
  }
  for (const e of registry) {
    if (e.id === modelSchema) continue;
    const label = STATUS_GROUPS.find(([st]) => st === e.status)?.[1] ?? "Candidates, previews and extensions";
    const o = document.createElement("option");
    o.value = e.id;
    o.textContent = `${e.release} (${e.id})`;
    o.disabled = ifcx && e.generation < g43;
    groups.get(label).append(o);
  }
  for (const g of groups.values()) if (g.children.length) select.append(g);
  select.value = [...select.options].some((o) => o.value === kept && !o.disabled) ? kept : "";
  $("save-note").textContent = ifcx
    ? "IFC5 (IFCX) is the JSON format of the IFC5 development of buildingSMART, still in alpha: its classes follow IFC4.3, and the geometry is written as meshes."
    : "";
}
$("save-format").addEventListener("change", saveVersions);

$("save").addEventListener("click", () => {
  if (!worker) return;
  saveVersions();
  const dialog = $("save-as");
  dialog.returnValue = "";
  dialog.showModal();
});

$("save-as").addEventListener("close", () => {
  const dialog = $("save-as");
  if (dialog.returnValue !== "go" || !worker) return;
  const format = $("save-format").value;
  const target = $("save-target").value || null;
  const ext = { step: "ifc", ifcxml: "ifcXML", ifczip: "ifcZIP", "ifczip-xml": "ifcZIP", ifcx: "ifcx" }[format] ?? "ifc";
  const base = (sceneFiles[0]?.name ?? "model").replace(/\.(ifc|ifcxml|ifczip|ifcx|xml|zip|stp|step|p21)$/i, "");
  const name = `${base}${sceneFiles.length > 1 ? ".federated" : ""}${target ? `.${target}` : ""}.${ext}`;
  $("save").disabled = true;
  status(target ? `converting to ${target} and writing ${name}` : `writing ${name}`);
  worker.postMessage({ type: "save", name, format, target });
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
    const dropped = [...e.dataTransfer.files];
    // Dropped on the scene while a model is shown: added to it.
    if (dropped.length) openFiles(target === canvas && sceneFiles.length ? [...sceneFiles, ...dropped] : dropped);
  });
}
window.addEventListener("resize", redraw);

// The background: the page's parameter, else the option saved here, else
// the theme's.
const SAVED = "ifcforge.viewer.background";
const savedBackground = (() => {
  try {
    return localStorage.getItem(SAVED);
  } catch (e) {
    return null;
  }
})();
function showBackgroundOption() {
  $("background-auto").checked = !background;
  if (background) $("background").value = `#${background.map((x) => Math.round(x * 255).toString(16).padStart(2, "0")).join("")}`;
}
function saveBackground(value) {
  try {
    if (value) localStorage.setItem(SAVED, value);
    else localStorage.removeItem(SAVED);
  } catch (e) {
    // Storage refused (private browsing, embedded): the choice lasts this visit.
  }
}
// Inside another page, the snippet decides it (embed.js always sends one).
setBackground(params.get("background") ?? (embedded ? "#ffffff" : savedBackground));
showBackgroundOption();
$("background").addEventListener("input", () => {
  setBackground($("background").value);
  $("background-auto").checked = false;
  if (!params.has("background")) saveBackground($("background").value);
});
$("background-auto").addEventListener("change", () => {
  const value = $("background-auto").checked ? null : $("background").value;
  setBackground(value);
  if (!params.has("background")) saveBackground(value);
});

// Full screen, where the browser allows it (an iframe needs allow="fullscreen").
if (document.fullscreenEnabled) {
  $("fullscreen").hidden = false;
  $("fullscreen").addEventListener("click", () => {
    if (document.fullscreenElement) document.exitFullscreen();
    else document.documentElement.requestFullscreen().catch(() => {});
  });
}

/// Downloads a file named by the page's address, then opens it.
async function openAddress(src) {
  let url;
  try {
    url = new URL(src, location.href);
  } catch (e) {
    status(`error: ${src} is not an address`);
    loaderError(`${src} is not an address`);
    return;
  }
  const name = decodeURIComponent(url.pathname.split("/").pop() || "") || "model.ifc";
  $("empty").hidden = true;
  $("bar").hidden = false;
  $("title").textContent = name;
  status(`Downloading ${name}`);
  downloadProgress(name, 0, 0);
  try {
    const response = await fetch(url);
    if (!response.ok) throw new Error(`the server answered ${response.status} ${response.statusText}`.trim());
    // A compressed transfer announces the compressed size: the size of
    // the file is then unknown.
    const encoded = (response.headers.get("content-encoding") || "identity") !== "identity";
    let total = encoded ? 0 : Number(response.headers.get("content-length")) || 0;
    const parts = [];
    let done = 0;
    const reader = response.body.getReader();
    for (;;) {
      const { done: end, value } = await reader.read();
      if (end) break;
      parts.push(value);
      done += value.length;
      if (done > total) total = 0;
      status(total > 0 ? `Downloading ${name}: ${Math.floor((100 * done) / total)}%` : `Downloading ${name}: ${(done / 1048576).toFixed(1)} MiB`);
      downloadProgress(name, done, total);
    }
    openFile(new File(parts, name));
  } catch (e) {
    const crossSite = url.origin !== location.origin;
    const message = `${name} could not be downloaded: ${e && e.message ? e.message : e}${crossSite ? ". A file of another site is shown only when that site allows it (CORS)." : ""}`;
    status(`error: ${message}`);
    loaderError(message);
    tellParent({ type: "ifcforge-error", message });
  }
}

// Inside another page: the page sends the file and the background.
if (embedded) {
  $("empty").hidden = true;
  $("bar").hidden = false;
  $("open").hidden = true;
  $("add").hidden = true;
  status("Waiting for the model");
  // The page is downloading a file for it (embed.js with src).
  if (params.has("wait")) {
    showLoader("");
    setLoader("Waiting for the model", null);
  }
  window.addEventListener("message", (e) => {
    if (e.source !== window.parent) return;
    const m = e.data || {};
    if (m.type === "ifcforge-progress") {
      downloadProgress(String(m.name || ""), Number(m.done) || 0, Number(m.total) || 0);
    } else if (m.type === "ifcforge-failed") {
      status(`error: ${m.message}`);
      loaderError(String(m.message || ""));
    } else if (m.type === "ifcforge-open" && m.file instanceof Blob) {
      openFile(m.file instanceof File ? m.file : new File([m.file], m.name || "model.ifc"));
    } else if (m.type === "ifcforge-background") {
      setBackground(m.color || "#ffffff");
    }
  });
  tellParent({ type: "ifcforge-ready" });
}
// A federated model kept in the library: written as STEP, in its schema.
let keeping = false;
$("keep").addEventListener("click", () => {
  if (!worker || !federation) return;
  keeping = true;
  $("keep").disabled = true;
  $("save").disabled = true;
  const base = (sceneFiles[0]?.name ?? "model").replace(/\.(ifc|ifcxml|ifczip|ifcx|xml|zip|stp|step|p21)$/i, "");
  const name = `${base}.federated.ifc`;
  status(`writing ${name} for the library`);
  worker.postMessage({ type: "save", name, format: "step", target: null });
});

// The options start from the settings of the application; changed here,
// they are kept there.
{
  const s = loadSettings();
  $("coordinates").value = s.coordinates === "project" ? "project" : "map";
  $("memory").value = s.memory ?? "";
  $("openings").checked = !!s.openings;
  $("spaces").checked = !!s.spaces;
  $("drawings").checked = !!s.drawings;
  if (!embedded) {
    $("coordinates").addEventListener("change", () => saveSettings({ coordinates: $("coordinates").value }));
    $("memory").addEventListener("change", () => saveSettings({ memory: $("memory").value.trim() === "" ? null : Math.max(0, parseInt($("memory").value, 10) || 0) }));
    for (const id of ["openings", "spaces", "drawings"]) $(id).addEventListener("change", () => saveSettings({ [id]: $(id).checked }));
  }
}

/// The models of the library shown (`?lib=`), and the figures of the scene.
let libraryIds = null;
let figures = null;
const thumbMode = params.has("thumb") && window.parent !== window;

/// A picture of the scene for the library's card (640 × 360, WebP or PNG,
/// drawn at twice that and cropped to the model),
/// with a transparent ground: drawn on black and on white, the difference
/// gives each pixel's coverage, so it suits the light and the dark theme.
function picture(w = 1280, h = 720) {
  if (!renderer || !products.length) return null;
  const saved = background;
  const grab = (bg) => {
    background = bg;
    draw();
    const c = document.createElement("canvas");
    c.width = w;
    c.height = h;
    const x = c.getContext("2d", { willReadFrequently: true });
    const s = Math.max(w / canvas.width, h / canvas.height);
    const sw = w / s, sh = h / s;
    x.drawImage(canvas, (canvas.width - sw) / 2, (canvas.height - sh) / 2, sw, sh, 0, 0, w, h);
    return [c, x, x.getImageData(0, 0, w, h)];
  };
  try {
    const [, , black] = grab([0, 0, 0]);
    const [c, x, white] = grab([1, 1, 1]);
    background = saved;
    draw();
    const out = x.createImageData(w, h);
    const k = black.data, wh = white.data, o = out.data;
    for (let i = 0; i < o.length; i += 4) {
      const a = 1 - (wh[i] - k[i] + wh[i + 1] - k[i + 1] + wh[i + 2] - k[i + 2]) / 765;
      if (a <= 0.004) continue;
      o[i] = Math.min(255, k[i] / a);
      o[i + 1] = Math.min(255, k[i + 1] / a);
      o[i + 2] = Math.min(255, k[i + 2] / a);
      o[i + 3] = Math.round(a * 255);
    }
    x.putImageData(out, 0, 0);
    // Cropped to what is drawn, centred with a margin, at half the size.
    let x0 = w, y0 = h, x1 = -1, y1 = -1;
    for (let y = 0; y < h; y++) {
      for (let i = y * w * 4 + 3, xx = 0; xx < w; xx++, i += 4) {
        if (o[i] > 8) {
          if (xx < x0) x0 = xx;
          if (xx > x1) x1 = xx;
          if (y < y0) y0 = y;
          if (y > y1) y1 = y;
        }
      }
    }
    if (x1 < 0) return null;
    const tw = w / 2, th = h / 2;
    const bw = x1 - x0 + 1, bh = y1 - y0 + 1;
    const k2 = Math.min((tw * 0.86) / bw, (th * 0.84) / bh);
    const t = document.createElement("canvas");
    t.width = tw;
    t.height = th;
    const tx = t.getContext("2d");
    tx.imageSmoothingQuality = "high";
    tx.drawImage(c, x0, y0, bw, bh, (tw - bw * k2) / 2, (th - bh * k2) / 2, bw * k2, bh * k2);
    const webp = t.toDataURL("image/webp", 0.86);
    return webp.startsWith("data:image/webp") ? webp : t.toDataURL("image/png");
  } catch {
    background = saved;
    return null;
  }
}

/// Keeps the picture and the figures of a model of the library shown alone.
function keepPicture() {
  if (embedded && !thumbMode) return;
  if (!libraryIds || libraryIds.length !== 1 || federation) return finishThumb();
  const thumb = picture();
  const changes = { ...(figures || {}) };
  if (thumb) changes.thumb = thumb;
  store.update(libraryIds[0], changes).catch(() => {}).finally(finishThumb);
}
function finishThumb() {
  if (thumbMode) window.parent.postMessage({ type: "ifcforge-thumb" }, location.origin);
}

/// Models of the library (`?lib=id,id`): one is opened, several are
/// federated after asking how.
async function openLibrary(ids) {
  libraryIds = ids;
  $("empty").hidden = true;
  $("bar").hidden = false;
  status("Reading the library");
  try {
    const files = await Promise.all(ids.map((id) => store.file(id)));
    const opened = openFiles(files);
    // Cancelling the federation leaves the page empty: back to the start.
    opened.then(() => {
      if (!sceneFiles.length) {
        $("empty").hidden = false;
        $("bar").hidden = true;
      }
    });
  } catch (e) {
    status(`error: ${e.message || e}`);
    loaderError(e.message || String(e));
  }
}

if (params.get("lib") && (!embedded || thumbMode)) openLibrary(params.get("lib").split(",").filter(Boolean));
else if (params.get("src")) openAddress(params.get("src"));
matchMedia("(prefers-color-scheme: dark)").addEventListener?.("change", redraw);
window.addEventListener("ifcforge-theme", redraw);
// For automated checks: the camera, the scene and the selection.
window.ifcforgeViewer = {
  camera, fit, topView, select, pickAt, ready,
  get renderer() { return renderer?.name ?? null; },
  get products() { return products.length; },
  get batches() { return renderer?.batches ?? 0; },
  get texts() { return texts.length; },
};
