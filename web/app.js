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
  $("task-title").textContent = kind === "check" ? `Check ${it.name}` : `Save ${it.name} as`;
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
    await store.add(new File([o.file], o.name), extra);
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
const ICON_REMOVE = '<svg viewBox="0 0 20 20" fill="currentColor" aria-hidden="true"><path d="M8.5 4h3a1.5 1.5 0 0 0-3 0Zm-1 0a2.5 2.5 0 0 1 5 0h5a.5.5 0 0 1 0 1h-1.05l-1.2 10.34A3 3 0 0 1 12.27 18H7.73a3 3 0 0 1-2.98-2.66L3.55 5H2.5a.5.5 0 0 1 0-1h5ZM5.74 15.23A2 2 0 0 0 7.73 17h4.54a2 2 0 0 0 1.99-1.77L15.44 5H4.56l1.18 10.23ZM8.5 7.5c.28 0 .5.22.5.5v6a.5.5 0 0 1-1 0V8c0-.28.22-.5.5-.5ZM12 8a.5.5 0 0 0-1 0v6a.5.5 0 0 0 1 0V8Z"/></svg>';

const dateText = (t) => new Date(t).toLocaleDateString("en-GB", { year: "numeric", month: "short", day: "numeric" });
const viewLink = (ids) => `view.html?lib=${ids.map(encodeURIComponent).join(",")}`;

function rowFor(it, selectable) {
  const row = document.createElement("div");
  row.className = "row" + (selected.includes(it.id) ? " selected" : "");
  const box = document.createElement("span");
  if (selectable) {
    const c = document.createElement("input");
    c.type = "checkbox";
    c.className = "check";
    c.checked = selected.includes(it.id);
    c.setAttribute("aria-label", `Select ${it.name}`);
    c.addEventListener("change", () => {
      selected = c.checked ? [...selected, it.id] : selected.filter((x) => x !== it.id);
      render();
    });
    box.append(c);
  } else {
    box.innerHTML = '<svg viewBox="0 0 20 20" fill="currentColor" aria-hidden="true" style="width:20px;height:20px;color:var(--mute)"><path d="M10.5 2.13a1 1 0 0 0-1 0L3.5 5.6a1 1 0 0 0-.5.87v7.06a1 1 0 0 0 .5.87l6 3.47a1 1 0 0 0 1 0l6-3.47a1 1 0 0 0 .5-.87V6.47a1 1 0 0 0-.5-.87l-6-3.47ZM4 6.47 10 3l6 3.47L10 9.93 4 6.47Zm-0 1.15 5.5 3.18v6.05L4 13.53V7.62Zm6.5 9.23V10.8L16 7.62v5.91l-5.5 3.32Z"/></svg>';
  }
  const main = document.createElement("div");
  main.style.minWidth = "0";
  const name = document.createElement("div");
  name.className = "name";
  name.textContent = it.name;
  name.title = it.name;
  const meta = document.createElement("div");
  meta.className = "meta";
  const badge = document.createElement("span");
  badge.className = "badge brand";
  badge.textContent = it.format || "IFC";
  meta.append(badge);
  const add = (text) => {
    if (!text) return;
    const s = document.createElement("span");
    s.textContent = text;
    meta.append(s);
  };
  add(it.schema);
  add(human(it.size));
  add(`added ${dateText(it.added)}`);
  if (it.kind === "federation" && it.sources?.length) add(`from ${it.sources.join(", ")}`);
  if (it.from && it.kind !== "federation") add(`saved from ${it.from}`);
  if (it.checked) {
    const words = { valid: "valid", invalid: "invalid", read_only: "read, not validated", unreadable: "unreadable" };
    const b = document.createElement("span");
    b.className = "badge";
    b.style.color = it.checked.outcome === "valid" ? "var(--ok)" : it.checked.outcome === "read_only" ? "var(--warn)" : "var(--bad)";
    b.textContent = `checked: ${words[it.checked.outcome] || it.checked.outcome}`;
    b.title = `${it.checked.summary} (${dateText(it.checked.at)})`;
    meta.append(b);
  }
  main.append(name, meta);
  const acts = document.createElement("div");
  acts.className = "row-actions";
  const view = document.createElement("button");
  view.className = "primary";
  view.textContent = "View";
  view.addEventListener("click", () => (location.href = viewLink([it.id])));
  const check = document.createElement("button");
  check.textContent = "Check";
  check.title = "Check against the schema and the buildingSMART rules, with the report";
  check.addEventListener("click", () => openTask("check", it));
  const conv = document.createElement("button");
  conv.textContent = "Save as…";
  conv.title = "Save in another format or IFC version";
  conv.addEventListener("click", () => openTask("convert", it));
  const del = document.createElement("button");
  del.className = "icon-btn";
  del.innerHTML = ICON_REMOVE;
  del.title = `Remove ${it.name} from the library`;
  del.setAttribute("aria-label", del.title);
  del.addEventListener("click", () => askRemove(it));
  acts.append(view, check, conv, del);
  row.append(box, main, acts);
  return row;
}

