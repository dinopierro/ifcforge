// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// The application: the library of models kept in this browser, the
// federated models, the settings, and for each model the check with its
// report and the conversion to another format or IFC version, in a side
// sheet. A check or a conversion shows the progress of every step:
// percentage, amounts, speed and time left when its total is known, an
// animated bar when it is not, and always its elapsed time and what it is
// doing; the clocks tick on their own, even while the engine is busy.

import * as store from "./store.js?v=__BUILD__";
import { load as loadSettings, save as saveSettings, BACKGROUND } from "./settings.js?v=__BUILD__";

const $ = (id) => document.getElementById(id);

// A link of the former page with a model to show: the viewer shows it.
{
  const given = new URLSearchParams(location.search).get("model");
  if (given) location.replace(`view.html?src=${encodeURIComponent(given)}`);
}

// Steps, by the keys the worker sends (engine steps and its own).
const STEPS = {
  load: { label: "Loading the engine", unit: "bytes" },
  start: { label: "Starting the engine" },
  identify: { label: "Identifying the file" },
  "schema-download": { label: "Downloading the schema", unit: "bytes" },
  storage: { label: "Preparing browser storage" },
  decompress: { label: "Decompressing", unit: "bytes" },
  schema: { label: "Compiling the schema", unit: "steps" },
  transcode: { label: "Transcoding ifcXML", unit: "bytes" },
  scan: { label: "Reading", unit: "bytes" },
  validate: { label: "Checking instances", unit: "instances" },
  rules: { label: "Evaluating rules", unit: "instances" },
  reverse: { label: "Indexing references", unit: "instances", nested: true },
  unique: { label: "Comparing UNIQUE values", unit: "instances" },
  global: { label: "Evaluating global rules", unit: "rules" },
  lines: { label: "Locating lines", unit: "bytes" },
  buildingsmart: { label: "Running the buildingSMART rules", unit: "rules" },
  geometry: { label: "Meshing the geometry", unit: "products" },
  report: { label: "Building the report" },
  cleanup: { label: "Freeing browser storage" },
  // Conversion (the engine names its stages).
  "schema-load": { label: "Compiling the schema" },
  "identifying the file": { label: "Identifying the file" },
  decompressing: { label: "Decompressing", unit: "bytes" },
  "compiling the schema": { label: "Compiling the schema", unit: "steps" },
  "transcoding ifcXML": { label: "Transcoding ifcXML", unit: "bytes" },
  reading: { label: "Reading", unit: "bytes" },
  "checking instances": { label: "Checking instances", unit: "instances" },
  "evaluating rules": { label: "Evaluating rules", unit: "instances" },
  "indexing references": { label: "Indexing references", unit: "instances", nested: true },
  "comparing UNIQUE values": { label: "Comparing UNIQUE values", unit: "instances" },
  "evaluating global rules": { label: "Evaluating global rules", unit: "rules" },
  "locating lines": { label: "Locating lines", unit: "bytes" },
  "converting instances": { label: "Converting instances", unit: "instances" },
  writing: { label: "Writing", unit: "instances" },
  "opening the result": { label: "Opening the converted model" },
  output: { label: "Saving the result" },
};


// What the sheet does: "check" or "convert", on which item of the library.
let mode = "check";
let item = null;
let file = null;
let worker = null;
let result = null;
let rows = new Map();
let active = []; // keys of the steps in progress, innermost last
let started = 0;
let ticker = null;
let settings = loadSettings();

function human(n) {
  if (n >= 1 << 30) return (n / (1 << 30)).toFixed(2) + " GiB";
  if (n >= 1 << 20) return (n / (1 << 20)).toFixed(1) + " MiB";
  if (n >= 1 << 10) return (n / (1 << 10)).toFixed(1) + " KiB";
  return n + " B";
}
const amount = (unit, n) => (unit === "bytes" ? human(n) : Math.round(n).toLocaleString("en"));
const unitText = (unit) => (unit && unit !== "bytes" && unit !== "steps" ? " " + unit : "");
function secs(s) {
  if (s >= 3600) return `${Math.floor(s / 3600)}h${String(Math.floor((s % 3600) / 60)).padStart(2, "0")}m`;
  if (s >= 60) return `${Math.floor(s / 60)}m${String(Math.floor(s % 60)).padStart(2, "0")}s`;
  return s.toFixed(1) + " s";
}


