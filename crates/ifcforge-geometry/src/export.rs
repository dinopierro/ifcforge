// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Writing the geometry of a model: glTF 2.0 binary (GLB) and Wavefront
//! OBJ, one product at a time.
//!
//! GLB keeps every product in its own node, with the product placement as
//! the node matrix and the meshes in single precision in product
//! coordinates; the root node carries the model origin (map coordinates
//! can be millions of metres) and turns IFC's z-up into glTF's y-up. OBJ
//! is plain text in double precision, z up, in the coordinates of the
//! results.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{Read, Seek, SeekFrom, Write};

use crate::access::text;
use crate::math::{Transform, Vec3};
use crate::shape::Shape;
use crate::style::Color;
use crate::{Engine, GeomError};

/// The colour of pieces without a style.
pub const DEFAULT_COLOR: Color = Color {
    r: 0.8,
    g: 0.8,
    b: 0.8,
    a: 1.0,
};

/// The colour of lines and texts without a style.
pub const DEFAULT_LINE_COLOR: Color = Color {
    r: 0.1,
    g: 0.1,
    b: 0.1,
    a: 1.0,
};

/// What an export did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExportSummary {
    /// Products with a body or a drawing.
    pub products: usize,
    pub triangles: usize,
    /// Polylines, texts and light sources.
    pub lines: usize,
    pub texts: usize,
    pub lights: usize,
    /// Problems with single items or products (the rest is written).
    pub errors: Vec<GeomError>,
    /// The distinct colours used by pieces without a texture and by
    /// lines.
    pub colors: Vec<Color>,
    /// The distinct colours and textures (`IfcSurfaceTexture`) of textured
    /// pieces.
    pub textured: Vec<(Color, u64)>,
}

/// Called with the products done and their total.
pub type Progress<'a> = &'a mut dyn FnMut(usize, usize);