function render() {
  const q = $("search").value.trim().toLowerCase();
  const match = (it) => !q || it.name.toLowerCase().includes(q) || (it.schema || "").toLowerCase().includes(q) || (it.sources || []).some((s) => s.toLowerCase().includes(q));
  const models = items.filter((it) => it.kind !== "federation");
  const feds = items.filter((it) => it.kind === "federation");
  selected = selected.filter((id) => models.some((m) => m.id === id));
  for (const [list, empty, count, all, selectable, word] of [
    ["library-list", "library-empty", "library-count", models, true, "model"],
    ["federated-list", "federated-empty", "federated-count", feds, false, "federated model"],
  ]) {
    const shown = all.filter(match);
    const box = $(list);
    box.textContent = "";
    for (const it of shown) box.append(rowFor(it, selectable));
    box.hidden = shown.length === 0;
    $(empty).hidden = all.length > 0;
    const plural = (n) => `${n} ${word}${n === 1 ? "" : "s"}`;
    $(count).textContent = all.length === 0 ? "" : q ? `${shown.length} of ${plural(all.length)}` : plural(all.length);
    if (all.length && !shown.length) {
      box.hidden = false;
      const none = document.createElement("div");
      none.className = "row";
      none.style.gridTemplateColumns = "1fr";
      none.textContent = `Nothing matches “${$("search").value.trim()}”.`;
      box.append(none);
    }
  }
  $("n-library").textContent = models.length ? String(models.length) : "";
  $("n-federated").textContent = feds.length ? String(feds.length) : "";
  const fed = $("federate-selected");
  fed.hidden = models.length < 2;
  fed.disabled = selected.length < 2;
  fed.textContent = selected.length >= 2 ? `Federate ${selected.length} selected` : "Federate selected";
}

async function refresh() {
  try {
    items = await store.list();
  } catch (e) {
    items = [];
    $("library-count").textContent = "The library is not available: " + (e.message || e);
  }
  render();
  showSpace();
}
$("search").addEventListener("input", render);