function makeRow(key) {
  const info = STEPS[key] || { label: key };
  const el = document.createElement("li");
  el.className = "stage running" + (info.nested ? " nested" : "");
  el.innerHTML =
    '<span class="icon" aria-hidden="true"></span><span class="label"></span>' +
    '<span class="bar"><i></i></span><span class="num"></span>' +
    '<span class="detail"></span><span class="meta"></span>';
  el.querySelector(".label").textContent = info.label;
  $("stages").appendChild(el);
  const row = {
    key, info, el,
    bar: el.querySelector(".bar"),
    fill: el.querySelector(".bar i"),
    num: el.querySelector(".num"),
    detail: el.querySelector(".detail"),
    meta: el.querySelector(".meta"),
    t0: performance.now(), done: 0, total: 0, finished: false,
  };
  rows.set(key, row);
  return row;
}

function finish(row, failed) {
  if (row.finished) return;
  row.finished = true;
  row.t1 = performance.now();
  if (row.info.nested && active.length) {
    // The step it was nested in did not advance meanwhile: its speed and
    // time left leave this time out.
    const outer = rows.get(active[active.length - 1]);
    outer.paused = (outer.paused || 0) + (row.t1 - row.t0);
  }
  if (row.total > 0) row.done = Math.max(row.done, row.total);
  row.el.classList.remove("running");
  row.el.classList.add(failed ? "failed" : "done");
  draw(row);
}

// A step reported by the worker: it becomes the current one; the steps in
// progress end, except those it is nested in.
function step(key, done, total, detail) {
  let row = rows.get(key);
  // The engine identifies the file again when it starts: already shown.
  if (row && row.finished && key === "identify") return;
  if (!row || row.finished) {
    if (row) { row.el.remove(); rows.delete(key); }
    const nested = (STEPS[key] || {}).nested;
    while (active.length && !nested) finish(rows.get(active.pop()));
    row = makeRow(key);
    active.push(key);
  } else {
    const i = active.indexOf(key);
    if (i >= 0) while (active.length > i + 1) finish(rows.get(active.pop()));
  }
  if (total > 0 && done < row.done && row.total === total && detail === row.lastDetail) {
    // Never go backwards within one pass.
    done = row.done;
  }
  if (detail !== row.lastDetail && total > 0 && done < row.done) {
    // A new pass of the same step: its clock for speed restarts.
    row.passT0 = performance.now();
  }
  row.done = done;
  row.total = total;
  row.lastDetail = detail;
  if (detail) row.detailText = detail;
  draw(row);
}

function draw(row) {
  const now = row.finished ? row.t1 : performance.now();
  const elapsed = (now - row.t0) / 1000;
  const unit = row.info.unit || "";
  const known = row.total > 0;
  row.bar.classList.toggle("indet", !known && !row.finished);
  if (known || row.finished) {
    const pct = known ? Math.min(100, (row.done * 100) / row.total) : 100;
    row.fill.style.width = pct.toFixed(1) + "%";
  } else {
    row.fill.style.width = "";
  }
  let num = "";
  if (known && !row.finished) {
    num = `${((Math.min(row.done, row.total) * 100) / row.total).toFixed(1)}%  ·  ${amount(unit, Math.min(row.done, row.total))} / ${amount(unit, row.total)}${unitText(unit)}`;
  } else if (row.done > 0 && unit && unit !== "steps") {
    num = `${amount(unit, Math.max(row.done, row.total))}${unitText(unit)}`;
  } else if (!row.finished) {
    num = "working…";
  }
  row.num.textContent = num;
  row.detail.textContent = row.finished ? "" : row.detailText || "";
  const meta = [row.finished ? `done in ${secs(elapsed)}` : `${secs(elapsed)} elapsed`];
  const since = (now - (row.passT0 || row.t0) - (row.passT0 ? 0 : row.paused || 0)) / 1000;
  if (row.done > 0 && since > 0.5 && unit && unit !== "steps" && unit !== "rules") {
    const rate = row.done / since;
    meta.push(unit === "bytes" ? `${human(rate)}/s` : `${Math.round(rate).toLocaleString("en")} ${unit}/s`);
    if (!row.finished && known && row.done < row.total && since > 1) {
      meta.push(`about ${secs((row.total - row.done) / rate)} left`);
    }
  }
  row.meta.textContent = meta.join("  ·  ");
}

function tick() {
  for (const key of active) draw(rows.get(key));
  const cur = active.length ? rows.get(active[active.length - 1]) : null;
  const total = (performance.now() - started) / 1000;
  $("overall").textContent = `${secs(total)}${cur ? "  ·  " + cur.info.label.toLowerCase() : ""}`;
  $("status").textContent = `${mode === "check" ? "Checking" : "Converting"}… ${secs(total)}`;
}

function stopTicker(ok) {
  clearInterval(ticker);
  ticker = null;
  while (active.length) finish(rows.get(active.pop()), !ok);
  $("overall-icon").className = ok ? "spinner ok" : "spinner failed";
}

