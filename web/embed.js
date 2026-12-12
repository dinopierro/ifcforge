// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// The ifcforge viewer as an element of any web page:
//
//   <script src="https://dinopierro.github.io/ifcforge/embed.js"></script>
//   <ifc-viewer src="models/house.ifc" background="#ffffff" style="height: 480px"></ifc-viewer>
//
// The element shows the viewer (view.html, next to this script) in an
// iframe. The page that holds the element downloads the file, with its
// own address and cookies, so a file of the same site needs nothing more;
// a file of another site must allow it (CORS). The file then goes to the
// viewer, which reads it in the browser with WebAssembly: it is sent to
// no server.
//
// Attributes:
//   src          the IFC file (STEP, ifcXML, ifcZIP or IFCX), relative to the page
//   name         the name to show (default: the last part of src)
//   background   any CSS colour: the snippet always decides it, whatever
//                the theme of the visitor's system (default: white)
//   coordinates  "map" (default, when georeferenced) or "project"
//   details      present: the details panel open at the start
//   renderer     "webgpu" or "webgl2" (default: WebGPU where available)
//   viewer       the viewer's address (default: view.html next to this script)
// While the file downloads and is read, a card in the middle of the viewer
// shows the progress, and what went wrong if it could not be shown.
// Methods: open(fileOrBlob, name) shows a file the page already has.
// Events: "ifc-loaded" ({detail: {name, schema, instances}}), "ifc-error"
// ({detail: {message}}).