impl Engine<'_> {
    /// The products to mesh: every `IfcProduct` but openings, and spaces,
    /// spatial zones and external spatial elements only when
    /// `Options::spaces` is set.
    pub fn products(&self) -> Vec<u64> {
        let m = self.r.model;
        let mut ids = m.instances_of("IfcProduct", true).unwrap_or_default();
        let skip: Vec<u64> = {
            let mut s = m
                .instances_of("IfcFeatureElementSubtraction", true)
                .unwrap_or_default();
            if !self.options.spaces {
                for e in ["IfcSpace", "IfcSpatialZone", "IfcExternalSpatialElement"] {
                    s.extend(m.instances_of(e, true).unwrap_or_default());
                }
            }
            s.sort_unstable();
            s
        };
        ids.retain(|i| skip.binary_search(i).is_err());
        ids.sort_unstable();
        ids
    }

    /// Calls `f` with the shape of every product (see [`Engine::products`]).
    pub fn for_each_shape(
        &self,
        mut progress: Option<Progress>,
        mut f: impl FnMut(&Shape) -> std::io::Result<()>,
    ) -> std::io::Result<ExportSummary> {
        let ids = self.products();
        let mut s = ExportSummary::default();
        for (k, id) in ids.iter().enumerate() {
            if let Some(p) = progress.as_mut() {
                p(k, ids.len());
            }
            match self.product_shape(*id) {
                Ok(Some(shape)) => {
                    s.products += 1;
                    s.triangles += shape
                        .pieces
                        .iter()
                        .map(|p| p.mesh.triangles.len())
                        .sum::<usize>();
                    s.errors.extend(shape.errors.iter().cloned());
                    s.lines += shape.lines.len();
                    s.texts += shape.texts.len();
                    s.lights += shape.lights.len();
                    for l in &shape.lines {
                        let c = line_color(l);
                        if !s.colors.contains(&c) {
                            s.colors.push(c);
                        }
                    }
                    for p in &shape.pieces {
                        let c = piece_color(p);
                        match p.texture {
                            Some(t) if !s.textured.contains(&(c, t)) => s.textured.push((c, t)),
                            Some(_) => {}
                            None if !s.colors.contains(&c) => s.colors.push(c),
                            None => {}
                        }
                    }
                    f(&shape)?;
                }
                Ok(None) => {}
                Err(e) => s.errors.push(e),
            }
        }
        if let Some(p) = progress.as_mut() {
            p(ids.len(), ids.len());
        }
        Ok(s)
    }

    /// Writes every product's shape to `out` in the binary stream format,
    /// a product at a time (nothing is kept between products). After a
    /// 16-byte header (`IFCGEOM` and a zero byte, the format version 1 and
    /// four zero bytes, little-endian like everything else), one record
    /// per product that has a body or failed:
    ///
    /// - `u64` product id, `f64 × 16` placement by column (product to output
    ///   coordinates; the identity when the product failed), `u32` pieces;
    /// - per piece: `u64` item, `f32 × 4` colour (all −1: none), `u32`
    ///   vertices, `u32` triangles, `f32 × 3` per vertex (product
    ///   coordinates, metres), `u32 × 3` per triangle;
    /// - `u32` lines; per line: `u64` item, `f32 × 4` colour (all −1:
    ///   none), `u32` points, `f32 × 3` per point (product coordinates);
    /// - `u32` texts; per text: `u64` item, `f32 × 4` colour, `f32 × 16`
    ///   placement by column (product coordinates, orthonormal: x along
    ///   the baseline, y up the characters), `f32` size, `f32 × 2` extent
    ///   (−1: none), `u32` path (0 left, 1 right, 2 up, 3 down), then the
    ///   literal, the box alignment and the font family as strings;
    /// - `u32` lights; per light: `u64` item, `u32` kind (0 ambient,
    ///   1 directional, 2 positional, 3 spot, 4 goniometric), `f32 × 3`
    ///   colour, `f32` intensity, `f32` ambient intensity, `f32 × 3`
    ///   position, `f32 × 3` direction, `f32` radius, `f32 × 3`
    ///   attenuation, `f32` spread angle, `f32` beam width angle, `f32`
    ///   concentration exponent, `f32` luminous flux, `f32` colour
    ///   temperature (−1: none), then the name as a string;
    /// - `u32` errors; per error: `u64` instance (`u64::MAX`: none), then
    ///   the message as a string.
    ///
    /// A string is a `u32` byte length, the UTF-8 bytes and zero bytes to
    /// a multiple of 4. Every record is a multiple of 4 bytes long.
    pub fn write_stream<W: Write>(
        &self,
        mut out: W,
        mut progress: Option<Progress>,
    ) -> std::io::Result<ExportSummary> {
        let mut header = Vec::with_capacity(16);
        header.extend_from_slice(b"IFCGEOM\0");
        header.extend_from_slice(&STREAM_VERSION.to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes());
        out.write_all(&header)?;
        let ids = self.products();
        let mut s = ExportSummary::default();
        let mut rec: Vec<u8> = Vec::new();
        for (k, id) in ids.iter().enumerate() {
            if let Some(p) = progress.as_mut() {
                p(k, ids.len());
            }
            let shape = match self.product_shape(*id) {
                Ok(Some(shape)) => shape,
                Ok(None) => continue,
                Err(e) => Shape {
                    product: *id,
                    placement: Transform::IDENTITY,
                    pieces: Vec::new(),
                    lines: Vec::new(),
                    texts: Vec::new(),
                    lights: Vec::new(),
                    errors: vec![e],
                    repairs: Vec::new(),
                },
            };
            s.products += 1;
            s.lines += shape.lines.len();
            s.texts += shape.texts.len();
            s.lights += shape.lights.len();
            s.errors.extend(shape.errors.iter().cloned());
            rec.clear();
            rec.extend_from_slice(&shape.product.to_le_bytes());
            for v in shape.placement.to_columns() {
                rec.extend_from_slice(&v.to_le_bytes());
            }
            rec.extend_from_slice(&(shape.pieces.len() as u32).to_le_bytes());
            for piece in &shape.pieces {
                let mut mesh = piece.mesh.clone();
                mesh.compact();
                s.triangles += mesh.triangles.len();
                rec.extend_from_slice(&piece.item.to_le_bytes());
                let c = piece.color.map_or([-1.0f32; 4], |c| [c.r, c.g, c.b, c.a]);
                for v in c {
                    rec.extend_from_slice(&v.to_le_bytes());
                }
                // The texture, and the flags: texture coordinates, repeat
                // along s, repeat along t.
                let textured = piece.texture.is_some() && mesh.uv.len() == mesh.positions.len();
                let texture = piece.texture.filter(|_| textured);
                let mut flags = 0u32;
                if let Some(t) = texture {
                    flags |= 1;
                    let (rs, rt) = self.texture_repeat(t).unwrap_or((true, true));
                    flags |= (rs as u32) << 1 | (rt as u32) << 2;
                }
                rec.extend_from_slice(&texture.unwrap_or(u64::MAX).to_le_bytes());
                rec.extend_from_slice(&flags.to_le_bytes());
                rec.extend_from_slice(&(mesh.positions.len() as u32).to_le_bytes());
                rec.extend_from_slice(&(mesh.triangles.len() as u32).to_le_bytes());
                for p in &mesh.positions {
                    for v in [p.x, p.y, p.z] {
                        rec.extend_from_slice(&(v as f32).to_le_bytes());
                    }
                }
                if texture.is_some() {
                    for q in &mesh.uv {
                        for v in [q.x, q.y] {
                            rec.extend_from_slice(&(v as f32).to_le_bytes());
                        }
                    }
                }
                for t in &mesh.triangles {
                    for v in t {
                        rec.extend_from_slice(&v.to_le_bytes());
                    }
                }
            }
            write_drawing(&mut rec, &shape);
            rec.extend_from_slice(&(shape.errors.len() as u32).to_le_bytes());
            for e in &shape.errors {
                rec.extend_from_slice(&e.instance.unwrap_or(u64::MAX).to_le_bytes());
                put_str(&mut rec, &e.message);
            }
            out.write_all(&rec)?;
        }
        if let Some(p) = progress.as_mut() {
            p(ids.len(), ids.len());
        }
        out.flush()?;
        Ok(s)
    }

    fn label(&self, product: u64) -> (String, String) {
        let Ok(p) = self.r.inst(product) else {
            return (String::new(), String::new());
        };
        let gid = text(self.r.attr(&p, "GlobalId")).unwrap_or("").to_string();
        (self.r.name_of(&p), gid)
    }

    /// Writes Wavefront OBJ (`usemtl` names as written by
    /// [`obj_materials`]).
    pub fn write_obj<W: Write>(
        &self,
        out: W,
        mtllib: Option<&str>,
        progress: Option<Progress>,
    ) -> std::io::Result<ExportSummary> {
        let mut out = std::io::BufWriter::with_capacity(1 << 16, out);
        writeln!(out, "# ifcforge {}", env!("CARGO_PKG_VERSION"))?;
        if self.in_map_coordinates() {
            writeln!(out, "# map coordinates (metres, z up)")?;
        } else {
            writeln!(out, "# project coordinates (metres, z up)")?;
        }
        if let Some(lib) = mtllib {
            writeln!(out, "mtllib {lib}")?;
        }
        let mut base = 1usize;
        let mut base_vt = 1usize;
        let mut line = String::new();
        let summary = self.for_each_shape(progress, |shape| {
            let (entity, gid) = self.label(shape.product);
            writeln!(out, "o {entity}_{} {gid}", shape.product)?;
            for p in &shape.pieces {
                let mut mesh = p.mesh.clone();
                mesh.compact();
                let textured = p.texture.is_some() && mesh.uv.len() == mesh.positions.len();
                let name = match p.texture {
                    Some(t) if textured => textured_material_name(piece_color(p), t),
                    _ => material_name(piece_color(p)),
                };
                writeln!(out, "usemtl {name}")?;
                for v in &mesh.positions {
                    let w = shape.placement.point(*v);
                    line.clear();
                    let _ = writeln!(line, "v {} {} {}", w.x, w.y, w.z);
                    out.write_all(line.as_bytes())?;
                }
                if textured {
                    for q in &mesh.uv {
                        line.clear();
                        let _ = writeln!(line, "vt {} {}", q.x, q.y);
                        out.write_all(line.as_bytes())?;
                    }
                }
                for t in &mesh.triangles {
                    line.clear();
                    let [a, b, c] = t.map(|i| i as usize);
                    if textured {
                        let _ = writeln!(
                            line,
                            "f {}/{} {}/{} {}/{}",
                            a + base,
                            a + base_vt,
                            b + base,
                            b + base_vt,
                            c + base,
                            c + base_vt
                        );
                    } else {
                        let _ = writeln!(line, "f {} {} {}", a + base, b + base, c + base);
                    }
                    out.write_all(line.as_bytes())?;
                }
                base += mesh.positions.len();
                if textured {
                    base_vt += mesh.uv.len();
                }
            }
            for l in &shape.lines {
                writeln!(out, "usemtl {}", material_name(line_color(l)))?;
                for v in &l.points {
                    let w = shape.placement.point(*v);
                    line.clear();
                    let _ = writeln!(line, "v {} {} {}", w.x, w.y, w.z);
                    out.write_all(line.as_bytes())?;
                }
                line.clear();
                line.push('l');
                for i in 0..l.points.len() {
                    let _ = write!(line, " {}", base + i);
                }
                line.push('\n');
                out.write_all(line.as_bytes())?;
                base += l.points.len();
            }
            Ok(())
        })?;
        out.flush()?;
        Ok(summary)
    }

    /// The origin GLB nodes are placed relative to: the result coordinates
    /// of the project origin, rounded to the metre.
    fn export_origin(&self) -> Vec3 {
        let o = self.frame().point(Vec3::ZERO);
        Vec3 {
            x: o.x.round(),
            y: o.y.round(),
            z: o.z.round(),
        }
    }

    /// Writes glTF 2.0 binary. The binary chunk goes first to `scratch`
    /// (a temporary file, or memory), since the JSON chunk precedes it.
    pub fn write_glb<W: Write, S: Read + Write + Seek>(
        &self,
        mut out: W,
        mut scratch: S,
        progress: Option<Progress>,
    ) -> std::io::Result<ExportSummary> {
        let origin = self.export_origin();
        let mut bin_len: u64 = 0;
        let mut nodes = String::new();
        let mut meshes = String::new();
        let mut accessors = String::new();
        let mut views = String::new();
        // Materials by colour, texture and whether unlit (lines).
        let mut materials: HashMap<([u32; 4], Option<usize>, bool), usize> = HashMap::new();
        let mut material_list: Vec<(Color, Option<usize>, bool)> = Vec::new();
        // KHR_lights_punctual lights.
        let mut lights = String::new();
        let mut n_lights = 0usize;
        // glTF texture index by IfcSurfaceTexture (None: unreadable), and
        // the images, textures and samplers written.
        let mut tex_index: HashMap<u64, Option<usize>> = HashMap::new();
        let (mut images, mut textures, mut samplers) =
            (String::new(), String::new(), String::new());
        let mut n_textures = 0usize;
        let (mut n_nodes, mut n_meshes, mut n_acc, mut n_views) = (0usize, 0usize, 0usize, 0usize);
        let mut child_ids = String::new();
        let mut buf: Vec<u8> = Vec::new();
        let summary = self.for_each_shape(progress, |shape| {
            // Pieces grouped by colour and texture, as primitives of one mesh.
            let mut groups: Vec<(Color, Option<usize>, crate::mesh::Mesh)> = Vec::new();
            for p in &shape.pieces {
                let c = piece_color(p);
                let tex = match p.texture {
                    Some(t) if p.mesh.uv.len() == p.mesh.positions.len() => {
                        if let std::collections::hash_map::Entry::Vacant(e) = tex_index.entry(t) {
                            // The image goes into the binary chunk once.
                            let k = match self.texture(t) {
                                Some(img) => {
                                    let sep = |s: &String| if s.is_empty() { "" } else { "," };
                                    let pad = (4 - img.data.len() % 4) % 4;
                                    scratch.write_all(&img.data)?;
                                    scratch.write_all(&[0u8; 3][..pad])?;
                                    let _ = write!(
                                        views,
                                        "{}{{\"buffer\":0,\"byteOffset\":{},\"byteLength\":{}}}",
                                        sep(&views),
                                        bin_len,
                                        img.data.len()
                                    );
                                    bin_len += (img.data.len() + pad) as u64;
                                    let _ = write!(
                                        images,
                                        "{}{{\"bufferView\":{},\"mimeType\":\"{}\"}}",
                                        sep(&images),
                                        n_views,
                                        img.mime
                                    );
                                    n_views += 1;
                                    let wrap = |r: bool| if r { 10497 } else { 33071 };
                                    let _ = write!(
                                        samplers,
                                        "{}{{\"wrapS\":{},\"wrapT\":{}}}",
                                        sep(&samplers),
                                        wrap(img.repeat_s),
                                        wrap(img.repeat_t)
                                    );
                                    let _ = write!(
                                        textures,
                                        "{}{{\"sampler\":{n_textures},\"source\":{n_textures}}}",
                                        sep(&textures)
                                    );
                                    n_textures += 1;
                                    Some(n_textures - 1)
                                }
                                None => None,
                            };
                            e.insert(k);
                        }
                        tex_index[&t]
                    }
                    _ => None,
                };
                let mut mesh = p.mesh.clone();
                if tex.is_none() {
                    mesh.uv.clear();
                }
                match groups.iter_mut().find(|g| g.0 == c && g.1 == tex) {
                    Some(g) => g.2.append(&mesh),
                    None => groups.push((c, tex, mesh)),
                }
            }
            let mut prims = String::new();
            for (c, tex, mut mesh) in groups {
                mesh.compact();
                if mesh.triangles.is_empty() {
                    continue;
                }
                let key = [c.r.to_bits(), c.g.to_bits(), c.b.to_bits(), c.a.to_bits()];
                let mat = *materials.entry((key, tex, false)).or_insert_with(|| {
                    material_list.push((c, tex, false));
                    material_list.len() - 1
                });
                // Positions.
                buf.clear();
                let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
                for p in &mesh.positions {
                    let q = [p.x as f32, p.y as f32, p.z as f32];
                    for k in 0..3 {
                        lo[k] = lo[k].min(q[k]);
                        hi[k] = hi[k].max(q[k]);
                        buf.extend_from_slice(&q[k].to_le_bytes());
                    }
                }
                let pos_len = buf.len();
                // Texture coordinates, t down as glTF has it.
                let textured = tex.is_some() && mesh.uv.len() == mesh.positions.len();
                if textured {
                    for q in &mesh.uv {
                        buf.extend_from_slice(&(q.x as f32).to_le_bytes());
                        buf.extend_from_slice(&((1.0 - q.y) as f32).to_le_bytes());
                    }
                }
                let uv_len = buf.len() - pos_len;
                for t in &mesh.triangles {
                    for i in t {
                        buf.extend_from_slice(&i.to_le_bytes());
                    }
                }
                let idx_len = buf.len() - pos_len - uv_len;
                scratch.write_all(&buf)?;
                let sep = |s: &String| if s.is_empty() { "" } else { "," };
                let _ = write!(
                    views,
                    "{}{{\"buffer\":0,\"byteOffset\":{},\"byteLength\":{},\"target\":34962}}",
                    sep(&views),
                    bin_len,
                    pos_len
                );
                if textured {
                    let _ = write!(
                        views,
                        ",{{\"buffer\":0,\"byteOffset\":{},\"byteLength\":{},\"target\":34962}}",
                        bin_len + pos_len as u64,
                        uv_len
                    );
                }
                let _ = write!(
                    views,
                    ",{{\"buffer\":0,\"byteOffset\":{},\"byteLength\":{},\"target\":34963}}",
                    bin_len + (pos_len + uv_len) as u64,
                    idx_len
                );
                bin_len += buf.len() as u64;
                let view = n_views;
                let idx_view = if textured { view + 2 } else { view + 1 };
                n_views = idx_view + 1;
                let _ = write!(
                    accessors,
                    "{}{{\"bufferView\":{},\"componentType\":5126,\"count\":{},\"type\":\"VEC3\",\"min\":[{},{},{}],\"max\":[{},{},{}]}},{{\"bufferView\":{},\"componentType\":5125,\"count\":{},\"type\":\"SCALAR\"}}",
                    sep(&accessors),
                    view,
                    mesh.positions.len(),
                    lo[0],
                    lo[1],
                    lo[2],
                    hi[0],
                    hi[1],
                    hi[2],
                    idx_view,
                    mesh.triangles.len() * 3
                );
                let mut attributes = format!("\"POSITION\":{n_acc}");
                let indices = n_acc + 1;
                n_acc += 2;
                if textured {
                    let _ = write!(
                        accessors,
                        ",{{\"bufferView\":{},\"componentType\":5126,\"count\":{},\"type\":\"VEC2\"}}",
                        view + 1,
                        mesh.uv.len()
                    );
                    let _ = write!(attributes, ",\"TEXCOORD_0\":{n_acc}");
                    n_acc += 1;
                }
                let _ = write!(
                    prims,
                    "{}{{\"attributes\":{{{attributes}}},\"indices\":{indices},\"material\":{mat}}}",
                    sep(&prims)
                );
            }
            // Lines grouped by colour, as LINES primitives.
            let mut line_groups: Vec<(Color, Vec<Vec3>, Vec<u32>)> = Vec::new();
            for l in &shape.lines {
                let c = line_color(l);
                let g = match line_groups.iter().position(|g| g.0 == c) {
                    Some(i) => &mut line_groups[i],
                    None => {
                        line_groups.push((c, Vec::new(), Vec::new()));
                        line_groups.last_mut().expect("just pushed")
                    }
                };
                let base = g.1.len() as u32;
                g.1.extend_from_slice(&l.points);
                for i in 1..l.points.len() as u32 {
                    g.2.push(base + i - 1);
                    g.2.push(base + i);
                }
            }
            for (c, positions, indices) in line_groups {
                if indices.is_empty() {
                    continue;
                }
                let key = [c.r.to_bits(), c.g.to_bits(), c.b.to_bits(), c.a.to_bits()];
                let mat = *materials.entry((key, None, true)).or_insert_with(|| {
                    material_list.push((c, None, true));
                    material_list.len() - 1
                });
                buf.clear();
                let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
                for p in &positions {
                    let q = [p.x as f32, p.y as f32, p.z as f32];
                    for k in 0..3 {
                        lo[k] = lo[k].min(q[k]);
                        hi[k] = hi[k].max(q[k]);
                        buf.extend_from_slice(&q[k].to_le_bytes());
                    }
                }
                let pos_len = buf.len();
                for i in &indices {
                    buf.extend_from_slice(&i.to_le_bytes());
                }
                scratch.write_all(&buf)?;
                let sep = |s: &String| if s.is_empty() { "" } else { "," };
                let _ = write!(
                    views,
                    "{}{{\"buffer\":0,\"byteOffset\":{},\"byteLength\":{},\"target\":34962}},{{\"buffer\":0,\"byteOffset\":{},\"byteLength\":{},\"target\":34963}}",
                    sep(&views),
                    bin_len,
                    pos_len,
                    bin_len + pos_len as u64,
                    buf.len() - pos_len
                );
                bin_len += buf.len() as u64;
                let _ = write!(
                    accessors,
                    "{}{{\"bufferView\":{},\"componentType\":5126,\"count\":{},\"type\":\"VEC3\",\"min\":[{},{},{}],\"max\":[{},{},{}]}},{{\"bufferView\":{},\"componentType\":5125,\"count\":{},\"type\":\"SCALAR\"}}",
                    sep(&accessors),
                    n_views,
                    positions.len(),
                    lo[0],
                    lo[1],
                    lo[2],
                    hi[0],
                    hi[1],
                    hi[2],
                    n_views + 1,
                    indices.len()
                );
                n_views += 2;
                let _ = write!(
                    prims,
                    "{}{{\"attributes\":{{\"POSITION\":{}}},\"indices\":{},\"material\":{mat},\"mode\":1}}",
                    sep(&prims),
                    n_acc,
                    n_acc + 1
                );
                n_acc += 2;
            }
            if prims.is_empty() && shape.texts.is_empty() && shape.lights.is_empty() {
                return Ok(());
            }
            let (entity, gid) = self.label(shape.product);
            let mesh = if prims.is_empty() {
                String::new()
            } else {
                let _ = write!(meshes, "{}{{\"primitives\":[{prims}]}}", if meshes.is_empty() { "" } else { "," });
                n_meshes += 1;
                format!("\"mesh\":{},", n_meshes - 1)
            };
            // Texts and lights are child nodes of the product's node.
            let me = n_nodes + 1;
            let n_children = shape.texts.len() + shape.lights.len();
            let children = if n_children == 0 {
                String::new()
            } else {
                format!(
                    "\"children\":[{}],",
                    (me + 1..=me + n_children).map(|i| i.to_string()).collect::<Vec<_>>().join(",")
                )
            };
            let mut m = shape.placement;
            m.t -= origin;
            let _ = write!(
                nodes,
                ",{{\"name\":{},{mesh}{children}\"matrix\":[{}],\"extras\":{{\"id\":{},\"entity\":{},\"globalId\":{}}}}}",
                json_string(&if gid.is_empty() { format!("{entity} #{}", shape.product) } else { gid.clone() }),
                matrix(&m),
                shape.product,
                json_string(&entity),
                json_string(&gid)
            );
            for t in &shape.texts {
                let c = t.color.unwrap_or(DEFAULT_LINE_COLOR);
                let mut extras = format!(
                    "\"item\":{},\"text\":{},\"path\":\"{}\",\"color\":[{},{},{},{}]",
                    t.item,
                    json_string(&t.literal),
                    t.path.name(),
                    c.r,
                    c.g,
                    c.b,
                    c.a
                );
                if let Some(s) = t.size {
                    let _ = write!(extras, ",\"size\":{}", fmt_f64(s));
                }
                if let Some([w, h]) = t.extent {
                    let _ = write!(extras, ",\"extent\":[{},{}]", fmt_f64(w), fmt_f64(h));
                }
                if let Some(a) = &t.alignment {
                    let _ = write!(extras, ",\"alignment\":{}", json_string(a));
                }
                if let Some(f) = &t.font {
                    let _ = write!(extras, ",\"font\":{}", json_string(f));
                }
                let _ = write!(
                    nodes,
                    ",{{\"name\":{},\"matrix\":[{}],\"extras\":{{{extras}}}}}",
                    json_string(&t.literal),
                    matrix(&t.placement)
                );
            }
            for l in &shape.lights {
                // glTF lights shine along -z of their node.
                let z = -l.direction;
                let x = z.any_perpendicular();
                let frame = Transform {
                    x,
                    y: z.cross(x),
                    z,
                    t: l.position,
                };
                let mut extras = format!("\"item\":{},\"light\":\"{}\"", l.item, l.kind.name());
                let mut field = |k: &str, v: Option<f64>| {
                    if let Some(v) = v {
                        let _ = write!(extras, ",\"{k}\":{}", fmt_f64(v));
                    }
                };
                field("intensity", l.intensity);
                field("ambientIntensity", l.ambient_intensity);
                field("radius", l.radius);
                field("spreadAngle", l.spread_angle);
                field("beamWidthAngle", l.beam_width_angle);
                field("concentrationExponent", l.concentration);
                field("luminousFlux", l.luminous_flux);
                field("colourTemperature", l.colour_temperature);
                let _ = write!(
                    extras,
                    ",\"attenuation\":[{},{},{}]",
                    fmt_f64(l.attenuation[0]),
                    fmt_f64(l.attenuation[1]),
                    fmt_f64(l.attenuation[2])
                );
                let ext = match gltf_light(l) {
                    Some(def) => {
                        let _ = write!(lights, "{}{def}", if lights.is_empty() { "" } else { "," });
                        n_lights += 1;
                        format!(
                            "\"extensions\":{{\"KHR_lights_punctual\":{{\"light\":{}}}}},",
                            n_lights - 1
                        )
                    }
                    None => String::new(),
                };
                let _ = write!(
                    nodes,
                    ",{{\"name\":{},{ext}\"matrix\":[{}],\"extras\":{{{extras}}}}}",
                    json_string(if l.name.is_empty() { l.kind.name() } else { &l.name }),
                    matrix(&frame)
                );
            }
            n_nodes += 1 + n_children;
            let _ = write!(child_ids, "{}{}", if child_ids.is_empty() { "" } else { "," }, me);
            Ok(())
        })?;
        // Root: z up to y up, then the origin.
        let root = Transform {
            x: Vec3 {
                x: 1.0,
                y: 0.0,
                z: 0.0,
            },
            y: Vec3 {
                x: 0.0,
                y: 0.0,
                z: -1.0,
            },
            z: Vec3 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            },
            t: Vec3::ZERO,
        }
        .then_after(&Transform::translation(origin));
        let unlit = material_list.iter().any(|m| m.2);
        let mats: Vec<String> = material_list
            .iter()
            .map(|(c, tex, unlit)| {
                format!(
                    "{{\"pbrMetallicRoughness\":{{\"baseColorFactor\":[{},{},{},{}],{}\"metallicFactor\":0,\"roughnessFactor\":1}},\"doubleSided\":true{}{}}}",
                    c.r,
                    c.g,
                    c.b,
                    c.a,
                    tex.map_or(String::new(), |t| format!("\"baseColorTexture\":{{\"index\":{t}}},")),
                    if c.a < 1.0 { ",\"alphaMode\":\"BLEND\"" } else { "" },
                    if *unlit { ",\"extensions\":{\"KHR_materials_unlit\":{}}" } else { "" }
                )
            })
            .collect();
        let mut json = String::new();
        let _ = write!(
            json,
            "{{\"asset\":{{\"version\":\"2.0\",\"generator\":\"ifcforge {}\"}},\"scene\":0,\"scenes\":[{{\"nodes\":[0]}}],\"nodes\":[{{\"name\":\"model\",\"matrix\":[{}],\"children\":[{child_ids}],\"extras\":{{\"coordinates\":\"{}\",\"origin\":[{},{},{}]}}}}{nodes}]",
            env!("CARGO_PKG_VERSION"),
            root.to_columns()
                .iter()
                .map(|v| fmt_f64(*v))
                .collect::<Vec<_>>()
                .join(","),
            if self.in_map_coordinates() {
                "map"
            } else {
                "project"
            },
            fmt_f64(origin.x),
            fmt_f64(origin.y),
            fmt_f64(origin.z)
        );
        if n_meshes > 0 {
            let _ = write!(
                json,
                ",\"meshes\":[{meshes}],\"materials\":[{}],\"accessors\":[{accessors}],\"bufferViews\":[{views}],\"buffers\":[{{\"byteLength\":{bin_len}}}]",
                mats.join(",")
            );
            if n_textures > 0 {
                let _ = write!(
                    json,
                    ",\"images\":[{images}],\"textures\":[{textures}],\"samplers\":[{samplers}]"
                );
            }
        }
        let mut used = Vec::new();
        if unlit {
            used.push("\"KHR_materials_unlit\"");
        }
        if n_lights > 0 {
            used.push("\"KHR_lights_punctual\"");
            let _ = write!(
                json,
                ",\"extensions\":{{\"KHR_lights_punctual\":{{\"lights\":[{lights}]}}}}"
            );
        }
        if !used.is_empty() {
            let _ = write!(json, ",\"extensionsUsed\":[{}]", used.join(","));
        }
        json.push('}');
        while json.len() % 4 != 0 {
            json.push(' ');
        }
        let bin_pad = (4 - (bin_len % 4) as usize) % 4;
        let bin_chunk = if n_meshes > 0 {
            8 + bin_len + bin_pad as u64
        } else {
            0
        };
        let total = 12 + 8 + json.len() as u64 + bin_chunk;
        if total > u32::MAX as u64 {
            return Err(std::io::Error::other(
                "the model is too large for a GLB file (4 GiB)",
            ));
        }
        out.write_all(b"glTF")?;
        out.write_all(&2u32.to_le_bytes())?;
        out.write_all(&(total as u32).to_le_bytes())?;
        out.write_all(&(json.len() as u32).to_le_bytes())?;
        out.write_all(b"JSON")?;
        out.write_all(json.as_bytes())?;
        if n_meshes > 0 {
            out.write_all(&((bin_len + bin_pad as u64) as u32).to_le_bytes())?;
            out.write_all(b"BIN\0")?;
            scratch.seek(SeekFrom::Start(0))?;
            let copied = std::io::copy(&mut (&mut scratch).take(bin_len), &mut out)?;
            if copied != bin_len {
                return Err(std::io::Error::other("the scratch store lost data"));
            }
            out.write_all(&[0u8; 3][..bin_pad])?;
        }
        out.flush()?;
        Ok(summary)
    }
}