async function addFiles(files) {
  files = [...files].filter((f) => f && f.size > 0);
  if (!files.length) return;
  showTab("library");
  for (const [i, f] of files.entries()) {
    $("library-count").textContent = `Adding ${f.name}${files.length > 1 ? ` (${i + 1} of ${files.length})` : ""}…`;
    try {
      await store.add(f);
    } catch (e) {
      $("library-count").textContent = `${f.name} could not be kept: ${e.message || e}`;
      await refresh();
      return;
    }
  }
  await refresh();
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
$("open").addEventListener("click", () => $("file").click());
for (const b of document.querySelectorAll("[data-open]")) b.addEventListener("click", () => $("file").click());
$("sample").addEventListener("click", async () => {
  $("sample").disabled = true;
  try {
    const r = await fetch("demo.ifc");
    if (!r.ok) throw new Error(`the server answered ${r.status}`);
    await addFiles([new File([await r.blob()], "office-building.ifc")]);
  } catch (e) {
    $("library-count").textContent = "The sample could not be downloaded: " + (e.message || e);
  }
  $("sample").disabled = false;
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
    $("library-count").textContent = `${it.name} could not be removed: ${e.message || e}`;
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
    info.textContent = order === 0 ? "base" : order > 0 ? `#${order + 1}` : [it.schema, human(it.size)].filter(Boolean).join(" · ");
    label.append(c, name, info);
    li.append(label);
    list.append(li);
  }
  if (!models.length) {
    const li = document.createElement("li");
    li.style.padding = "12px";
    li.textContent = "The library has no models yet: open files first.";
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
$("new-federation").addEventListener("click", newFederation);
for (const b of document.querySelectorAll("[data-new-federation]")) b.addEventListener("click", newFederation);
$("pick").addEventListener("close", () => {
  if ($("pick").returnValue === "go" && picked.length >= 2) location.href = viewLink(picked);
});

// --- Tabs -----------------------------------------------------------------

const TABS = ["library", "federated", "settings"];
function showTab(name, focus = false) {
  if (!TABS.includes(name)) name = "library";
  for (const t of TABS) {
    const on = t === name;
    $(`tab-${t}`).setAttribute("aria-selected", String(on));
    $(`tab-${t}`).tabIndex = on ? 0 : -1;
    $(`panel-${t}`).hidden = !on;
  }
  if (focus) $(`tab-${name}`).focus();
  const hash = name === "library" ? "" : `#${name}`;
  if (location.hash !== hash) history.replaceState(null, "", hash || location.pathname + location.search);
}
for (const t of TABS) {
  $(`tab-${t}`).addEventListener("click", () => showTab(t));
  $(`tab-${t}`).addEventListener("keydown", (e) => {
    const i = TABS.indexOf(t);
    if (e.key === "ArrowRight") showTab(TABS[(i + 1) % TABS.length], true);
    else if (e.key === "ArrowLeft") showTab(TABS[(i + TABS.length - 1) % TABS.length], true);
    else return;
    e.preventDefault();
  });
}
showTab(location.hash.slice(1));
window.addEventListener("hashchange", () => showTab(location.hash.slice(1)));

// --- Settings -------------------------------------------------------------

function drawSettings() {
  settings = loadSettings();
  for (const el of document.querySelectorAll("[data-setting]")) {
    const v = settings[el.dataset.setting];
    if (el.type === "checkbox") el.checked = !!v;
    else el.value = v ?? "";
  }
  const theme = window.ifcforgeTheme?.get() ?? "system";
  for (const r of document.querySelectorAll('input[name="theme"]')) r.checked = r.value === theme;
  let bg = null;
  try {
    bg = localStorage.getItem(BACKGROUND);
  } catch {}
  $("background-auto").checked = !bg;
  if (bg && /^#[0-9a-f]{6}$/i.test(bg)) $("background").value = bg;
}
for (const el of document.querySelectorAll("[data-setting]")) {
  el.addEventListener("change", () => {
    const key = el.dataset.setting;
    let v;
    if (el.type === "checkbox") v = el.checked;
    else if (el.type === "number") v = el.value.trim() === "" ? null : Math.max(0, parseInt(el.value, 10) || 0);
    else v = el.value;
    settings = saveSettings({ [key]: v });
  });
}
for (const r of document.querySelectorAll('input[name="theme"]')) {
  r.addEventListener("change", () => window.ifcforgeTheme?.set(r.value));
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
  const parts = [`${items.length} ${items.length === 1 ? "file" : "files"}, ${human(total)}, kept in this browser only.`];
  if (est?.quota) parts.push(`This site may use up to ${human(est.quota)} of storage here.`);
  $("storage").textContent = parts.join(" ");
}

drawSettings();
refresh();