function save(name, type, body) {
  const url = URL.createObjectURL(new Blob([body], { type }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 10000);
}

/// The result of a conversion.
function converted(m) {
  result = { output: m, html: m.html, json: m.report };
  const v = $("verdict");
  const migrated = m.verdict !== null;
  const valid = m.validation ? m.validation.valid : null;
  let word = "CONVERTED";
  let cls = "valid";
  if (migrated && m.verdict === "lossy") { word = "CONVERTED, WITH LOSSES"; cls = "read_only"; }
  else if (migrated) word = m.verdict === "unchanged" ? "CONVERTED, NOTHING CHANGED" : "CONVERTED, NOTHING LOST";
  if (valid === false) cls = "invalid";
  v.className = "verdict " + cls;
  v.innerHTML = "<b></b><div></div>";
  v.firstChild.textContent = word;
  const schema = m.ifcx ? `IFC5 (IFCX alpha), with the classes of ${m.target}` : `schema ${m.target}`;
  const parts = [`${m.name}: ${human(m.bytes)}, ${m.instances.toLocaleString("en")} instances, ${schema}` +
    (migrated ? ` (from ${m.source})` : "") + "."];
  if (migrated) {
    parts.push(m.losses ? `${m.losses.toLocaleString("en")} occurrences of changes that lose information: see the report.` : "Every change kept the information.");
  }
  if (valid !== null) {
    parts.push(valid ? "The result is valid." : `The result is not valid (${m.validation.errors} errors, ${m.validation.rules_violated} rules violated).`);
  }
  v.lastChild.textContent = parts.join(" ");
  $("save-output").hidden = false;
  $("save-output").textContent = `Download ${m.name}`;
  for (const id of ["open-html", "save-html", "save-json"]) $(id).hidden = !migrated;
  $("report").hidden = !migrated;
  if (migrated) $("report").srcdoc = m.html;
  $("version").textContent = m.version;
}

// --- The sheet: check or convert one item ---------------------------------

// IFC5 (IFCX) takes its classes from IFC4.3: with it, the schema versions
// are those from IFC4.3 on, the default saying so.
function formatChanged() {
  const ifcx = $("format").value === "ifcx";
  const target = $("target");
  target.options[0].textContent = ifcx ? "IFC5 (IFCX alpha): IFC4.3 classes, earlier files migrated" : "Keep the schema of the file";
  for (const o of target.options) {
    if (o.value) o.disabled = ifcx && !/^IFC4X[3-9]/.test(o.value);
  }
  if (target.selectedOptions[0]?.disabled) target.value = "";
}
$("format").addEventListener("change", formatChanged);

function checkSummary() {
  const on = [];
  if (settings.rules) on.push("the rules of the schema");
  if (settings.buildingsmart) on.push("the buildingSMART rules");
  if (settings.geometry) on.push("the geometry");
  const what = on.length ? `Checks the instances, ${on.join(", ")}` : "Checks the instances only";
  return `${what}${settings.strict ? ", reading strictly" : ""}${settings.memory ? `, within ${settings.memory} MiB` : ""}. Change this in Settings.`;
}

function describeItem(it) {
  const parts = [it.format, it.schema, human(it.size)].filter(Boolean);
  if (it.kind === "federation" && it.sources?.length) parts.push(`federated from ${it.sources.join(", ")}`);
  return parts.join(" · ");
}

function openTask(kind, it) {
  if (worker) worker.terminate();
  worker = null;
  if (ticker) stopTicker(false);
  mode = kind;
  item = it;
  file = null;
  result = null;
  settings = loadSettings();
  $("task-kind").textContent = kind === "check" ? "Check with report" : "Save in another format or version";
  $("task-title").textContent = it.name;
  $("task-file").textContent = describeItem(it);
  $("opt-check").hidden = kind !== "check";
  $("opt-convert").hidden = kind !== "convert";
  $("check-options").textContent = checkSummary();
  $("validate").checked = settings.validate;
  formatChanged();
  $("run").textContent = kind === "check" ? "Check again" : "Convert";
  $("run").hidden = kind === "check";
  $("run").disabled = false;
  $("progress").hidden = true;
  $("result").hidden = true;
  $("status").textContent = "";
  $("task").showModal();
  if (kind === "check") run();
}

function closeTask() {
  if (worker) worker.terminate();
  worker = null;
  if (ticker) stopTicker(false);
  if ($("task").open) $("task").close();
}
$("task-close").addEventListener("click", closeTask);
$("task").addEventListener("cancel", (e) => {
  e.preventDefault();
  closeTask();
});
$("run").addEventListener("click", run);

async function run() {
  if (!item) return;
  try {
    file = await store.file(item.id);
  } catch (e) {
    $("status").textContent = "Error: " + (e.message || e);
    return;
  }
  if (worker) worker.terminate();
  worker = mode === "check"
    ? new Worker("worker.js?v=__BUILD__")
    : new Worker("convert.js?v=__BUILD__", { type: "module" });
  rows = new Map();
  active = [];
  $("stages").innerHTML = "";
  $("progress").hidden = false;
  $("result").hidden = true;
  $("run").disabled = true;
  $("overall-icon").className = "spinner";
  const options = {
    strict: settings.strict,
    rules: settings.rules,
    buildingsmart: settings.buildingsmart,
    geometry: settings.geometry,
    memory_mib: settings.memory ? Math.max(0, parseInt(settings.memory, 10) || 0) : null,
  };
  started = performance.now();
  ticker = setInterval(tick, 100);
  tick();
  const ran = worker;
  worker.onmessage = (e) => {
    if (ran !== worker) return;
    const m = e.data;
    if (m.type === "step") step(m.key, m.done, m.total, m.detail || "");
    else if (m.type === "note") {
      const row = active.length ? rows.get(active[active.length - 1]) : null;
      if (row) { row.detailText = m.text; draw(row); }
    } else if (m.type === "converted") {
      stopTicker(true);
      converted(m);
      $("keep-output").hidden = false;
      $("keep-output").disabled = false;
      $("keep-output").textContent = "Keep in the library";
      $("result").hidden = false;
      ended(m.spill);
    } else if (m.type === "done") {
      stopTicker(true);
      result = m;
      $("save-output").hidden = true;
      $("keep-output").hidden = true;
      for (const id of ["open-html", "save-html", "save-json", "report"]) $(id).hidden = false;
      const r = JSON.parse(m.json);
      const words = { valid: "VALID", invalid: "INVALID", read_only: "READ, NOT VALIDATED", unreadable: "UNREADABLE" };
      const v = $("verdict");
      v.className = "verdict " + r.result.outcome;
      v.innerHTML = "<b></b><div></div>";
      v.firstChild.textContent = words[r.result.outcome] || r.result.outcome;
      v.lastChild.textContent = r.input?.converted ? `${r.result.summary}. Converted to be checked: ${r.input.converted}.` : r.result.summary;
      $("report").srcdoc = m.html;
      $("result").hidden = false;
      $("version").textContent = r.tool.version;
      store.update(item.id, { checked: { outcome: r.result.outcome, summary: r.result.summary, at: Date.now() } }).then(refresh, () => {});
      ended(m.spill);
    } else if (m.type === "error") {
      stopTicker(false);
      $("overall").textContent = "stopped";
      $("status").textContent = "Error: " + m.message;
      $("run").disabled = false;
      $("run").hidden = false;
    }
  };
  worker.onerror = (e) => {
    stopTicker(false);
    $("status").textContent = "Error: " + (e.message || "the worker stopped");
    $("run").disabled = false;
    $("run").hidden = false;
  };
  if (mode === "convert") {
    options.format = $("format").value;
    options.target = $("target").value || null;
    options.validate = $("validate").checked;
    worker.postMessage({ file, options });
  } else {
    worker.postMessage({ file, options, userSchema: $("schema").files[0] || null });
  }
}

function ended(spill) {
  const total = (performance.now() - started) / 1000;
  $("overall").textContent = `done in ${secs(total)}`;
  $("status").textContent = `Done in ${secs(total)}${spill ? "" : " (no browser storage for spilling)"}.`;
  $("run").disabled = false;
  $("run").hidden = false;
}

$("open-html").addEventListener("click", () => {
  const url = URL.createObjectURL(new Blob([result.html], { type: "text/html" }));
  window.open(url, "_blank", "noopener");
});
$("save-html").addEventListener("click", () =>
  save(result.output ? `${result.output.name}.migration.html` : `${file.name}.report.html`, "text/html", result.html));
$("save-json").addEventListener("click", () =>
  save(result.output ? `${result.output.name}.migration.json` : `${file.name}.report.json`, "application/json", result.json));
$("save-output").addEventListener("click", () => {
  const o = result.output;
  const url = URL.createObjectURL(o.file);
  const a = document.createElement("a");
  a.href = url;
  a.download = o.name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 60000);
});
$("keep-output").addEventListener("click", async () => {
  const o = result?.output;
  if (!o) return;
  $("keep-output").disabled = true;
  try {
    const extra = { from: item.name };
    if (item.kind === "federation") Object.assign(extra, { kind: "federation", sources: item.sources, options: item.options });
    await store.add(new File([o.file], o.name), extra, true);
    $("keep-output").textContent = "Kept in the library";
    refresh();
  } catch (e) {
    $("keep-output").disabled = false;
    $("status").textContent = "Error: " + (e.message || e);
  }
});