(() => {
  if (customElements.get("ifc-viewer")) return;
  const script = document.currentScript;
  const base = new URL(".", script ? script.src : location.href);

  const style = `
:host { display: block; position: relative; height: 480px; min-height: 160px; overflow: hidden;
  border: 1px solid rgba(128, 128, 128, 0.35); border-radius: 6px; background: #fafaf9; }
iframe { position: absolute; inset: 0; width: 100%; height: 100%; border: 0; }
.note { position: absolute; left: 12px; bottom: 12px; right: 12px; max-width: 32rem; padding: 6px 10px;
  border-radius: 4px; font: 13px/1.4 system-ui, sans-serif; color: #1c1c1a; background: rgba(255, 255, 255, 0.92);
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.2); }
.note[hidden] { display: none; }
.note.error { color: #8a1c12; }
`;

  class IfcViewer extends HTMLElement {
    static get observedAttributes() {
      return ["src", "background", "coordinates", "details", "renderer", "viewer"];
    }

    constructor() {
      super();
      const root = this.attachShadow({ mode: "open" });
      root.innerHTML = `<style>${style}</style><iframe title="3D view of an IFC model" allow="fullscreen"></iframe><div class="note" role="status" hidden></div>`;
      this.frame = root.querySelector("iframe");
      this.note = root.querySelector(".note");
      this.ready = false;
      this.pending = null;
      this.download = null;
      this.onMessage = (e) => this.message(e);
    }

    connectedCallback() {
      window.addEventListener("message", this.onMessage);
      if (!this.frame.src) this.load();
      if (this.getAttribute("src") && !this.pending && !this.download) this.fetchSrc();
    }

    disconnectedCallback() {
      window.removeEventListener("message", this.onMessage);
      this.download?.abort();
      this.download = null;
    }

    attributeChangedCallback(name, before, after) {
      if (before === after || !this.isConnected) return;
      if (name === "src") {
        if (after) this.fetchSrc();
      } else if (name === "background" && this.ready) {
        this.post({ type: "ifcforge-background", color: this.background() });
        this.style.background = this.background();
      } else if (name !== "background") {
        this.load();
        if (this.getAttribute("src")) this.fetchSrc();
      }
    }

    /** The scene's background: the attribute, else white. */
    background() {
      return this.getAttribute("background") || "#ffffff";
    }

    /** The viewer page, with the options as parameters. */
    load() {
      const url = new URL(this.getAttribute("viewer") || "view.html", base);
      url.searchParams.set("embed", "1");
      url.searchParams.set("background", this.background());
      for (const name of ["coordinates", "renderer"]) {
        const value = this.getAttribute(name);
        if (value) url.searchParams.set(name, value);
      }
      if (this.hasAttribute("details")) url.searchParams.set("details", "1");
      if (this.getAttribute("src")) url.searchParams.set("wait", "1");
      this.viewerOrigin = url.origin;
      this.style.background = this.background();
      this.ready = false;
      this.frame.src = url.href;
    }

    message(e) {
      if (e.source !== this.frame.contentWindow || e.origin !== this.viewerOrigin) return;
      const m = e.data || {};
      if (m.type === "ifcforge-ready") {
        this.ready = true;
        if (this.pending) this.post(this.pending);
        this.pending = null;
        // A download that failed before the viewer was ready.
        if (this.failure) {
          this.show("");
          this.post({ type: "ifcforge-failed", message: this.failure });
          this.failure = null;
        }
      } else if (m.type === "ifcforge-loaded") {
        this.dispatchEvent(new CustomEvent("ifc-loaded", { detail: { name: m.name, schema: m.schema, instances: m.instances } }));
      } else if (m.type === "ifcforge-error") {
        this.dispatchEvent(new CustomEvent("ifc-error", { detail: { message: m.message } }));
      }
    }

    post(m) {
      this.frame.contentWindow.postMessage(m, this.viewerOrigin);
    }

    /** Download progress: in the viewer's loading card once it is ready. */
    progress(name, done, total) {
      if (this.ready) {
        this.show("");
        this.post({ type: "ifcforge-progress", name, done, total });
      } else {
        const mib = (n) => (n / 1048576).toFixed(1);
        this.show(total > 0 ? `Downloading ${name}: ${Math.floor((100 * done) / total)}% of ${mib(total)} MiB` : `Downloading ${name}: ${mib(done)} MiB`);
      }
    }

    show(text, error = false) {
      this.note.textContent = text || "";
      this.note.hidden = !text;
      this.note.classList.toggle("error", error);
    }

    /** Shows a file (a File or a Blob) that the page already has. */
    open(file, name) {
      const named = file instanceof File && !name ? file : new File([file], name || file.name || "model.ifc");
      this.download?.abort();
      this.download = null;
      this.failure = null;
      this.show("");
      const m = { type: "ifcforge-open", file: named };
      if (this.ready) this.post(m);
      else this.pending = m;
    }

    /** Downloads `src` with progress, then shows it. */
    async fetchSrc() {
      this.failure = null;
      this.download?.abort();
      const controller = new AbortController();
      this.download = controller;
      let url;
      try {
        url = new URL(this.getAttribute("src"), document.baseURI);
      } catch (e) {
        return this.fail(`${this.getAttribute("src")} is not an address`);
      }
      const name = this.getAttribute("name") || decodeURIComponent(url.pathname.split("/").pop() || "") || "model.ifc";
      this.progress(name, 0, 0);
      try {
        const response = await fetch(url, { signal: controller.signal, credentials: "same-origin" });
        if (!response.ok) throw new Error(`the server answered ${response.status} ${response.statusText}`.trim());
        // A compressed transfer announces the compressed size (and its
        // encoding is hidden from another site): the size is then unknown.
        const encoded = (response.headers.get("content-encoding") || "identity") !== "identity";
        let total = encoded ? 0 : Number(response.headers.get("content-length")) || 0;
        const parts = [];
        let done = 0;
        if (response.body) {
          const reader = response.body.getReader();
          for (;;) {
            const { done: end, value } = await reader.read();
            if (end) break;
            parts.push(value);
            done += value.length;
            if (done > total) total = 0;
            this.progress(name, done, total);
          }
        } else {
          parts.push(await response.arrayBuffer());
        }
        if (this.download !== controller) return;
        this.download = null;
        this.open(new File(parts, name));
      } catch (e) {
        if (controller.signal.aborted) return;
        this.download = null;
        const crossSite = url.origin !== location.origin;
        this.fail(`${name} could not be downloaded: ${e && e.message ? e.message : e}${crossSite ? `. A file of another site is shown only when that site allows it (CORS: Access-Control-Allow-Origin).` : ""}`);
      }
    }

    fail(message) {
      if (this.ready) {
        this.show("");
        this.post({ type: "ifcforge-failed", message });
      } else {
        // Shown here now, and in the viewer's card once it is ready.
        this.failure = message;
        this.show(message, true);
      }
      this.dispatchEvent(new CustomEvent("ifc-error", { detail: { message } }));
    }
  }

  customElements.define("ifc-viewer", IfcViewer);
})();
