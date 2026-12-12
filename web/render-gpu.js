// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// The WebGPU renderer of the viewer, written for ifcforge with no other
// library. Batches of triangles and of lines go to GPU buffers and are not
// kept here. A storage buffer holds a state per product (hidden, shown,
// selected) that the vertex shader reads. Depth is reversed (1 near, 0 at
// infinity) in a 32-bit float buffer, which keeps faces of large models
// apart at any distance. A picking pass writes the product and the point
// under a pixel, read back asynchronously.

const HIDDEN = 0, SELECTED = 2;
const SAMPLES = 4;

const SHADER = /* wgsl */ `
struct Frame {
  viewProjection: mat4x4f,
  eye: vec4f,
}
@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> states: array<u32>;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var imageSampler: sampler;

struct In {
  @location(0) position: vec3f,
  @location(1) color: vec4f,
  @location(2) slot: u32,
  @location(3) uv: vec2f,
}
struct Out {
  @builtin(position) clip: vec4f,
  @location(0) world: vec3f,
  @location(1) tint: vec4f,
  @location(2) st: vec2f,
  @location(3) @interpolate(flat) id: u32,
  @location(4) @interpolate(flat) plain: u32,
  // From the eye, per vertex: small near the eye, where the shading needs
  // it precise (positions in the model's coordinates are large in 32-bit
  // floats, and their differences between pixels became noise up close).
  @location(5) rel: vec3f,
}

fn state(slot: u32) -> u32 {
  return (states[slot >> 2u] >> ((slot & 3u) * 8u)) & 255u;
}

@vertex fn vs(v: In) -> Out {
  var o: Out;
  let s = state(v.slot);
  o.world = v.position;
  o.rel = v.position - frame.eye.xyz;
  o.id = v.slot;
  o.st = v.uv;
  o.plain = select(0u, 1u, s == ${SELECTED}u);
  o.tint = select(v.color, vec4f(0.15, 0.55, 1.0, max(v.color.a, 0.85)), s == ${SELECTED}u);
  o.clip = select(frame.viewProjection * vec4f(v.position, 1.0), vec4f(2.0, 2.0, 2.0, 1.0), s == ${HIDDEN}u);
  return o;
}

@fragment fn shade(i: Out) -> @location(0) vec4f {
  // Images are uploaded top row first; IFC texture coordinates have t up.
  let texel = textureSample(image, imageSampler, vec2f(i.st.x, 1.0 - i.st.y));
  let base = select(i.tint * texel, i.tint, i.plain == 1u);
  var n = normalize(cross(dpdx(i.rel), dpdy(i.rel)));
  let toEye = -i.rel;
  if (dot(n, toEye) < 0.0) { n = -n; }
  let light = normalize(vec3f(0.35, 0.25, 0.9));
  let diffuse = max(dot(n, light), 0.0);
  let rim = max(dot(n, normalize(toEye)), 0.0);
  let l = 0.38 + 0.45 * diffuse + 0.17 * rim;
  return vec4f(base.rgb * l, base.a);
}

@fragment fn flat(i: Out) -> @location(0) vec4f {
  return i.tint;
}

struct Picked {
  @location(0) id: u32,
  @location(1) position: vec4f,
}
@fragment fn pick(i: Out) -> Picked {
  return Picked(i.id + 1u, vec4f(i.world, 1.0));
}
`;

/// The projection by column, reversed and with no far plane: depth is
/// near / distance, from 1 at the near plane to 0 at infinity.
function projection(f) {
  const t = 1 / Math.tan(f.fov / 2);
  return [t / f.aspect, 0, 0, 0, 0, t, 0, 0, 0, 0, 0, -1, 0, 0, f.nearest ?? f.near, 0];
}

function multiply(a, b) {
  const m = new Float32Array(16);
  for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) for (let k = 0; k < 4; k++) m[c * 4 + r] += a[k * 4 + r] * b[c * 4 + k];
  return m;
}

