// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// The page: picks the file and the options, starts the worker, shows the
// progress of every step and the report. Nothing is ever static while a
// check runs: each step shows a bar with percentage, amounts, speed and
// time left when its total is known, an animated bar when it is not, and
// always its elapsed time and what it is doing; the clocks tick on their
// own, even while the engine is busy inside a step.

const $ = (id) => document.getElementById(id);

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

// What the page does: "check" or "convert".
let mode = "check";
function setMode(m) {
  mode = m;
  for (const [id, on] of [["mode-check", m === "check"], ["mode-convert", m === "convert"]]) {
    $(id).setAttribute("aria-selected", String(on));
    $(id).classList.toggle("on", on);
  }
  $("opt-check").hidden = m !== "check";
  $("opt-convert").hidden = m !== "convert";
  $("run").textContent = m === "check" ? "Check the file" : "Convert the file";
}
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
formatChanged();

$("mode-check").addEventListener("click", () => setMode("check"));
$("mode-convert").addEventListener("click", () => setMode("convert"));
if (location.hash === "#convert") setMode("convert");

let file = null;
let worker = null;
let result = null;
let rows = new Map();
let active = []; // keys of the steps in progress, innermost last
let started = 0;
let ticker = null;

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

function pick(f) {
  file = f;
  $("drop-text").textContent = f ? `${f.name} (${human(f.size)})` : idleText;
  $("run").disabled = !f;
}

// iOS and iPadOS map `accept` to known file types: extensions they do not
// know (.ifc, .ifcxml, .ifczip, .exp, .stp) are greyed out and cannot be
// picked. There, accept any file: the format is detected from the content.
const appleTouch = /iPad|iPhone|iPod/.test(navigator.userAgent) ||
  (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
if (appleTouch) for (const id of ["file", "schema"]) $(id).removeAttribute("accept");
const touch = window.matchMedia("(pointer: coarse)").matches;
const idleText = touch
  ? "Tap to choose a file (.ifc, .ifcXML, .ifcZIP, .stp, .ifcx)"
  : "Drop a file here, or choose one (.ifc, .ifcXML, .ifcZIP, .stp, .ifcx)";
$("drop-text").textContent = idleText;

$("file").addEventListener("change", (e) => pick(e.target.files[0] || null));
const drop = $("drop");
drop.addEventListener("dragover", (e) => { e.preventDefault(); drop.classList.add("over"); });
drop.addEventListener("dragleave", () => drop.classList.remove("over"));
drop.addEventListener("drop", (e) => {
  e.preventDefault();
  drop.classList.remove("over");
  if (e.dataTransfer.files.length) pick(e.dataTransfer.files[0]);
});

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

$("run").addEventListener("click", () => {
  if (!file) return;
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
  const mem = $("memory").value.trim();
  const options = {
    strict: $("strict").checked,
    rules: $("rules").checked,
    buildingsmart: $("bsrules").checked,
    geometry: $("geometry").checked,
    memory_mib: mem === "" ? null : Math.max(0, parseInt(mem, 10) || 0),
  };
  started = performance.now();
  ticker = setInterval(tick, 100);
  tick();
  worker.onmessage = (e) => {
    const m = e.data;
    if (m.type === "step") step(m.key, m.done, m.total, m.detail || "");
    else if (m.type === "note") {
      const row = active.length ? rows.get(active[active.length - 1]) : null;
      if (row) { row.detailText = m.text; draw(row); }
    } else if (m.type === "converted") {
      stopTicker(true);
      converted(m);
      $("result").hidden = false;
      const total = (performance.now() - started) / 1000;
      $("overall").textContent = `done in ${secs(total)}`;
      $("status").textContent = `Done in ${secs(total)}${m.spill ? "" : " (no browser storage for spilling)"}.`;
      $("run").disabled = false;
    } else if (m.type === "done") {
      stopTicker(true);
      result = m;
      $("save-output").hidden = true;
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
      const total = (performance.now() - started) / 1000;
      $("overall").textContent = `done in ${secs(total)}`;
      $("status").textContent = `Done in ${secs(total)}${m.spill ? "" : " (no browser storage for spilling)"}.`;
      $("run").disabled = false;
      $("version").textContent = r.tool.version;
    } else if (m.type === "error") {
      stopTicker(false);
      $("overall").textContent = "stopped";
      $("status").textContent = "Error: " + m.message;
      $("run").disabled = false;
    }
  };
  worker.onerror = (e) => {
    stopTicker(false);
    $("status").textContent = "Error: " + (e.message || "the worker stopped");
    $("run").disabled = false;
  };
  if (mode === "convert") {
    options.format = $("format").value;
    options.target = $("target").value || null;
    options.validate = $("validate").checked;
    worker.postMessage({ file, options });
  } else {
    worker.postMessage({ file, options, userSchema: $("schema").files[0] || null });
  }
});

// The example viewer: shows the model at the address typed in the form, or
// given as ?model= in the page's link, and puts it in the link for sharing.
{
  const viewer = $("example");
  const form = $("example-form");
  const field = $("example-address");
  const absolute = (address) => {
    try {
      return new URL(address, document.baseURI).href;
    } catch {
      return address;
    }
  };
  const show = (address) => {
    field.value = absolute(address);
    // Set again even when unchanged, so that Load downloads the file anew.
    if (viewer.getAttribute("src") === address) viewer.removeAttribute("src");
    viewer.setAttribute("src", address);
  };
  const given = new URLSearchParams(location.search).get("model");
  if (given) show(given);
  else field.value = absolute(viewer.getAttribute("src"));
  const load = (address) => {
    const link = new URL(location.href);
    link.searchParams.set("model", address);
    history.replaceState(null, "", link);
    viewer.removeAttribute("name");
    show(address);
  };
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const address = field.value.trim();
    if (address) load(address);
  });
  // The suggested models load here, without reloading the page.
  for (const link of form.querySelectorAll("a.try")) {
    link.addEventListener("click", (event) => {
      event.preventDefault();
      load(new URL(link.href).searchParams.get("model"));
    });
  }
}
