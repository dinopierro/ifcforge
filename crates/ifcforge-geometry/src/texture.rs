// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Textures: their images (`IfcBlobTexture`, `IfcImageTexture`,
//! `IfcPixelTexture`) and the texture coordinates of meshes, from texture
//! maps (`IfcIndexedTriangleTextureMap`, `IfcIndexedPolygonalTextureMap`,
//! `IfcTextureMap`), from a generator (`IfcTextureCoordinateGenerator`), or,
//! for a textured style without coordinates, projected along the axis
//! nearest each face's normal (a metre to a repeat).
//!
//! Coordinates are (s, t) with t up, as in IFC (ISO/IEC 19775 conventions).

use std::collections::HashMap;

use crate::access::{Inst, list, number, reference, text};
use crate::math::{Aabb, Vec2, Vec3, v2};
use crate::mesh::Mesh;
use crate::{Engine, GeomError};

/// The image of a texture, ready to embed.
#[derive(Debug, Clone, PartialEq)]
pub struct Texture {
    /// The `IfcSurfaceTexture`.
    pub id: u64,
    /// `image/png` or `image/jpeg` (the formats glTF and browsers read).
    pub mime: &'static str,
    pub data: Vec<u8>,
    /// Whether the image repeats along s and t (else it is clamped).
    pub repeat_s: bool,
    pub repeat_t: bool,
}

impl Texture {
    /// The usual file extension of the image.
    pub fn extension(&self) -> &'static str {
        if self.mime == "image/jpeg" {
            "jpg"
        } else {
            "png"
        }
    }
}

/// Where textures and their coordinates are found (one pass over the file).
#[derive(Debug, Default)]
pub(crate) struct TextureIndex {
    /// Texture map by the face set or face it maps.
    maps: HashMap<u64, u64>,
    /// Texture coordinate generator by texture.
    generators: HashMap<u64, u64>,
    /// First texture of the style of a representation item.
    styled: HashMap<u64, u64>,
}

