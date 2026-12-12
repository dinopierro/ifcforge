// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// The WebGL2 renderer of the viewer, for browsers without WebGPU. It has
// the interface of render-gpu.js: batches of triangles and of lines go to
// the GPU and are not kept here; a per-product state texture hides and
// highlights; an offscreen pass turns a pixel into a product and a point.

const ROW = 4096; // slots per row of the state texture
const HIDDEN = 0, SELECTED = 2;

const VERTEX = `#version 300 es
in vec3 position;
in vec4 color;
in uint slot;
in vec2 uv;
uniform mat4 viewProjection;
uniform highp usampler2D state;
uniform vec3 eye;
out vec3 world;
// From the eye, per vertex: precise near the eye, where the shading needs it.
out vec3 rel;
out vec4 tint;
out vec2 st;
out float plain;
flat out uint id;
void main() {
  uint s = texelFetch(state, ivec2(int(slot % ${ROW}u), int(slot / ${ROW}u)), 0).r;
  world = position;
  rel = position - eye;
  id = slot;
  st = uv;
  plain = s == ${SELECTED}u ? 1.0 : 0.0;
  tint = s == ${SELECTED}u ? vec4(0.15, 0.55, 1.0, max(color.a, 0.85)) : color;
  gl_Position = s == ${HIDDEN}u ? vec4(2.0, 2.0, 2.0, 1.0) : viewProjection * vec4(position, 1.0);
}`;

