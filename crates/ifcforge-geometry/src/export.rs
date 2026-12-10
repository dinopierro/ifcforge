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
    /// The distinct colours used.
    pub colors: Vec<Color>,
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
                        let c = p.color.unwrap_or(DEFAULT_COLOR);
                        if !s.colors.contains(&c) {
                            s.colors.push(c);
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
        header.extend_from_slice(&1u32.to_le_bytes());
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
                rec.extend_from_slice(&(mesh.positions.len() as u32).to_le_bytes());
                rec.extend_from_slice(&(mesh.triangles.len() as u32).to_le_bytes());
                for p in &mesh.positions {
                    for v in [p.x, p.y, p.z] {
                        rec.extend_from_slice(&(v as f32).to_le_bytes());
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
        let mut line = String::new();
        let summary = self.for_each_shape(progress, |shape| {
            let (entity, gid) = self.label(shape.product);
            writeln!(out, "o {entity}_{} {gid}", shape.product)?;
            for p in &shape.pieces {
                let mut mesh = p.mesh.clone();
                mesh.compact();
                writeln!(
                    out,
                    "usemtl {}",
                    material_name(p.color.unwrap_or(DEFAULT_COLOR))
                )?;
                for v in &mesh.positions {
                    let w = shape.placement.point(*v);
                    line.clear();
                    let _ = writeln!(line, "v {} {} {}", w.x, w.y, w.z);
                    out.write_all(line.as_bytes())?;
                }
                for t in &mesh.triangles {
                    line.clear();
                    let _ = writeln!(
                        line,
                        "f {} {} {}",
                        t[0] as usize + base,
                        t[1] as usize + base,
                        t[2] as usize + base
                    );
                    out.write_all(line.as_bytes())?;
                }
                base += mesh.positions.len();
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
        let mut materials: HashMap<[u32; 4], usize> = HashMap::new();
        let mut material_list: Vec<Color> = Vec::new();
        let (mut n_nodes, mut n_meshes, mut n_acc) = (0usize, 0usize, 0usize);
        let mut child_ids = String::new();
        let mut buf: Vec<u8> = Vec::new();
        let summary = self.for_each_shape(progress, |shape| {
            // Pieces grouped by colour, as primitives of one mesh.
            let mut groups: Vec<(Color, crate::mesh::Mesh)> = Vec::new();
            for p in &shape.pieces {
                let c = p.color.unwrap_or(DEFAULT_COLOR);
                match groups.iter_mut().find(|g| g.0 == c) {
                    Some(g) => g.1.append(&p.mesh),
                    None => groups.push((c, p.mesh.clone())),
                }
            }
            let mut prims = String::new();
            for (c, mut mesh) in groups {
                mesh.compact();
                if mesh.triangles.is_empty() {
                    continue;
                }
                let key = [c.r.to_bits(), c.g.to_bits(), c.b.to_bits(), c.a.to_bits()];
                let mat = *materials.entry(key).or_insert_with(|| {
                    material_list.push(c);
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
                for t in &mesh.triangles {
                    for i in t {
                        buf.extend_from_slice(&i.to_le_bytes());
                    }
                }
                let idx_len = buf.len() - pos_len;
                scratch.write_all(&buf)?;
                let sep = |s: &String| if s.is_empty() { "" } else { "," };
                let _ = write!(
                    views,
                    "{}{{\"buffer\":0,\"byteOffset\":{},\"byteLength\":{},\"target\":34962}},{{\"buffer\":0,\"byteOffset\":{},\"byteLength\":{},\"target\":34963}}",
                    sep(&views),
                    bin_len,
                    pos_len,
                    bin_len + pos_len as u64,
                    idx_len
                );
                bin_len += buf.len() as u64;
                let view = n_acc; // two views per primitive, like accessors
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
                    view + 1,
                    mesh.triangles.len() * 3
                );
                let _ = write!(
                    prims,
                    "{}{{\"attributes\":{{\"POSITION\":{}}},\"indices\":{},\"material\":{}}}",
                    sep(&prims),
                    n_acc,
                    n_acc + 1,
                    mat
                );
                n_acc += 2;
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
            .map(|c| {
                format!(
                    "{{\"pbrMetallicRoughness\":{{\"baseColorFactor\":[{},{},{},{}],\"metallicFactor\":0,\"roughnessFactor\":1}},\"doubleSided\":true{}}}",
                    c.r,
                    c.g,
                    c.b,
                    c.a,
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

/// The material library of the colours an OBJ export can use.
pub fn obj_materials(colors: &[Color]) -> String {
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
    s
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