// --- The library ----------------------------------------------------------

let items = [];
let selected = []; // ids of the models selected, in the order chosen
const svg = (d, w = 20, sw = 1.6) => `<svg viewBox="0 0 ${w} ${w}" fill="none" stroke="currentColor" stroke-width="${sw}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="${d}"/></svg>`;
const ICON = {
  remove: svg("M4 5.5h12M8 5.5V4h4v1.5M5.5 5.5l.8 11h7.4l.8-11M8.5 8.5v5M11.5 8.5v5"),
  check: svg("M4 10.5 8 14.5 16 6"),
  save: svg("M10 3v9M6.5 8.5 10 12l3.5-3.5M4 14.5v2h12v-2"),
  report: svg("M5 2.5h6.5L15 6v11.5H5zM11.5 2.5V6H15M7.5 10h5M7.5 13h5"),
  model: svg("M11 2.8 18.5 7v8.2L11 19.4l-7.5-4.2V7zM3.5 7 11 11.2 18.5 7M11 11.2v8.2", 22, 1.2),
  layers: svg("M11 3.5 19 8l-8 4.5L3 8zM3 11.5 11 16l8-4.5M3 15l8 4.5 8-4.5", 22, 1.2),
  tick: svg("M4 10.5 8 14.5 16 6", 20, 2.2),
};