/// The version of the binary geometry stream of `Engine::write_stream`.
pub const STREAM_VERSION: u32 = 3;

/// The material library of the colours an OBJ export can use, and of its
/// textured materials: each with its colour, texture and the image file
/// (next to the library) given by `image`.
pub fn obj_materials(
    colors: &[Color],
    textured: &[(Color, u64)],
    image: impl Fn(u64) -> Option<String>,
) -> String {
    let mut s = String::new();
    for c in colors.iter().chain(std::iter::once(&DEFAULT_COLOR)) {
        let _ = writeln!(
            s,
            "newmtl {}\nKd {} {} {}\nd {}\n",
            material_name(*c),
            c.r,
            c.g,
            c.b,
            c.a
        );
    }
    for (c, t) in textured {
        let _ = write!(
            s,
            "newmtl {}\nKd {} {} {}\nd {}\n",
            textured_material_name(*c, *t),
            c.r,
            c.g,
            c.b,
            c.a
        );
        if let Some(file) = image(*t) {
            let _ = writeln!(s, "map_Kd {file}");
        }
        s.push('\n');
    }
    s
}

/// Appends a string of the stream format.
fn put_str(rec: &mut Vec<u8>, s: &str) {
    rec.extend_from_slice(&(s.len() as u32).to_le_bytes());
    rec.extend_from_slice(s.as_bytes());
    while rec.len() % 4 != 0 {
        rec.push(0);
    }
}