const SHADE = `#version 300 es
precision highp float;
in vec3 rel;
in vec4 tint;
in vec2 st;
in float plain;
flat in uint id;
uniform sampler2D image;
uniform bool textured;
uniform bool flat_;
out vec4 outColor;
void main() {
  if (flat_) { outColor = tint; return; }
  // Images are uploaded top row first; IFC texture coordinates have t up.
  vec4 base = textured && plain < 0.5 ? tint * texture(image, vec2(st.x, 1.0 - st.y)) : tint;
  vec3 n = normalize(cross(dFdx(rel), dFdy(rel)));
  if (dot(n, -rel) < 0.0) n = -n;
  vec3 light = normalize(vec3(0.35, 0.25, 0.9));
  float diffuse = max(dot(n, light), 0.0);
  float rim = max(dot(n, normalize(-rel)), 0.0);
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

/// The projection by column, OpenGL clip space (z from -1 to 1).
function projection(f) {
  const t = 1 / Math.tan(f.fov / 2);
  const { near, far, aspect } = f;
  return [t / aspect, 0, 0, 0, 0, t, 0, 0, 0, 0, (far + near) / (near - far), -1, 0, 0, (2 * far * near) / (near - far), 0];
}

function multiply(a, b) {
  const m = new Array(16).fill(0);
  for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) for (let k = 0; k < 4; k++) m[c * 4 + r] += a[k * 4 + r] * b[c * 4 + k];
  return m;
}

/// A WebGL2 renderer on the canvas, or null when the browser has none.
export function createGlRenderer(canvas) {
  const gl = canvas.getContext("webgl2", { antialias: true, preserveDrawingBuffer: false });
  if (!gl) return null;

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
    return { p, viewProjection: u("viewProjection"), state: u("state"), eye: u("eye"), image: u("image"), textured: u("textured"), flat: u("flat_") };
  }

  const floatTargets = !!gl.getExtension("EXT_color_buffer_float");
  const shade = program(VERTEX, SHADE);
  const pick = program(VERTEX, PICK(floatTargets));

  /// Batches on the GPU: vertex array, index count, kind, texture.
  let batches = [];
  /// Textures by IfcSurfaceTexture: a white pixel until the image arrives.
  const textures = new Map();
  let stateTexture = null;
  let stateRows = 0;
  let pickTarget = null;

  function textureEntry(id) {
    let t = textures.get(id);
    if (!t) {
      const tex = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, tex);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array([255, 255, 255, 255]));
      t = { tex, repeat: [true, true] };
      textures.set(id, t);
      wrap(t);
    }
    return t;
  }

  function wrap(t) {
    gl.bindTexture(gl.TEXTURE_2D, t.tex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, t.repeat[0] ? gl.REPEAT : gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, t.repeat[1] ? gl.REPEAT : gl.CLAMP_TO_EDGE);
  }

  function upload(msg, lines) {
    const vao = gl.createVertexArray();
    gl.bindVertexArray(vao);
    const buffer = (target, data) => {
      const b = gl.createBuffer();
      gl.bindBuffer(target, b);
      gl.bufferData(target, data, gl.STATIC_DRAW);
      return b;
    };
    const buffers = [buffer(gl.ARRAY_BUFFER, msg.positions)];
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);
    buffers.push(buffer(gl.ARRAY_BUFFER, msg.colors));
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 4, gl.UNSIGNED_BYTE, true, 0, 0);
    buffers.push(buffer(gl.ARRAY_BUFFER, msg.slots));
    gl.enableVertexAttribArray(2);
    gl.vertexAttribIPointer(2, 1, gl.UNSIGNED_INT, 0, 0);
    if (msg.uv) {
      buffers.push(buffer(gl.ARRAY_BUFFER, msg.uv));
      gl.enableVertexAttribArray(3);
      gl.vertexAttribPointer(3, 2, gl.FLOAT, false, 0, 0);
    }
    buffers.push(buffer(gl.ELEMENT_ARRAY_BUFFER, msg.indices));
    gl.bindVertexArray(null);
    batches.push({ vao, count: msg.indices.length, lines, transparent: !!msg.transparent, texture: msg.uv ? msg.texture : null, buffers });
  }

  function drawWith(prog, viewProjection, eye, picking) {
    gl.useProgram(prog.p);
    gl.uniformMatrix4fv(prog.viewProjection, false, viewProjection);
    if (prog.eye) gl.uniform3fv(prog.eye, eye);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, stateTexture);
    gl.uniform1i(prog.state, 0);
    // Two samplers of different kinds never share a unit.
    if (prog.image) gl.uniform1i(prog.image, 1);
    // Faces are pushed back a little, so lines drawn on them stay in front.
    gl.enable(gl.POLYGON_OFFSET_FILL);
    gl.polygonOffset(1, 1);
    for (const pass of picking ? ["solid"] : ["solid", "lines", "clear"]) {
      if (pass === "clear") {
        gl.enable(gl.BLEND);
        gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
        gl.depthMask(false);
      }
      if (prog.flat) gl.uniform1i(prog.flat, pass === "lines" ? 1 : 0);
      for (const b of batches) {
        if (picking ? b.lines : (pass === "lines") !== b.lines || (!b.lines && b.transparent !== (pass === "clear"))) continue;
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
        gl.drawElements(b.lines ? gl.LINES : gl.TRIANGLES, b.count, gl.UNSIGNED_INT, 0);
      }
      gl.disable(gl.BLEND);
      gl.depthMask(true);
    }
    gl.disable(gl.POLYGON_OFFSET_FILL);
    gl.bindVertexArray(null);
  }

  return {
    name: "WebGL2",
    addBatch(msg) {
      upload(msg, false);
    },
    addLines(msg) {
      upload(msg, true);
    },
    async setImage(id, image) {
      const t = textureEntry(id);
      gl.bindTexture(gl.TEXTURE_2D, t.tex);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, image);
      gl.generateMipmap(gl.TEXTURE_2D);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
    },
    setRepeat(id, repeat) {
      const t = textureEntry(id);
      t.repeat = repeat;
      wrap(t);
    },
    setStates(states) {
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
    },
    clear() {
      for (const b of batches) {
        gl.deleteVertexArray(b.vao);
        for (const buf of b.buffers) gl.deleteBuffer(buf);
      }
      batches = [];
      for (const t of textures.values()) gl.deleteTexture(t.tex);
      textures.clear();
    },
    get batches() {
      return batches.length;
    },
    draw(f) {
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      gl.viewport(0, 0, canvas.width, canvas.height);
      gl.clearColor(f.background[0], f.background[1], f.background[2], 1);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
      if (!stateTexture) return;
      gl.enable(gl.DEPTH_TEST);
      gl.disable(gl.CULL_FACE);
      drawWith(shade, multiply(projection(f), f.view), f.eye, false);
    },
    /// The product and point at a pixel (x right, y down, in canvas pixels),
    /// else at the nearest pixel within `radius` that shows one.
    async pick(f, x, y, radius = 0) {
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
        const list = [tex(gl.R32UI)];
        gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, list[0], 0);
        if (floatTargets) {
          list.push(tex(gl.RGBA32F));
          gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT1, gl.TEXTURE_2D, list[1], 0);
          gl.drawBuffers([gl.COLOR_ATTACHMENT0, gl.COLOR_ATTACHMENT1]);
        }
        const depth = gl.createRenderbuffer();
        gl.bindRenderbuffer(gl.RENDERBUFFER, depth);
        gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT24, w, h);
        gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, depth);
        pickTarget = { fb, textures: list, depth, w, h };
      }
      gl.bindFramebuffer(gl.FRAMEBUFFER, pickTarget.fb);
      gl.viewport(0, 0, w, h);
      gl.clearBufferuiv(gl.COLOR, 0, new Uint32Array([0, 0, 0, 0]));
      if (floatTargets) gl.clearBufferfv(gl.COLOR, 1, new Float32Array([0, 0, 0, 0]));
      gl.clear(gl.DEPTH_BUFFER_BIT);
      gl.enable(gl.DEPTH_TEST);
      drawWith(pick, multiply(projection(f), f.view), f.eye, true);
      // The pixel asked, or within `radius` the nearest one showing a
      // product.
      const r = Math.max(0, Math.floor(radius));
      const cx = Math.min(w - 1, Math.max(0, Math.floor(x)));
      const cy = h - 1 - Math.min(h - 1, Math.max(0, Math.floor(y)));
      const x0 = Math.max(0, cx - r), y0 = Math.max(0, cy - r);
      const rw = Math.min(w, cx + r + 1) - x0, rh = Math.min(h, cy + r + 1) - y0;
      gl.readBuffer(gl.COLOR_ATTACHMENT0);
      const ids = new Uint32Array(rw * rh * 4);
      gl.readPixels(x0, y0, rw, rh, gl.RGBA_INTEGER, gl.UNSIGNED_INT, ids);
      let best = -1, bestD = Infinity;
      for (let j = 0; j < rh; j++) {
        for (let i = 0; i < rw; i++) {
          const k = j * rw + i;
          if (ids[k * 4] === 0) continue;
          const d = (x0 + i - cx) ** 2 + (y0 + j - cy) ** 2;
          if (d < bestD && d <= r * r) { bestD = d; best = k; }
        }
      }
      let point = null;
      if (floatTargets && best >= 0) {
        gl.readBuffer(gl.COLOR_ATTACHMENT1);
        const p = new Float32Array(4);
        gl.readPixels(x0 + (best % rw), y0 + Math.floor(best / rw), 1, 1, gl.RGBA, gl.FLOAT, p);
        if (p[3] > 0) point = [p[0], p[1], p[2]];
      }
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      return best >= 0 ? { slot: ids[best * 4] - 1, point, exact: bestD === 0 } : null;
    },
  };
}