const dateText = (t) => new Date(t).toLocaleDateString("en-GB", { year: "numeric", month: "short", day: "numeric" });
const viewLink = (ids) => `view.html?lib=${ids.map(encodeURIComponent).join(",")}`;
const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
};
const VERDICT = {
  valid: ["valid", "ok"],
  invalid: ["invalid", "bad"],
  read_only: ["read only", "warn"],
  unreadable: ["unreadable", "bad"],
};
/// A size in two parts, for a card's figure: "761.8" and "KiB".
function sizeParts(n) {
  const [v, u] = human(n).split(" ");
  return [v, u || "bytes"];
}
/// The version shown on a card: IFC4X3_ADD2 → IFC4X3, IFC2X3_TC1 → IFC2X3.
const shortSchema = (s) => (s || "").replace(/_(ADD\d|TC\d|RC\d|FINAL)+$/i, "").replace(/_ADD\d_TC\d$/i, "");

function cardFor(it, selectable) {
  const li = el("li", "card");
  if (selected.includes(it.id)) li.dataset.selected = "";
  const open = el("a", "card-open");
  open.href = viewLink([it.id]);
  open.setAttribute("aria-label", `View ${it.name} in 3D`);
  const thumb = el("div", "thumb");
  if (it.thumb) {
    const img = el("img");
    img.alt = "";
    img.src = it.thumb;
    thumb.append(img);
  } else {
    const mark = el("div", "thumb-mark");
    mark.innerHTML = it.kind === "federation" ? ICON.layers : ICON.model;
    thumb.append(mark);
    if (thumbQueue.includes(it.id) || thumbing === it.id) thumb.append(el("div", "thumb-making"));
  }
  const badges = el("div", "thumb-badges");
  badges.append(el("span", "thumb-kind", it.format || "IFC"));
  if (it.schema) badges.append(el("span", "thumb-kind", shortSchema(it.schema)));
  thumb.append(badges);
  if (it.checked) {
    const [word, tone] = VERDICT[it.checked.outcome] || [it.checked.outcome, "warn"];
    const f = el("span", "thumb-flag", word);
    f.dataset.tone = tone;
    f.title = `${it.checked.summary} (checked ${dateText(it.checked.at)})`;
    thumb.append(f);
  }
  if (selectable) {
    const pick = el("button", "thumb-pick");
    pick.type = "button";
    pick.innerHTML = ICON.tick;
    const on = selected.includes(it.id);
    pick.setAttribute("aria-pressed", String(on));
    pick.title = on ? `Selected for a federation${selected.length > 1 ? ` (#${selected.indexOf(it.id) + 1})` : ""}` : "Select for a federation";
    pick.setAttribute("aria-label", `Select ${it.name} for a federation`);
    pick.addEventListener("click", () => {
      selected = on ? selected.filter((x) => x !== it.id) : [...selected, it.id];
      render();
    });
    thumb.append(pick);
  }
  const body = el("div", "card-body");
  const name = el("div", "card-name", it.name);
  name.title = it.name;
  const detail = el(
    "div",
    "card-detail",
    it.kind === "federation" && it.sources?.length
      ? `${it.sources.length} models: ${it.sources.join(", ")}`
      : it.from
        ? `Saved from ${it.from}`
        : `Added ${dateText(it.added)}`,
  );
  detail.title = detail.textContent;
  const stats = el("ul", "card-stats");
  const stat = (v, label, title) => {
    const s = el("li");
    s.append(el("b", null, v), el("small", null, label));
    if (title) s.title = title;
    stats.append(s);
  };
  const [sv, su] = sizeParts(it.size);
  stat(sv, su);
  if (it.products != null) stat(it.products.toLocaleString("en-US"), "products");
  if (it.kind === "federation" && it.sources?.length) stat(String(it.sources.length), "models");
  else if (it.triangles != null) stat(compact(it.triangles), "triangles", `${it.triangles.toLocaleString("en-US")} triangles`);
  body.append(name, detail, stats);
  const foot = el("div", "card-foot");
  const view = el("button", "ghost open", "View");
  view.addEventListener("click", () => (location.href = viewLink([it.id])));
  const check = el("button", "ghost", "Check");
  check.title = "Check against the schema and the buildingSMART rules, with the report";
  check.addEventListener("click", () => openTask("check", it));
  const conv = el("button", "ghost", "Save as…");
  conv.title = "Save in another format or IFC version";
  conv.addEventListener("click", () => openTask("convert", it));
  const del = el("button", "ghost icon-btn");
  del.innerHTML = ICON.remove;
  del.title = `Remove ${it.name} from the library`;
  del.setAttribute("aria-label", del.title);
  del.addEventListener("click", () => askRemove(it));
  foot.append(view, check, conv, el("span", "spacer"), del);
  li.append(open, thumb, body, foot);
  return li;
}
const compact = (n) => (n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e4 ? `${Math.round(n / 1e3)}k` : n.toLocaleString("en-US"));

function render() {
  const q = $("search").value.trim().toLowerCase();
  const match = (it) => !q || it.name.toLowerCase().includes(q) || (it.schema || "").toLowerCase().includes(q) || (it.sources || []).some((s) => s.toLowerCase().includes(q));
  const models = items.filter((it) => it.kind !== "federation");
  const feds = items.filter((it) => it.kind === "federation");
  selected = selected.filter((id) => models.some((m) => m.id === id));
  for (const [list, empty, all, selectable] of [
    ["library-list", "library-empty", models, true],
    ["federated-list", "federated-empty", feds, false],
  ]) {
    const shown = all.filter(match);
    const box = $(list);
    box.textContent = "";
    for (const it of shown) box.append(cardFor(it, selectable));
    box.hidden = all.length === 0;
    $(empty).hidden = all.length > 0;
    if (all.length && !shown.length) box.append(el("li", "nothing", `Nothing matches “${$("search").value.trim()}”.`));
  }
  const total = (list) => human(list.reduce((n, it) => n + (it.size || 0), 0));
  $("library-eyebrow").textContent = models.length ? `In this browser · ${models.length} ${models.length === 1 ? "model" : "models"} · ${total(models)}` : "In this browser";
  $("federated-eyebrow").textContent = feds.length ? `Federated · ${feds.length} ${feds.length === 1 ? "model" : "models"}` : "Federated";
  $("library-tools").hidden = models.length === 0;
  if (selected.length) $("library-list").dataset.picking = "";
  else delete $("library-list").dataset.picking;
  const fed = $("federate-selected");
  fed.hidden = selected.length < 2;
  fed.textContent = `Federate ${selected.length} selected`;
}

function note(text) {
  $("library-note").textContent = text || "";
  $("library-note").hidden = !text;
}

async function refresh() {
  try {
    items = await store.list();
  } catch (e) {
    items = [];
    note("The library is not available: " + (e.message || e));
  }
  render();
  showSpace();
  queueThumbs();
}
$("search").addEventListener("input", render);

async function addFiles(files) {
  files = [...files].filter((f) => f && f.size > 0);
  if (!files.length) return;
  showPage("library");
  for (const [i, f] of files.entries()) {
    note(`Adding ${f.name}${files.length > 1 ? ` (${i + 1} of ${files.length})` : ""}…`);
    try {
      await store.add(f);
    } catch (e) {
      note(`${f.name} could not be kept: ${e.message || e}`);
      await refresh();
      return;
    }
  }
  note("");
  await refresh();
}

// --- Thumbnails -----------------------------------------------------------
// The viewer draws a model's picture when it shows it; a model added here
// gets one from the viewer in a hidden frame, one at a time (up to 256 MB).

const THUMB_LIMIT = 256 * 1048576;
let thumbQueue = [];
let thumbing = null;
const tried = new Set();
function queueThumbs() {
  for (const it of items) {
    if (!it.thumb && !tried.has(it.id) && it.size <= THUMB_LIMIT && !thumbQueue.includes(it.id) && thumbing !== it.id) thumbQueue.push(it.id);
  }
  nextThumb();
}
function nextThumb() {
  if (thumbing || !thumbQueue.length) return;
  thumbing = thumbQueue.shift();
  tried.add(thumbing);
  const frame = document.createElement("iframe");
  frame.title = "Picture of a model";
  frame.style.cssText = "width:640px;height:360px;border:0";
  frame.src = `view.html?lib=${encodeURIComponent(thumbing)}&thumb=1`;
  const done = () => {
    clearTimeout(timer);
    window.removeEventListener("message", onMessage);
    frame.remove();
    thumbing = null;
    refresh();
  };
  const onMessage = (e) => {
    if (e.source === frame.contentWindow && e.data?.type === "ifcforge-thumb") done();
  };
  const timer = setTimeout(done, 120000);
  window.addEventListener("message", onMessage);
  $("thumbs").append(frame);
}

// iOS and iPadOS map `accept` to known file types: extensions they do not
// know (.ifc, .ifcxml, .ifczip, .exp, .stp) are greyed out and cannot be
// picked. There, accept any file: the format is detected from the content.
const appleTouch = /iPad|iPhone|iPod/.test(navigator.userAgent) ||
  (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
if (appleTouch) for (const id of ["file", "schema"]) $(id).removeAttribute("accept");

$("file").addEventListener("change", (e) => {
  addFiles(e.target.files);
  e.target.value = "";
});
for (const b of document.querySelectorAll("[data-open]")) b.addEventListener("click", () => $("file").click());
async function addSample(button) {
  button.disabled = true;
  try {
    const r = await fetch("demo.ifc");
    if (!r.ok) throw new Error(`the server answered ${r.status}`);
    await addFiles([new File([await r.blob()], "office-building.ifc")]);
  } catch (e) {
    note("The sample could not be downloaded: " + (e.message || e));
  }
  button.disabled = false;
}
for (const b of document.querySelectorAll("[data-sample]")) b.addEventListener("click", () => addSample(b));

// The + button: its choices above it.
function fabMenu(open) {
  $("fab-menu").hidden = !open;
  $("fab").setAttribute("aria-expanded", String(open));
}
$("fab").addEventListener("click", (e) => {
  e.stopPropagation();
  fabMenu($("fab-menu").hidden);
});
$("fab-menu").addEventListener("click", () => fabMenu(false));
document.addEventListener("click", (e) => {
  if (!$("fab-menu").hidden && !$("fab-menu").contains(e.target)) fabMenu(false);
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && !$("fab-menu").hidden) {
    fabMenu(false);
    $("fab").focus();
  }
});

// Files dropped anywhere on the page join the library.
let dragDepth = 0;
const dragging = (e) => [...(e.dataTransfer?.types || [])].includes("Files");
window.addEventListener("dragenter", (e) => {
  if (!dragging(e)) return;
  dragDepth++;
  $("dropping").hidden = false;
});
window.addEventListener("dragleave", (e) => {
  if (!dragging(e)) return;
  dragDepth = Math.max(0, dragDepth - 1);
  if (!dragDepth) $("dropping").hidden = true;
});
window.addEventListener("dragover", (e) => {
  if (dragging(e)) e.preventDefault();
});
window.addEventListener("drop", (e) => {
  if (!dragging(e)) return;
  e.preventDefault();
  dragDepth = 0;
  $("dropping").hidden = true;
  if (!$("task").open) addFiles(e.dataTransfer.files);
});

let removing = null;
function askRemove(it) {
  removing = it;
  $("remove-title").textContent = `Remove ${it.name}?`;
  $("remove-text").textContent = `${it.name} (${human(it.size)}) is deleted from this browser's library. The file on your device, if any, is not touched.`;
  $("remove").returnValue = "";
  $("remove").showModal();
}
$("remove").addEventListener("close", async () => {
  if ($("remove").returnValue !== "go" || !removing) return;
  const it = removing;
  removing = null;
  try {
    await store.remove(it.id);
  } catch (e) {
    note(`${it.name} could not be removed: ${e.message || e}`);
  }
  refresh();
});

// --- Federations ----------------------------------------------------------

$("federate-selected").addEventListener("click", () => {
  if (selected.length >= 2) location.href = viewLink(selected);
});

let picked = [];
function drawPick() {
  const models = items.filter((it) => it.kind !== "federation");
  const list = $("pick-list");
  list.textContent = "";
  for (const it of models) {
    const li = document.createElement("li");
    const label = document.createElement("label");
    const c = document.createElement("input");
    c.type = "checkbox";
    c.className = "check";
    c.checked = picked.includes(it.id);
    c.addEventListener("change", () => {
      picked = c.checked ? [...picked, it.id] : picked.filter((x) => x !== it.id);
      drawPick();
    });
    const name = document.createElement("span");
    name.textContent = it.name;
    const info = document.createElement("small");
    const order = picked.indexOf(it.id);
    info.textContent = order === 0 ? "base" : order > 0 ? `#${order + 1}` : [shortSchema(it.schema), human(it.size)].filter(Boolean).join(" · ");
    label.append(c, name, info);
    li.append(label);
    list.append(li);
  }
  if (!models.length) {
    const li = document.createElement("li");
    li.style.padding = "12px";
    li.textContent = "The library has no models yet: add files first.";
    list.append(li);
  }
  const base = models.find((m) => m.id === picked[0]);
  $("pick-note").textContent = picked.length >= 2 ? `${picked.length} models, ${base.name} the base.` : "Choose at least two.";
  $("pick-go").disabled = picked.length < 2;
}
function newFederation() {
  picked = [...selected];
  drawPick();
  $("pick").returnValue = "";
  $("pick").showModal();
}
for (const b of document.querySelectorAll("#new-federation,[data-new-federation]")) b.addEventListener("click", newFederation);
$("pick").addEventListener("close", () => {
  if ($("pick").returnValue === "go" && picked.length >= 2) location.href = viewLink(picked);
});

// --- Pages ----------------------------------------------------------------

const PAGES = ["library", "federated", "settings"];
function showPage(name) {
  if (!PAGES.includes(name)) name = "library";
  for (const p of PAGES) $(`page-${p}`).hidden = p !== name;
  for (const a of document.querySelectorAll(".nav a[data-page]")) {
    if (a.dataset.page === name) a.setAttribute("aria-current", "page");
    else a.removeAttribute("aria-current");
  }
  $("fab").hidden = name === "settings";
  fabMenu(false);
  const hash = name === "library" ? "" : `#${name}`;
  if (location.hash !== hash) history.replaceState(null, "", hash || location.pathname + location.search);
}
showPage(location.hash.slice(1));
window.addEventListener("hashchange", () => {
  showPage(location.hash.slice(1));
  scrollTo(0, 0);
});

// --- Settings -------------------------------------------------------------

function drawSettings() {
  settings = loadSettings();
  for (const e of document.querySelectorAll("[data-setting]")) {
    const v = settings[e.dataset.setting];
    if (e.type === "checkbox") e.checked = !!v;
    else e.value = v ?? "";
  }
  for (const b of document.querySelectorAll("[data-choice]")) b.setAttribute("aria-pressed", String(settings[b.dataset.choice] === b.value));
  const theme = window.ifcforgeTheme?.get() ?? "system";
  for (const b of document.querySelectorAll("[data-theme-choice]")) b.setAttribute("aria-pressed", String(b.dataset.themeChoice === theme));
  let bg = null;
  try {
    bg = localStorage.getItem(BACKGROUND);
  } catch {}
  $("background-auto").checked = !bg;
  if (bg && /^#[0-9a-f]{6}$/i.test(bg)) $("background").value = bg;
}
for (const e of document.querySelectorAll("[data-setting]")) {
  e.addEventListener("change", () => {
    const key = e.dataset.setting;
    let v;
    if (e.type === "checkbox") v = e.checked;
    else if (e.type === "number") v = e.value.trim() === "" ? null : Math.max(0, parseInt(e.value, 10) || 0);
    else v = e.value;
    settings = saveSettings({ [key]: v });
  });
}
for (const b of document.querySelectorAll("[data-choice]")) {
  b.addEventListener("click", () => {
    settings = saveSettings({ [b.dataset.choice]: b.value });
    drawSettings();
  });
}
for (const b of document.querySelectorAll("[data-theme-choice]")) {
  b.addEventListener("click", () => window.ifcforgeTheme?.set(b.dataset.themeChoice));
}
window.addEventListener("ifcforge-theme", drawSettings);
function saveBackground(value) {
  try {
    if (value) localStorage.setItem(BACKGROUND, value);
    else localStorage.removeItem(BACKGROUND);
  } catch {}
}
$("background").addEventListener("input", () => {
  $("background-auto").checked = false;
  saveBackground($("background").value);
});
$("background-auto").addEventListener("change", () => saveBackground($("background-auto").checked ? null : $("background").value));

async function showSpace() {
  const total = items.reduce((n, it) => n + (it.size || 0), 0);
  const est = await store.space();
  $("room").textContent = est?.quota ? `${human(total)} / ${human(est.quota)}` : human(total);
  const parts = [`${items.length} ${items.length === 1 ? "file" : "files"}, ${human(total)}, kept in this browser only.`];
  if (est?.quota) parts.push(`This site may use up to ${human(est.quota)} of storage here.`);
  $("storage").textContent = parts.join(" ");
}

drawSettings();
refresh();