/// A WebGPU renderer on the canvas, or null when the browser has none (or
/// no adapter); `onLost` is told when the device is lost.
export async function createGpuRenderer(canvas, onLost) {
  if (!navigator.gpu) return null;
  const adapter = await navigator.gpu.requestAdapter({ powerPreference: "high-performance" }).catch(() => null);
  if (!adapter) return null;
  const device = await adapter.requestDevice({
    requiredLimits: { maxBufferSize: adapter.limits.maxBufferSize, maxStorageBufferBindingSize: adapter.limits.maxStorageBufferBindingSize },
  }).catch(() => null);
  if (!device) return null;
  const context = canvas.getContext("webgpu");
  if (!context) {
    device.destroy();
    return null;
  }
  const format = navigator.gpu.getPreferredCanvasFormat();
  context.configure({ device, format, alphaMode: "opaque" });
  let lost = false;
  device.lost.then((info) => {
    lost = true;
    if (info.reason !== "destroyed") onLost?.(info.message);
  });

  const module = device.createShaderModule({ code: SHADER });
  const frameLayout = device.createBindGroupLayout({
    entries: [
      { binding: 0, visibility: GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT, buffer: { type: "uniform" } },
      { binding: 1, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
    ],
  });
  const imageLayout = device.createBindGroupLayout({
    entries: [
      { binding: 0, visibility: GPUShaderStage.FRAGMENT, texture: { sampleType: "float" } },
      { binding: 1, visibility: GPUShaderStage.FRAGMENT, sampler: { type: "filtering" } },
    ],
  });
  const layout = device.createPipelineLayout({ bindGroupLayouts: [frameLayout, imageLayout] });
  const buffers = [
    { arrayStride: 12, attributes: [{ shaderLocation: 0, offset: 0, format: "float32x3" }] },
    { arrayStride: 4, attributes: [{ shaderLocation: 1, offset: 0, format: "unorm8x4" }] },
    { arrayStride: 4, attributes: [{ shaderLocation: 2, offset: 0, format: "uint32" }] },
    { arrayStride: 8, attributes: [{ shaderLocation: 3, offset: 0, format: "float32x2" }] },
  ];
  const depth = (write, bias) => ({
    format: "depth32float",
    depthWriteEnabled: write,
    depthCompare: "greater-equal",
    // Faces are pushed back a little, so lines drawn on them stay in front.
    ...(bias ? { depthBias: -2, depthBiasSlopeScale: -1.5 } : {}),
  });
  const blend = { color: { srcFactor: "src-alpha", dstFactor: "one-minus-src-alpha" }, alpha: { srcFactor: "one", dstFactor: "one-minus-src-alpha" } };
  const pipeline = (fragment, topology, targets, depthStencil, samples) =>
    device.createRenderPipeline({
      layout,
      vertex: { module, entryPoint: "vs", buffers },
      fragment: { module, entryPoint: fragment, targets },
      primitive: { topology, cullMode: "none" },
      depthStencil,
      multisample: { count: samples },
    });
  const opaque = pipeline("shade", "triangle-list", [{ format }], depth(true, true), SAMPLES);
  const clear = pipeline("shade", "triangle-list", [{ format, blend }], depth(false, true), SAMPLES);
  const lines = pipeline("flat", "line-list", [{ format }], depth(true, false), SAMPLES);
  const picking = pipeline("pick", "triangle-list", [{ format: "r32uint" }, { format: "rgba32float" }], depth(true, true), 1);

  const uniforms = device.createBuffer({ size: 80, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
  // Texture coordinates of untextured batches: one (0, 0) for all.
  const noUv = device.createBuffer({ size: 8, usage: GPUBufferUsage.VERTEX });
  const white = device.createTexture({ size: [1, 1], format: "rgba8unorm", usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST });
  device.queue.writeTexture({ texture: white }, new Uint8Array([255, 255, 255, 255]), { bytesPerRow: 4 }, [1, 1]);
  const linear = (repeat) =>
    device.createSampler({
      magFilter: "linear",
      minFilter: "linear",
      mipmapFilter: "linear",
      addressModeU: repeat[0] ? "repeat" : "clamp-to-edge",
      addressModeV: repeat[1] ? "repeat" : "clamp-to-edge",
    });
  const plainImage = device.createBindGroup({
    layout: imageLayout,
    entries: [{ binding: 0, resource: white.createView() }, { binding: 1, resource: linear([true, true]) }],
  });

  let batches = [];
  /// Textures by IfcSurfaceTexture: the image (white until it arrives),
  /// whether it repeats, and the bind group of both.
  const textures = new Map();
  let stateBuffer = null;
  let frameGroup = null;
  let targets = null;
  let pickTargets = null;
  let picking_ = false;

  function textureEntry(id) {
    let t = textures.get(id);
    if (!t) {
      t = { texture: null, repeat: [true, true], group: plainImage };
      textures.set(id, t);
    }
    return t;
  }
  function rebind(t) {
    t.group = device.createBindGroup({
      layout: imageLayout,
      entries: [{ binding: 0, resource: (t.texture ?? white).createView() }, { binding: 1, resource: linear(t.repeat) }],
    });
  }

  function gpuBuffer(data, usage) {
    // Buffer sizes are multiples of 4: every array here has 4-byte elements
    // or a multiple of 4 bytes (colours).
    const size = Math.max(4, Math.ceil(data.byteLength / 4) * 4);
    const b = device.createBuffer({ size, usage: usage | GPUBufferUsage.COPY_DST, mappedAtCreation: true });
    new Uint8Array(b.getMappedRange()).set(new Uint8Array(data.buffer, data.byteOffset, data.byteLength));
    b.unmap();
    return b;
  }

  function upload(msg, kind) {
    const b = {
      kind,
      transparent: !!msg.transparent,
      texture: msg.uv ? msg.texture : null,
      count: msg.indices.length,
      positions: gpuBuffer(msg.positions, GPUBufferUsage.VERTEX),
      colors: gpuBuffer(msg.colors, GPUBufferUsage.VERTEX),
      slots: gpuBuffer(msg.slots, GPUBufferUsage.VERTEX),
      uv: msg.uv ? gpuBuffer(msg.uv, GPUBufferUsage.VERTEX) : null,
      indices: gpuBuffer(msg.indices, GPUBufferUsage.INDEX),
    };
    batches.push(b);
  }

  function bindBatch(pass, b, images) {
    pass.setVertexBuffer(0, b.positions);
    pass.setVertexBuffer(1, b.colors);
    pass.setVertexBuffer(2, b.slots);
    if (b.uv) pass.setVertexBuffer(3, b.uv);
    else pass.setVertexBuffer(3, noUv, 0, 8);
    if (images) pass.setBindGroup(1, b.texture === null ? plainImage : (textures.get(b.texture)?.group ?? plainImage));
    pass.setIndexBuffer(b.indices, "uint32");
  }

  // The untextured batches have one texture coordinate for every vertex:
  // a stride of 0 reads the same pair each time.
  buffers[3].arrayStride = 0;
  const opaqueNoUv = pipeline("shade", "triangle-list", [{ format }], depth(true, true), SAMPLES);
  const clearNoUv = pipeline("shade", "triangle-list", [{ format, blend }], depth(false, true), SAMPLES);
  const linesNoUv = pipeline("flat", "line-list", [{ format }], depth(true, false), SAMPLES);
  const pickNoUv = pipeline("pick", "triangle-list", [{ format: "r32uint" }, { format: "rgba32float" }], depth(true, true), 1);
  const choose = (b, withUv, withoutUv) => (b.uv ? withUv : withoutUv);

  function writeFrame(f) {
    const data = new Float32Array(20);
    data.set(multiply(projection(f), f.view), 0);
    data.set([f.eye[0], f.eye[1], f.eye[2], 1], 16);
    device.queue.writeBuffer(uniforms, 0, data);
  }

  function ensureTargets() {
    const w = canvas.width, h = canvas.height;
    if (targets && targets.w === w && targets.h === h) return;
    targets?.color.destroy();
    targets?.depth.destroy();
    targets = {
      w,
      h,
      color: device.createTexture({ size: [w, h], format, sampleCount: SAMPLES, usage: GPUTextureUsage.RENDER_ATTACHMENT }),
      depth: device.createTexture({ size: [w, h], format: "depth32float", sampleCount: SAMPLES, usage: GPUTextureUsage.RENDER_ATTACHMENT }),
    };
  }

  return {
    name: "WebGPU",
    get batches() {
      return batches.length;
    },
    addBatch(msg) {
      if (!lost) upload(msg, "faces");
    },
    addLines(msg) {
      if (!lost) upload(msg, "lines");
    },
    async setImage(id, image) {
      if (lost) return;
      const t = textureEntry(id);
      const levels = Math.floor(Math.log2(Math.max(image.width, image.height))) + 1;
      const texture = device.createTexture({
        size: [image.width, image.height],
        format: "rgba8unorm",
        mipLevelCount: levels,
        usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST | GPUTextureUsage.RENDER_ATTACHMENT,
      });
      // Each smaller level is the image scaled down by the browser.
      let w = image.width, h = image.height;
      for (let level = 0; level < levels; level++) {
        const source = level === 0 ? image : await createImageBitmap(image, { resizeWidth: w, resizeHeight: h, resizeQuality: "high" });
        device.queue.copyExternalImageToTexture({ source }, { texture, mipLevel: level }, [w, h]);
        if (level > 0) source.close();
        w = Math.max(1, w >> 1);
        h = Math.max(1, h >> 1);
      }
      if (textures.get(id) !== t) {
        texture.destroy();
        return;
      }
      t.texture?.destroy();
      t.texture = texture;
      rebind(t);
    },
    setRepeat(id, repeat) {
      const t = textureEntry(id);
      t.repeat = repeat;
      rebind(t);
    },
    setStates(states) {
      if (lost) return;
      const size = Math.max(16, Math.ceil(states.length / 16) * 16);
      if (!stateBuffer || stateBuffer.size < size) {
        stateBuffer?.destroy();
        stateBuffer = device.createBuffer({ size, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
        frameGroup = device.createBindGroup({
          layout: frameLayout,
          entries: [{ binding: 0, resource: { buffer: uniforms } }, { binding: 1, resource: { buffer: stateBuffer } }],
        });
      }
      const data = new Uint8Array(size);
      data.set(states.subarray(0, Math.min(states.length, size)));
      device.queue.writeBuffer(stateBuffer, 0, data);
    },
    clear() {
      for (const b of batches) for (const k of ["positions", "colors", "slots", "uv", "indices"]) b[k]?.destroy();
      batches = [];
      for (const t of textures.values()) t.texture?.destroy();
      textures.clear();
    },
    draw(f) {
      if (lost || canvas.width === 0 || canvas.height === 0) return;
      ensureTargets();
      const encoder = device.createCommandEncoder();
      const pass = encoder.beginRenderPass({
        colorAttachments: [{
          view: targets.color.createView(),
          resolveTarget: context.getCurrentTexture().createView(),
          clearValue: { r: f.background[0], g: f.background[1], b: f.background[2], a: 1 },
          loadOp: "clear",
          storeOp: "discard",
        }],
        depthStencilAttachment: { view: targets.depth.createView(), depthClearValue: 0, depthLoadOp: "clear", depthStoreOp: "discard" },
      });
      if (frameGroup && batches.length) {
        writeFrame(f);
        pass.setBindGroup(0, frameGroup);
        pass.setBindGroup(1, plainImage);
        for (const [kind, transparent, withUv, withoutUv] of [
          ["faces", false, opaque, opaqueNoUv],
          ["lines", false, lines, linesNoUv],
          ["faces", true, clear, clearNoUv],
        ]) {
          for (const b of batches) {
            if (b.kind !== kind || (kind === "faces" && b.transparent !== transparent)) continue;
            pass.setPipeline(choose(b, withUv, withoutUv));
            bindBatch(pass, b, true);
            pass.drawIndexed(b.count);
          }
        }
      }
      pass.end();
      device.queue.submit([encoder.finish()]);
    },
    /// The product and point at a pixel (x right, y down, in canvas pixels).
    async pick(f, x, y, radius = 0) {
      if (lost || !frameGroup || batches.length === 0 || picking_) return null;
      const w = canvas.width, h = canvas.height;
      if (!pickTargets || pickTargets.w !== w || pickTargets.h !== h) {
        if (pickTargets) for (const t of [pickTargets.id, pickTargets.position, pickTargets.depth, pickTargets.read]) t?.destroy();
        const usage = GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC;
        pickTargets = {
          w,
          h,
          id: device.createTexture({ size: [w, h], format: "r32uint", usage }),
          position: device.createTexture({ size: [w, h], format: "rgba32float", usage }),
          depth: device.createTexture({ size: [w, h], format: "depth32float", usage: GPUTextureUsage.RENDER_ATTACHMENT }),
          read: null,
        };
      }
      picking_ = true;
      try {
        // The pixel asked, or within `radius` the nearest one showing a
        // product.
        const r = Math.max(0, Math.floor(radius));
        const cx = Math.min(w - 1, Math.max(0, Math.floor(x)));
        const cy = Math.min(h - 1, Math.max(0, Math.floor(y)));
        const x0 = Math.max(0, cx - r), y0 = Math.max(0, cy - r);
        const rw = Math.min(w, cx + r + 1) - x0, rh = Math.min(h, cy + r + 1) - y0;
        const idRow = Math.ceil((rw * 4) / 256) * 256;
        const posRow = Math.ceil((rw * 16) / 256) * 256;
        const posAt = idRow * rh;
        const need = posAt + posRow * rh;
        if (!pickTargets.read || pickTargets.read.size < need) {
          pickTargets.read?.destroy();
          pickTargets.read = device.createBuffer({ size: need, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
        }
        writeFrame(f);
        const encoder = device.createCommandEncoder();
        const pass = encoder.beginRenderPass({
          colorAttachments: [
            { view: pickTargets.id.createView(), clearValue: { r: 0, g: 0, b: 0, a: 0 }, loadOp: "clear", storeOp: "store" },
            { view: pickTargets.position.createView(), clearValue: { r: 0, g: 0, b: 0, a: 0 }, loadOp: "clear", storeOp: "store" },
          ],
          depthStencilAttachment: { view: pickTargets.depth.createView(), depthClearValue: 0, depthLoadOp: "clear", depthStoreOp: "discard" },
        });
        pass.setBindGroup(0, frameGroup);
        pass.setBindGroup(1, plainImage);
        for (const b of batches) {
          if (b.kind !== "faces") continue;
          pass.setPipeline(choose(b, picking, pickNoUv));
          bindBatch(pass, b, false);
          pass.drawIndexed(b.count);
        }
        pass.end();
        encoder.copyTextureToBuffer({ texture: pickTargets.id, origin: [x0, y0] }, { buffer: pickTargets.read, offset: 0, bytesPerRow: idRow }, [rw, rh]);
        encoder.copyTextureToBuffer({ texture: pickTargets.position, origin: [x0, y0] }, { buffer: pickTargets.read, offset: posAt, bytesPerRow: posRow }, [rw, rh]);
        device.queue.submit([encoder.finish()]);
        await pickTargets.read.mapAsync(GPUMapMode.READ, 0, need);
        const range = pickTargets.read.getMappedRange(0, need);
        let best = null, bestD = Infinity;
        for (let j = 0; j < rh; j++) {
          const ids = new Uint32Array(range, j * idRow, rw);
          for (let i = 0; i < rw; i++) {
            if (ids[i] === 0) continue;
            const d = (x0 + i - cx) ** 2 + (y0 + j - cy) ** 2;
            if (d < bestD && d <= r * r) { bestD = d; best = [i, j, ids[i]]; }
          }
        }
        let out = null;
        if (best) {
          const p = new Float32Array(range, posAt + best[1] * posRow + best[0] * 16, 4).slice();
          out = { slot: best[2] - 1, point: p[3] > 0 ? [p[0], p[1], p[2]] : null, exact: bestD === 0 };
        }
        pickTargets.read.unmap();
        return out;
      } finally {
        picking_ = false;
      }
    },
  };
}