impl Engine<'_> {
    fn with_textures<T>(&self, f: impl FnOnce(&TextureIndex) -> T) -> T {
        if self.textures.borrow().is_none() {
            let index = self.read_textures();
            *self.textures.borrow_mut() = Some(index);
        }
        let b = self.textures.borrow();
        f(b.as_ref().expect("built above"))
    }

    fn read_textures(&self) -> TextureIndex {
        let r = &self.r;
        let m = r.model;
        let mut ix = TextureIndex::default();
        let ids = |e: &str| m.instances_of(e, true).unwrap_or_default();
        for id in ids("IfcTextureCoordinate") {
            let Ok(tc) = r.inst(id) else { continue };
            if r.has_attr(&tc, "MappedTo")
                && let Some(to) = reference(r.attr(&tc, "MappedTo"))
            {
                ix.maps.entry(to).or_insert(id);
            }
            if r.is(&tc, "IfcTextureCoordinateGenerator") {
                for t in list(r.attr(&tc, "Maps")).iter().filter_map(reference) {
                    ix.generators.entry(t).or_insert(id);
                }
            }
        }
        // Styles with textures, through the styled items that use them.
        let mut by_style: HashMap<u64, Option<u64>> = HashMap::new();
        for id in ids("IfcStyledItem") {
            let Ok(si) = r.inst(id) else { continue };
            let Some(target) = reference(r.attr(&si, "Item")) else {
                continue;
            };
            let mut todo: Vec<u64> = list(r.attr(&si, "Styles"))
                .iter()
                .filter_map(reference)
                .collect();
            let mut seen = 0;
            while let Some(s) = todo.pop() {
                seen += 1;
                if seen > 64 {
                    break;
                }
                if let Some(t) = by_style.get(&s) {
                    if let Some(t) = t {
                        ix.styled.entry(target).or_insert(*t);
                    }
                    continue;
                }
                let Ok(st) = r.inst(s) else { continue };
                if r.is(&st, "IfcSurfaceStyleWithTextures") {
                    let t = list(r.attr(&st, "Textures")).iter().find_map(reference);
                    by_style.insert(s, t);
                    if let Some(t) = t {
                        ix.styled.entry(target).or_insert(t);
                    }
                } else if r.is(&st, "IfcPresentationStyleAssignment")
                    || r.is(&st, "IfcSurfaceStyle")
                {
                    todo.extend(list(r.attr(&st, "Styles")).iter().filter_map(reference));
                }
            }
        }
        ix
    }

    /// The texture of the style of a representation item, if any.
    pub fn item_texture(&self, item: u64) -> Option<u64> {
        self.with_textures(|ix| ix.styled.get(&item).copied())
    }

    /// The texture map of a face set or a face, if any.
    pub(crate) fn texture_map(&self, target: u64) -> Option<u64> {
        self.with_textures(|ix| ix.maps.get(&target).copied())
    }

    /// The first texture a texture map maps.
    fn map_texture(&self, map: &Inst) -> Option<u64> {
        list(self.r.attr(map, "Maps")).iter().find_map(reference)
    }

    /// The texture coordinates of a texture vertex list.
    fn tex_coords(&self, map: &Inst) -> Result<Vec<Vec2>, GeomError> {
        let r = &self.r;
        let l = r.need_inst(map, "TexCoords")?;
        Ok(list(r.attr(&l, "TexCoordsList"))
            .iter()
            .map(|c| {
                let c = list(c);
                let n = |i: usize| c.get(i).and_then(number).unwrap_or(0.0);
                v2(n(0), n(1))
            })
            .collect())
    }

    /// A face set with a texture map: its mesh with texture coordinates,
    /// and the texture.
    pub(crate) fn textured_face_set(
        &self,
        inst: &Inst,
        map_id: u64,
        positions: &[Vec3],
    ) -> Result<(Mesh, Option<u64>), GeomError> {
        let r = &self.r;
        let map = r.inst(map_id)?;
        let tc = self.tex_coords(&map)?;
        let indices = |v: &ifcforge_model::Value| -> Vec<usize> {
            list(v)
                .iter()
                .filter_map(number)
                .map(|i| i as usize)
                .collect()
        };
        let at = |v: &[Vec3], i: usize| -> Result<Vec3, GeomError> {
            v.get(i.wrapping_sub(1))
                .copied()
                .ok_or_else(|| GeomError::at(inst.id, "a face index is outside the coordinates"))
        };
        let uv_at = |i: usize| tc.get(i.wrapping_sub(1)).copied().unwrap_or_default();
        let mut m = Mesh::default();
        if r.is(inst, "IfcTriangulatedFaceSet") {
            let tri = list(r.attr(inst, "CoordIndex"));
            let tex: Vec<Vec<usize>> = if r.has_attr(&map, "TexCoordIndex") {
                list(r.attr(&map, "TexCoordIndex"))
                    .iter()
                    .map(indices)
                    .collect()
            } else {
                Vec::new()
            };
            for (k, t) in tri.iter().enumerate() {
                let c = indices(t);
                if c.len() != 3 {
                    return Err(GeomError::at(inst.id, "a triangle has not three corners"));
                }
                // Without TexCoordIndex, the coordinate indices apply.
                let ti = tex.get(k).filter(|x| x.len() == 3).unwrap_or(&c);
                let base = m.positions.len() as u32;
                for j in 0..3 {
                    m.positions.push(at(positions, c[j])?);
                    m.uv.push(uv_at(ti[j]));
                }
                m.triangles.push([base, base + 1, base + 2]);
            }
        } else {
            // Per face: its corner indices into the texture coordinates.
            let mut by_face: HashMap<u64, (Vec<usize>, Vec<Vec<usize>>)> = HashMap::new();
            for ti in r.insts(&map, "TexCoordIndices")? {
                let Some(f) = reference(r.attr(&ti, "TexCoordsOf")) else {
                    continue;
                };
                let inner = if r.has_attr(&ti, "InnerTexCoordIndices") {
                    list(r.attr(&ti, "InnerTexCoordIndices"))
                        .iter()
                        .map(indices)
                        .collect()
                } else {
                    Vec::new()
                };
                by_face.insert(f, (indices(r.attr(&ti, "TexCoordIndex")), inner));
            }
            for f in r.insts(inst, "Faces")? {
                let ci = indices(r.attr(&f, "CoordIndex"));
                let outer: Vec<Vec3> = ci
                    .iter()
                    .map(|&i| at(positions, i))
                    .collect::<Result<_, _>>()?;
                let mut holes = Vec::new();
                let mut hole_idx = Vec::new();
                if r.has_attr(&f, "InnerCoordIndices") {
                    for h in list(r.attr(&f, "InnerCoordIndices")) {
                        let hi = indices(h);
                        holes.push(
                            hi.iter()
                                .map(|&i| at(positions, i))
                                .collect::<Result<Vec<_>, _>>()?,
                        );
                        hole_idx.push(hi);
                    }
                }
                let (to, ti) = by_face.get(&f.id).cloned().unwrap_or_default();
                let mut uv: Vec<Vec2> = (0..outer.len())
                    .map(|k| to.get(k).map_or(Vec2::default(), |&i| uv_at(i)))
                    .collect();
                for (h, pts) in holes.iter().enumerate() {
                    if pts.len() < 3 {
                        continue;
                    }
                    let t = ti.get(h);
                    uv.extend((0..pts.len()).map(|k| {
                        t.and_then(|t| t.get(k))
                            .map_or(Vec2::default(), |&i| uv_at(i))
                    }));
                }
                m.add_polygon_uv(&outer, &holes, &uv);
            }
        }
        m.compact();
        Ok((m, self.map_texture(&map)))
    }

    /// The texture coordinates of the corners of a face with an
    /// `IfcTextureMap` (one per vertex of its outer bound, in order), and
    /// the texture; `corners` are matched to those vertices.
    pub(crate) fn face_uv(
        &self,
        face: &Inst,
        corners: &[Vec3],
    ) -> Option<(Vec<Vec2>, Option<u64>)> {
        let r = &self.r;
        let map = r.inst(self.texture_map(face.id)?).ok()?;
        let tv: Vec<Vec2> = r
            .insts(&map, "Vertices")
            .ok()?
            .iter()
            .map(|v| {
                let c = list(r.attr(v, "Coordinates"));
                let n = |i: usize| c.get(i).and_then(number).unwrap_or(0.0);
                v2(n(0), n(1))
            })
            .collect();
        // The vertices of the outer bound as written.
        let bound = r
            .insts(face, "Bounds")
            .ok()?
            .into_iter()
            .find(|b| r.is(b, "IfcFaceOuterBound"))
            .or_else(|| r.insts(face, "Bounds").ok()?.into_iter().next())?;
        let lp = r.need_inst(&bound, "Bound").ok()?;
        let pts: Vec<Vec3> = if r.is(&lp, "IfcPolyLoop") {
            r.insts(&lp, "Polygon")
                .ok()?
                .iter()
                .filter_map(|p| self.point(p).ok())
                .collect()
        } else {
            self.edge_loop(&lp).ok()?
        };
        let uv = corners
            .iter()
            .map(|c| {
                (0..pts.len().min(tv.len()))
                    .min_by(|&a, &b| (pts[a] - *c).length().total_cmp(&(pts[b] - *c).length()))
                    .map_or(Vec2::default(), |k| tv[k])
            })
            .collect();
        Some((uv, self.map_texture(&map)))
    }

    /// Gives `m` texture coordinates for `texture` if it has none: from
    /// the texture's coordinate generator, or projected along the axis
    /// nearest each face's normal.
    pub(crate) fn generate_uv(&self, m: &mut Mesh, texture: u64) {
        if !m.uv.is_empty() || m.triangles.is_empty() {
            return;
        }
        let r = &self.r;
        let mode = self
            .with_textures(|ix| ix.generators.get(&texture).copied())
            .and_then(|g| r.inst(g).ok())
            .and_then(|g| text(r.attr(&g, "Mode")).map(str::to_ascii_uppercase));
        match mode.as_deref() {
            Some("COORD") | Some("COORD-EYE") => {
                m.uv = m.positions.iter().map(|p| v2(p.x, p.y)).collect();
            }
            Some(s) if s.starts_with("SPHERE") => {
                let c = m.bounds().center();
                m.uv = m
                    .positions
                    .iter()
                    .map(|p| {
                        let d = *p - c;
                        let len = d.length().max(1e-12);
                        v2(
                            d.y.atan2(d.x) / std::f64::consts::TAU + 0.5,
                            (d.z / len).clamp(-1.0, 1.0).asin() / std::f64::consts::PI + 0.5,
                        )
                    })
                    .collect();
            }
            _ => {
                // Each triangle projected on the coordinate plane nearest
                // to it: corners shared by faces facing different ways
                // take each face's own coordinates.
                let mut out = Mesh::default();
                for t in &m.triangles {
                    let [a, b, c] = t.map(|i| m.positions[i as usize]);
                    let n = (b - a).cross(c - a);
                    let (x, y, z) = (n.x.abs(), n.y.abs(), n.z.abs());
                    let proj = |p: Vec3| {
                        if z >= x && z >= y {
                            v2(if n.z >= 0.0 { p.x } else { -p.x }, p.y)
                        } else if x >= y {
                            v2(if n.x >= 0.0 { p.y } else { -p.y }, p.z)
                        } else {
                            v2(if n.y >= 0.0 { -p.x } else { p.x }, p.z)
                        }
                    };
                    let base = out.positions.len() as u32;
                    for p in [a, b, c] {
                        out.positions.push(p);
                        out.uv.push(proj(p));
                    }
                    out.triangles.push([base, base + 1, base + 2]);
                }
                out.compact();
                *m = out;
            }
        }
    }

    /// Applies the texture's `TextureTransform` to the coordinates of `m`.
    pub(crate) fn transform_uv(&self, m: &mut Mesh, texture: u64) {
        let r = &self.r;
        let Ok(t) = r.inst(texture) else { return };
        let Ok(Some(op)) = r.attr_inst(&t, "TextureTransform") else {
            return;
        };
        let Ok(mut tr) = self.transformation_operator(&op) else {
            return;
        };
        // Parameters, not lengths: the origin without the length unit.
        tr.t = tr.t * (1.0 / self.units.length);
        for q in &mut m.uv {
            let p = tr.point(q.to3(0.0));
            *q = v2(p.x, p.y);
        }
    }

    /// Whether a texture repeats along s and t (`None`: not a texture).
    pub fn texture_repeat(&self, id: u64) -> Option<(bool, bool)> {
        let r = &self.r;
        let t = r.inst(id).ok()?;
        if !r.is(&t, "IfcSurfaceTexture") {
            return None;
        }
        let repeat = |n: &str| crate::access::boolean(r.attr(&t, n)).unwrap_or(true);
        Some((repeat("RepeatS"), repeat("RepeatT")))
    }

    /// The image of a texture (`IfcSurfaceTexture`), if it can be read:
    /// a PNG or JPEG blob, an image file next to the model (when
    /// `Options::texture_dir` is set), or pixels (written as PNG).
    pub fn texture(&self, id: u64) -> Option<Texture> {
        let r = &self.r;
        let t = r.inst(id).ok()?;
        let repeat = |n: &str| crate::access::boolean(r.attr(&t, n)).unwrap_or(true);
        let (mime, data) = if r.is(&t, "IfcBlobTexture") {
            embeddable(binary(r.attr(&t, "RasterCode"))?)?
        } else if r.is(&t, "IfcImageTexture") {
            let url = text(r.attr(&t, "URLReference"))?;
            embeddable(self.read_image(url)?)?
        } else if r.is(&t, "IfcPixelTexture") {
            let n = |a: &str| number(r.attr(&t, a)).map(|v| v as usize);
            let (w, h, c) = (n("Width")?, n("Height")?, n("ColourComponents")?);
            if w == 0 || h == 0 || !(1..=4).contains(&c) || w.checked_mul(h)? > 1 << 26 {
                return None;
            }
            let px = list(r.attr(&t, "Pixel"));
            if px.len() != w * h {
                return None;
            }
            let mut raw = Vec::with_capacity(w * h * c);
            for p in px {
                let b = binary(p)?;
                // Right-aligned: the last `c` bytes.
                let mut v = vec![0u8; c];
                let k = b.len().min(c);
                v[c - k..].copy_from_slice(&b[b.len() - k..]);
                raw.extend(v);
            }
            // IFC rows go up from the bottom; PNG rows go down.
            let row = w * c;
            let mut flipped = Vec::with_capacity(raw.len());
            for y in (0..h).rev() {
                flipped.extend_from_slice(&raw[y * row..(y + 1) * row]);
            }
            ("image/png", png(w as u32, h as u32, c as u8, &flipped))
        } else {
            return None;
        };
        Some(Texture {
            id,
            mime,
            data,
            repeat_s: repeat("RepeatS"),
            repeat_t: repeat("RepeatT"),
        })
    }

    fn read_image(&self, url: &str) -> Option<Vec<u8>> {
        let dir = self.options.texture_dir.as_ref()?;
        let path = url.strip_prefix("file://").unwrap_or(url);
        if path.contains("://") {
            return None;
        }
        let p = std::path::Path::new(path);
        let full = if p.is_absolute() {
            p.to_path_buf()
        } else {
            dir.join(p)
        };
        let meta = std::fs::metadata(&full).ok()?;
        if !meta.is_file() || meta.len() > 256 << 20 {
            return None;
        }
        std::fs::read(full).ok()
    }
}

