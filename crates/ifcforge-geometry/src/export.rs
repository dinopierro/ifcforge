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

/// What an export did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExportSummary {
    /// Products with a body representation.
    pub products: usize,
    pub triangles: usize,
    /// Problems with single items or products (the rest is written).
    pub errors: Vec<GeomError>,
    /// The distinct colours used by pieces without a texture.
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
    /// - `u32` errors; per error: `u64` instance (`u64::MAX`: none), `u32`
    ///   byte length, the UTF-8 message, zero bytes to a multiple of 4.
    ///
    /// Every record is a multiple of 4 bytes long.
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
                    errors: vec![e],
                    repairs: Vec::new(),
                },
            };
            s.products += 1;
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
            rec.extend_from_slice(&(shape.errors.len() as u32).to_le_bytes());
            for e in &shape.errors {
                rec.extend_from_slice(&e.instance.unwrap_or(u64::MAX).to_le_bytes());
                let msg = e.message.as_bytes();
                rec.extend_from_slice(&(msg.len() as u32).to_le_bytes());
                rec.extend_from_slice(msg);
                while rec.len() % 4 != 0 {
                    rec.push(0);
                }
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
        let mut materials: HashMap<([u32; 4], Option<usize>), usize> = HashMap::new();
        let mut material_list: Vec<(Color, Option<usize>)> = Vec::new();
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
                let mat = *materials.entry((key, tex)).or_insert_with(|| {
                    material_list.push((c, tex));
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
            if prims.is_empty() {
                return Ok(());
            }
            let (entity, gid) = self.label(shape.product);
            let _ = write!(meshes, "{}{{\"primitives\":[{prims}]}}", if meshes.is_empty() { "" } else { "," });
            let mut m = shape.placement;
            m.t -= origin;
            let cols = m.to_columns();
            let _ = write!(
                nodes,
                ",{{\"name\":{},\"mesh\":{},\"matrix\":[{}],\"extras\":{{\"id\":{},\"entity\":{},\"globalId\":{}}}}}",
                json_string(&if gid.is_empty() { format!("{entity} #{}", shape.product) } else { gid.clone() }),
                n_meshes,
                cols.iter().map(|v| fmt_f64(*v)).collect::<Vec<_>>().join(","),
                shape.product,
                json_string(&entity),
                json_string(&gid)
            );
            n_meshes += 1;
            n_nodes += 1;
            let _ = write!(child_ids, "{}{}", if child_ids.is_empty() { "" } else { "," }, n_nodes);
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
        let mats: Vec<String> = material_list
            .iter()
            .map(|(c, tex)| {
                format!(
                    "{{\"pbrMetallicRoughness\":{{\"baseColorFactor\":[{},{},{},{}],{}\"metallicFactor\":0,\"roughnessFactor\":1}},\"doubleSided\":true{}}}",
                    c.r,
                    c.g,
                    c.b,
                    c.a,
                    tex.map_or(String::new(), |t| format!("\"baseColorTexture\":{{\"index\":{t}}},")),
                    if c.a < 1.0 { ",\"alphaMode\":\"BLEND\"" } else { "" }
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
pub const STREAM_VERSION: u32 = 2;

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