fn put_f32(rec: &mut Vec<u8>, v: f64) {
    rec.extend_from_slice(&(v as f32).to_le_bytes());
}

/// The lines, texts and lights of a stream record.
fn write_drawing(rec: &mut Vec<u8>, shape: &Shape) {
    let color = |rec: &mut Vec<u8>, c: Option<Color>| {
        for v in c.map_or([-1.0f32; 4], |c| [c.r, c.g, c.b, c.a]) {
            rec.extend_from_slice(&v.to_le_bytes());
        }
    };
    let opt = |rec: &mut Vec<u8>, v: Option<f64>| put_f32(rec, v.unwrap_or(-1.0));
    let vec3 = |rec: &mut Vec<u8>, v: Vec3| {
        for x in [v.x, v.y, v.z] {
            put_f32(rec, x);
        }
    };
    rec.extend_from_slice(&(shape.lines.len() as u32).to_le_bytes());
    for l in &shape.lines {
        rec.extend_from_slice(&l.item.to_le_bytes());
        color(rec, l.color);
        rec.extend_from_slice(&(l.points.len() as u32).to_le_bytes());
        for p in &l.points {
            vec3(rec, *p);
        }
    }
    rec.extend_from_slice(&(shape.texts.len() as u32).to_le_bytes());
    for t in &shape.texts {
        rec.extend_from_slice(&t.item.to_le_bytes());
        color(rec, t.color);
        for v in t.placement.to_columns() {
            put_f32(rec, v);
        }
        opt(rec, t.size);
        opt(rec, t.extent.map(|e| e[0]));
        opt(rec, t.extent.map(|e| e[1]));
        rec.extend_from_slice(&t.path.code().to_le_bytes());
        put_str(rec, &t.literal);
        put_str(rec, t.alignment.as_deref().unwrap_or(""));
        put_str(rec, t.font.as_deref().unwrap_or(""));
    }
    rec.extend_from_slice(&(shape.lights.len() as u32).to_le_bytes());
    for l in &shape.lights {
        rec.extend_from_slice(&l.item.to_le_bytes());
        rec.extend_from_slice(&l.kind.code().to_le_bytes());
        for v in [l.color.r, l.color.g, l.color.b] {
            rec.extend_from_slice(&v.to_le_bytes());
        }
        opt(rec, l.intensity);
        opt(rec, l.ambient_intensity);
        vec3(rec, l.position);
        vec3(rec, l.direction);
        opt(rec, l.radius);
        for a in l.attenuation {
            put_f32(rec, a);
        }
        opt(rec, l.spread_angle);
        opt(rec, l.beam_width_angle);
        opt(rec, l.concentration);
        opt(rec, l.luminous_flux);
        opt(rec, l.colour_temperature);
        put_str(rec, &l.name);
    }
}