/// The bytes of a binary value (whole bytes, right-aligned).
fn binary(v: &ifcforge_model::Value) -> Option<Vec<u8>> {
    match v {
        ifcforge_model::Value::Binary(b) => Some(b.bytes.clone()),
        ifcforge_model::Value::Typed(_, inner) => binary(inner),
        _ => None,
    }
}

/// The image as PNG or JPEG: those as they are, BMP and GIF converted to
/// PNG; `None` for other formats.
fn embeddable(data: Vec<u8>) -> Option<(&'static str, Vec<u8>)> {
    if let Some(mime) = sniff(&data) {
        return Some((mime, data));
    }
    let img = crate::image::bmp(&data).or_else(|| crate::image::gif(&data))?;
    Some(("image/png", img.to_png()))
}

/// The type of an image from its first bytes: PNG and JPEG only.
fn sniff(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if data.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else {
        None
    }
}

/// A PNG image of 8-bit pixels with `channels` components (grey, grey and
/// alpha, RGB, RGBA), rows from the top.
pub fn png(width: u32, height: u32, channels: u8, pixels: &[u8]) -> Vec<u8> {
    use ifcforge_step::deflate::{Level, deflate};
    use ifcforge_step::inflate::crc32;
    let colour_type = match channels {
        1 => 0u8,
        2 => 4,
        3 => 2,
        _ => 6,
    };
    let row = width as usize * channels as usize;
    // Filter type 0 (none) before each row.
    let mut raw = Vec::with_capacity((row + 1) * height as usize);
    for y in 0..height as usize {
        raw.push(0);
        raw.extend_from_slice(&pixels[y * row..(y + 1) * row]);
    }
    // zlib: header, DEFLATE data, Adler-32.
    let mut z = vec![0x78, 0x9c];
    z.extend(deflate(&raw, Level::DEFAULT));
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let crc = crc32(crc32(0, kind), data);
        out.extend_from_slice(&crc.to_be_bytes());
    };
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, colour_type, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

/// Texture coordinates for the corners of `out`, from the triangle of `src`
/// (with coordinates) nearest each triangle of `out` (barycentric, so a
/// cut face keeps the image where it was). The corners of `out` are
/// unshared first, as two faces may meet with different coordinates.
pub(crate) fn carry_uv(src: &Mesh, out: &mut Mesh) {
    if src.uv.len() != src.positions.len() || src.triangles.is_empty() || out.triangles.is_empty() {
        return;
    }
    // A uniform grid of the source triangles by their boxes.
    let b = src.bounds();
    let n = (src.triangles.len() as f64).cbrt().ceil().clamp(1.0, 64.0) as usize;
    let size = b.size();
    let cell = |p: Vec3| -> usize {
        let f = |v: f64, lo: f64, s: f64| {
            if s > 0.0 {
                (((v - lo) / s) * n as f64)
                    .floor()
                    .clamp(0.0, (n - 1) as f64) as usize
            } else {
                0
            }
        };
        let i = [
            f(p.x, b.min.x, size.x),
            f(p.y, b.min.y, size.y),
            f(p.z, b.min.z, size.z),
        ];
        (i[0] * n + i[1]) * n + i[2]
    };
    let mut grid: Vec<Vec<u32>> = vec![Vec::new(); n * n * n];
    for (ti, t) in src.triangles.iter().enumerate() {
        let mut tb = Aabb::EMPTY;
        t.iter().for_each(|&i| tb.add(src.positions[i as usize]));
        let (lo, hi) = (cell(tb.min), cell(tb.max));
        let (lx, ly, lz) = (lo / (n * n), (lo / n) % n, lo % n);
        let (hx, hy, hz) = (hi / (n * n), (hi / n) % n, hi % n);
        for x in lx..=hx {
            for y in ly..=hy {
                for z in lz..=hz {
                    grid[(x * n + y) * n + z].push(ti as u32);
                }
            }
        }
    }
    let nearest = |p: Vec3| -> Option<usize> {
        let c = cell(p);
        let (cx, cy, cz) = ((c / (n * n)) as i64, ((c / n) % n) as i64, (c % n) as i64);
        let mut best: Option<(f64, usize)> = None;
        for ring in 0..n as i64 {
            for x in cx - ring..=cx + ring {
                for y in cy - ring..=cy + ring {
                    for z in cz - ring..=cz + ring {
                        let on = (x - cx).abs() == ring
                            || (y - cy).abs() == ring
                            || (z - cz).abs() == ring;
                        if !on
                            || x < 0
                            || y < 0
                            || z < 0
                            || x >= n as i64
                            || y >= n as i64
                            || z >= n as i64
                        {
                            continue;
                        }
                        for &ti in &grid[((x as usize) * n + y as usize) * n + z as usize] {
                            let [a, bb, cc] =
                                src.triangles[ti as usize].map(|i| src.positions[i as usize]);
                            let d = point_triangle(p, a, bb, cc);
                            if best.is_none_or(|(bd, _)| d < bd) {
                                best = Some((d, ti as usize));
                            }
                        }
                    }
                }
            }
            if best.is_some() {
                // One more ring can hold a nearer triangle only past this
                // cell's size; good enough for texture coordinates.
                break;
            }
        }
        best.map(|b| b.1)
    };
    let mut res = Mesh::default();
    for t in &out.triangles {
        let [a, b2, c] = t.map(|i| out.positions[i as usize]);
        let centre = (a + b2 + c) * (1.0 / 3.0);
        let base = res.positions.len() as u32;
        let src_t = nearest(centre).map(|k| src.triangles[k]);
        for p in [a, b2, c] {
            res.positions.push(p);
            res.uv.push(match src_t {
                Some(st) => {
                    let [pa, pb, pc] = st.map(|i| src.positions[i as usize]);
                    let [ua, ub, uc] = st.map(|i| src.uv[i as usize]);
                    let (w0, w1, w2) = barycentric(p, pa, pb, pc);
                    ua * w0 + ub * w1 + uc * w2
                }
                None => Vec2::default(),
            });
        }
        res.triangles.push([base, base + 1, base + 2]);
    }
    res.compact();
    *out = res;
}