/// The colour of a line in exports.
pub fn line_color(l: &crate::drawing::Line) -> Color {
    l.color.unwrap_or(DEFAULT_LINE_COLOR)
}

/// The colour of a piece in exports: white under a texture without one.
fn piece_color(p: &crate::solid::Piece) -> Color {
    match (p.color, p.texture) {
        (Some(c), _) => c,
        (None, Some(_)) => Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
        (None, None) => DEFAULT_COLOR,
    }
}

/// `t<texture>_c_rrggbbaa`.
pub fn textured_material_name(c: Color, texture: u64) -> String {
    format!("t{texture}_{}", material_name(c))
}

/// `c_rrggbbaa`.
pub fn material_name(c: Color) -> String {
    let b = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("c_{:02x}{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b), b(c.a))
}

/// A glTF matrix (16 numbers by column).
fn matrix(t: &Transform) -> String {
    t.to_columns()
        .iter()
        .map(|v| fmt_f64(*v))
        .collect::<Vec<_>>()
        .join(",")
}

/// The KHR_lights_punctual light of a light source (ambient lights have
/// none). Intensities are the file's: a ratio for most sources, the
/// luminous flux over 4π (candela) for goniometric ones.
fn gltf_light(l: &crate::drawing::Light) -> Option<String> {
    use crate::drawing::LightKind;
    let c = l.color;
    let color = format!("\"color\":[{},{},{}]", c.r, c.g, c.b);
    let intensity = match (l.kind, l.luminous_flux) {
        (LightKind::Goniometric, Some(f)) => f / (4.0 * std::f64::consts::PI),
        _ => l.intensity.unwrap_or(1.0),
    };
    let name = if l.name.is_empty() {
        String::new()
    } else {
        format!("\"name\":{},", json_string(&l.name))
    };
    let range = l
        .radius
        .filter(|r| *r > 0.0)
        .map_or(String::new(), |r| format!(",\"range\":{}", fmt_f64(r)));
    let kind = match l.kind {
        LightKind::Ambient => return None,
        LightKind::Directional => "\"type\":\"directional\"".to_string(),
        LightKind::Positional | LightKind::Goniometric => format!("\"type\":\"point\"{range}"),
        LightKind::Spot => {
            let half = std::f64::consts::FRAC_PI_2;
            let outer = l
                .spread_angle
                .filter(|a| *a > 0.0)
                .unwrap_or(half / 2.0)
                .min(half);
            let inner = l.beam_width_angle.unwrap_or(0.0).clamp(0.0, outer * 0.999);
            format!(
                "\"type\":\"spot\"{range},\"spot\":{{\"innerConeAngle\":{},\"outerConeAngle\":{}}}",
                fmt_f64(inner),
                fmt_f64(outer)
            )
        }
    };
    Some(format!(
        "{{{name}{color},\"intensity\":{},{kind}}}",
        fmt_f64(intensity.max(0.0))
    ))
}

fn fmt_f64(v: f64) -> String {
    if v.is_finite() {
        format!("{v}")
    } else {
        "0".into()
    }
}

fn json_string(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for ch in s.chars() {
        match ch {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}