/// Barycentric weights of the projection of `p` on the plane of a triangle.
fn barycentric(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> (f64, f64, f64) {
    let (v0, v1, v2) = (b - a, c - a, p - a);
    let (d00, d01, d11) = (v0.dot(v0), v0.dot(v1), v1.dot(v1));
    let (d20, d21) = (v2.dot(v0), v2.dot(v1));
    let den = d00 * d11 - d01 * d01;
    if den.abs() < 1e-300 {
        return (1.0, 0.0, 0.0);
    }
    let v = (d11 * d20 - d01 * d21) / den;
    let w = (d00 * d21 - d01 * d20) / den;
    (1.0 - v - w, v, w)
}

/// The distance from `p` to a triangle.
fn point_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> f64 {
    let (u, v, w) = barycentric(p, a, b, c);
    if u >= 0.0 && v >= 0.0 && w >= 0.0 {
        return (p - (a * u + b * v + c * w)).length();
    }
    let seg = |s: Vec3, e: Vec3| {
        let d = e - s;
        let l = d.length_squared();
        let f = if l > 0.0 {
            ((p - s).dot(d) / l).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (p - (s + d * f)).length()
    };
    seg(a, b).min(seg(b, c)).min(seg(c, a))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::v3;

    #[test]
    fn png_is_well_formed() {
        let p = png(2, 1, 3, &[255, 0, 0, 0, 0, 255]);
        assert!(p.starts_with(b"\x89PNG\r\n\x1a\n"));
        // The IDAT data inflates back to the filtered rows.
        let len = u32::from_be_bytes(p[33..37].try_into().unwrap()) as usize;
        assert_eq!(&p[37..41], b"IDAT");
        let z = &p[41..41 + len];
        let mut src = &z[2..z.len() - 4];
        let mut raw = Vec::new();
        ifcforge_step::inflate::inflate(
            |buf| {
                let n = src.len().min(buf.len());
                buf[..n].copy_from_slice(&src[..n]);
                src = &src[n..];
                Ok(n)
            },
            |b| {
                raw.extend_from_slice(b);
                Ok(true)
            },
        )
        .unwrap();
        assert_eq!(raw, vec![0, 255, 0, 0, 0, 0, 255]);
        assert_eq!(ifcforge_step::inflate::crc32(0, b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn carried_coordinates_follow_the_source() {
        let mut src = Mesh::default();
        src.add_polygon_uv(
            &[
                v3(0.0, 0.0, 0.0),
                v3(2.0, 0.0, 0.0),
                v3(2.0, 2.0, 0.0),
                v3(0.0, 2.0, 0.0),
            ],
            &[],
            &[v2(0.0, 0.0), v2(1.0, 0.0), v2(1.0, 1.0), v2(0.0, 1.0)],
        );
        let mut out = Mesh::default();
        out.add_polygon(
            &[v3(0.0, 0.0, 0.0), v3(1.0, 0.0, 0.0), v3(1.0, 1.0, 0.0)],
            &[],
        );
        carry_uv(&src, &mut out);
        for (p, q) in out.positions.iter().zip(&out.uv) {
            assert!((q.x - p.x / 2.0).abs() < 1e-12 && (q.y - p.y / 2.0).abs() < 1e-12);
        }
    }
}
