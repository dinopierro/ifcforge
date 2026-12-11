// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Decoders of the raster formats IFC allows for textures besides PNG and
//! JPEG: BMP (uncompressed, bit fields, RLE8 and RLE4; 1 to 32 bits a
//! pixel) and GIF (87a and 89a, the first image, interlaced or not, with
//! its transparent colour). Both give 8-bit RGBA rows from the top. Malformed
//! or oversized images give `None`, never a panic.

/// The most pixels an image may have (64 MiB of RGBA).
pub const MAX_PIXELS: usize = 1 << 24;

/// An image as 8-bit RGBA, rows from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Rgba {
    fn new(width: usize, height: usize) -> Option<Rgba> {
        if width == 0 || height == 0 || width.checked_mul(height)? > MAX_PIXELS {
            return None;
        }
        Some(Rgba {
            width: width as u32,
            height: height as u32,
            pixels: vec![0; width * height * 4],
        })
    }

    fn set(&mut self, x: usize, y: usize, c: [u8; 4]) {
        let w = self.width as usize;
        if x < w && y < self.height as usize {
            let o = (y * w + x) * 4;
            self.pixels[o..o + 4].copy_from_slice(&c);
        }
    }

    /// As PNG: RGB when every pixel is opaque, else RGBA.
    pub fn to_png(&self) -> Vec<u8> {
        if self.pixels.chunks_exact(4).all(|p| p[3] == 255) {
            let rgb: Vec<u8> = self
                .pixels
                .chunks_exact(4)
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect();
            crate::texture::png(self.width, self.height, 3, &rgb)
        } else {
            crate::texture::png(self.width, self.height, 4, &self.pixels)
        }
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

// --- BMP ------------------------------------------------------------------

/// A channel of a bit-field pixel: mask, shift and largest value.
#[derive(Clone, Copy)]
struct Field {
    mask: u32,
    shift: u32,
    max: u32,
}

impl Field {
    fn new(mask: u32) -> Field {
        let shift = if mask == 0 { 0 } else { mask.trailing_zeros() };
        Field {
            mask,
            shift,
            max: if mask == 0 { 0 } else { mask >> shift },
        }
    }

    fn get(self, v: u32, absent: u8) -> u8 {
        if self.max == 0 {
            return absent;
        }
        (((v & self.mask) >> self.shift) as u64 * 255 / self.max as u64) as u8
    }
}

/// Decodes a BMP file.
pub fn bmp(b: &[u8]) -> Option<Rgba> {
    if !b.starts_with(b"BM") {
        return None;
    }
    let data_at = u32_at(b, 10)? as usize;
    let header = u32_at(b, 14)? as usize;
    let (width, height, bpp, compression) = if header == 12 {
        (
            u16_at(b, 18)? as i64,
            u16_at(b, 20)? as i64,
            u16_at(b, 24)?,
            0,
        )
    } else if header >= 40 {
        (
            u32_at(b, 18)? as i32 as i64,
            u32_at(b, 22)? as i32 as i64,
            u16_at(b, 28)?,
            u32_at(b, 30)?,
        )
    } else {
        return None;
    };
    let top_down = height < 0;
    let (w, h) = (
        width.unsigned_abs() as usize,
        height.unsigned_abs() as usize,
    );
    if width <= 0 {
        return None;
    }
    let mut img = Rgba::new(w, h)?;
    let row_of = |y: usize| if top_down { y } else { h - 1 - y };
    // Bit fields: in the header (V4, V5) or just after a 40-byte one.
    let masks =
        |n: usize| -> Option<Vec<u32>> { (0..n).map(|k| u32_at(b, 14 + 40 + 4 * k)).collect() };
    let mut palette_at = 14 + header;
    let fields = match (compression, bpp) {
        (3, _) | (6, _) => {
            let m = masks(if compression == 6 || header >= 56 {
                4
            } else {
                3
            })?;
            if header == 40 {
                palette_at += 4 * m.len();
            }
            Some([
                Field::new(m[0]),
                Field::new(m[1]),
                Field::new(m[2]),
                Field::new(m.get(3).copied().unwrap_or(0)),
            ])
        }
        (0, 16) => Some([
            Field::new(0x7c00),
            Field::new(0x03e0),
            Field::new(0x001f),
            Field::new(0),
        ]),
        (0, 32) => Some([
            Field::new(0x00ff_0000),
            Field::new(0x0000_ff00),
            Field::new(0x0000_00ff),
            Field::new(0),
        ]),
        _ => None,
    };
    // The palette of 1, 4 and 8-bit images.
    let mut palette = Vec::new();
    if bpp <= 8 {
        let entry = if header == 12 { 3 } else { 4 };
        let used = if header >= 40 {
            u32_at(b, 46)? as usize
        } else {
            0
        };
        let n = if used == 0 || used > 1 << bpp {
            1 << bpp
        } else {
            used
        };
        for k in 0..n {
            let at = palette_at + k * entry;
            let Some(c) = b.get(at..at + 3) else { break };
            palette.push([c[2], c[1], c[0], 255]);
        }
        if palette.is_empty() {
            return None;
        }
    }
    let colour = |i: usize| palette.get(i).copied().unwrap_or([0, 0, 0, 255]);
    let data = b.get(data_at..)?;
    match compression {
        1 | 2 => {
            // RLE8 (1) and RLE4 (2), bottom-up.
            let four = compression == 2;
            if (four && bpp != 4) || (!four && bpp != 8) {
                return None;
            }
            let (mut x, mut y, mut p) = (0usize, 0usize, 0usize);
            let mut put = |x: usize, y: usize, i: usize| img.set(x, row_of(y), colour(i));
            while p + 1 < data.len() && y < h {
                let (n, v) = (data[p] as usize, data[p + 1]);
                p += 2;
                if n > 0 {
                    for k in 0..n {
                        let i = if four {
                            if k % 2 == 0 { v >> 4 } else { v & 15 }
                        } else {
                            v
                        };
                        put(x, y, i as usize);
                        x += 1;
                    }
                    continue;
                }
                match v {
                    0 => {
                        x = 0;
                        y += 1;
                    }
                    1 => break,
                    2 => {
                        let d = data.get(p..p + 2)?;
                        x += d[0] as usize;
                        y += d[1] as usize;
                        p += 2;
                    }
                    n => {
                        let n = n as usize;
                        let bytes = if four { n.div_ceil(2) } else { n };
                        let run = data.get(p..p + bytes)?;
                        for k in 0..n {
                            let i = if four {
                                let c = run[k / 2];
                                if k % 2 == 0 { c >> 4 } else { c & 15 }
                            } else {
                                run[k]
                            };
                            put(x, y, i as usize);
                            x += 1;
                        }
                        p += bytes + bytes % 2;
                    }
                }
            }
        }
        0 | 3 | 6 => {
            if !matches!(bpp, 1 | 2 | 4 | 8 | 16 | 24 | 32) {
                return None;
            }
            let stride = (w * bpp as usize).div_ceil(32) * 4;
            for y in 0..h {
                let row = data.get(y * stride..y * stride + stride)?;
                for x in 0..w {
                    let c = match bpp {
                        1 | 2 | 4 | 8 => {
                            let bits = bpp as usize;
                            let at = x * bits;
                            let byte = row[at / 8];
                            let shift = 8 - bits - at % 8;
                            colour(((byte >> shift) as usize) & ((1 << bits) - 1))
                        }
                        24 => [row[x * 3 + 2], row[x * 3 + 1], row[x * 3], 255],
                        _ => {
                            let f = fields?;
                            let v = if bpp == 16 {
                                u16_at(row, x * 2)? as u32
                            } else {
                                u32_at(row, x * 4)?
                            };
                            [
                                f[0].get(v, 0),
                                f[1].get(v, 0),
                                f[2].get(v, 0),
                                f[3].get(v, 255),
                            ]
                        }
                    };
                    img.set(x, row_of(y), c);
                }
            }
        }
        _ => return None,
    }
    Some(img)
}

// --- GIF ------------------------------------------------------------------

/// Decodes the first image of a GIF file onto its logical screen
/// (transparent where the image does not cover it).
pub fn gif(b: &[u8]) -> Option<Rgba> {
    if !(b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a")) {
        return None;
    }
    let (sw, sh) = (u16_at(b, 6)? as usize, u16_at(b, 8)? as usize);
    let flags = *b.get(10)?;
    let mut p = 13;
    let table = |p: &mut usize, flags: u8| -> Option<Vec<[u8; 3]>> {
        let n = 2usize << (flags & 7);
        let t = b.get(*p..*p + 3 * n)?;
        *p += 3 * n;
        Some(t.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
    };
    let global = if flags & 0x80 != 0 {
        Some(table(&mut p, flags)?)
    } else {
        None
    };
    let mut transparent: Option<u8> = None;
    loop {
        match *b.get(p)? {
            0x21 => {
                let label = *b.get(p + 1)?;
                p += 2;
                if label == 0xf9 && *b.get(p)? >= 4 && b.get(p + 1)? & 1 != 0 {
                    transparent = Some(*b.get(p + 4)?);
                }
                // Sub-blocks to the terminator.
                loop {
                    let n = *b.get(p)? as usize;
                    p += 1 + n;
                    if n == 0 {
                        break;
                    }
                }
            }
            0x2c => {
                let (left, top) = (u16_at(b, p + 1)? as usize, u16_at(b, p + 3)? as usize);
                let (w, h) = (u16_at(b, p + 5)? as usize, u16_at(b, p + 7)? as usize);
                let f = *b.get(p + 9)?;
                p += 10;
                let local = if f & 0x80 != 0 {
                    Some(table(&mut p, f)?)
                } else {
                    None
                };
                let colours = local.or_else(|| global.clone())?;
                let min = *b.get(p)?;
                p += 1;
                let mut data = Vec::new();
                loop {
                    let n = *b.get(p)? as usize;
                    data.extend_from_slice(b.get(p + 1..p + 1 + n)?);
                    p += 1 + n;
                    if n == 0 {
                        break;
                    }
                }
                let (sw, sh) = (sw.max(1), sh.max(1));
                let mut img = Rgba::new(sw, sh)?;
                if w.checked_mul(h)? > MAX_PIXELS {
                    return None;
                }
                let indices = lzw(&data, min, w * h)?;
                // Interlaced rows come in four passes.
                let rows: Vec<usize> = if f & 0x40 != 0 {
                    [(0, 8), (4, 8), (2, 4), (1, 2)]
                        .iter()
                        .flat_map(|&(s, step)| (s..h).step_by(step))
                        .collect()
                } else {
                    (0..h).collect()
                };
                for (k, &i) in indices.iter().enumerate() {
                    let (x, y) = (k % w.max(1), rows[k / w.max(1)]);
                    if Some(i) == transparent {
                        continue;
                    }
                    let c = colours.get(i as usize).copied().unwrap_or([0, 0, 0]);
                    img.set(left + x, top + y, [c[0], c[1], c[2], 255]);
                }
                return Some(img);
            }
            _ => return None,
        }
    }
}

/// GIF's LZW: at most `limit` indices from codes of `min + 1` to 12 bits.
fn lzw(data: &[u8], min: u8, limit: usize) -> Option<Vec<u8>> {
    if !(1..=11).contains(&min) {
        return None;
    }
    let clear = 1usize << min;
    let end = clear + 1;
    // Each code: its prefix code, last byte, first byte and length.
    let mut prefix = vec![0u16; 4096];
    let mut suffix = vec![0u8; 4096];
    let mut first = vec![0u8; 4096];
    let mut len = vec![0u16; 4096];
    for c in 0..clear {
        suffix[c] = c as u8;
        first[c] = c as u8;
        len[c] = 1;
    }
    let mut out = Vec::with_capacity(limit);
    let (mut size, mut next) = (min as u32 + 1, end + 1);
    let mut prev: Option<usize> = None;
    let (mut bits, mut acc, mut at) = (0u32, 0u32, 0usize);
    let mut stack = Vec::with_capacity(4096);
    while out.len() < limit {
        while bits < size {
            let Some(&byte) = data.get(at) else {
                return Some(pad(out, limit));
            };
            acc |= (byte as u32) << bits;
            bits += 8;
            at += 1;
        }
        let code = (acc & ((1 << size) - 1)) as usize;
        acc >>= size;
        bits -= size;
        if code == clear {
            size = min as u32 + 1;
            next = end + 1;
            prev = None;
            continue;
        }
        if code == end {
            break;
        }
        let Some(pc) = prev else {
            if code >= clear {
                return None;
            }
            out.push(code as u8);
            prev = Some(code);
            continue;
        };
        let known = code < next;
        if !known && code != next {
            return None;
        }
        if next < 4096 {
            prefix[next] = pc as u16;
            first[next] = first[pc];
            suffix[next] = if known { first[code] } else { first[pc] };
            len[next] = len[pc] + 1;
            next += 1;
            if next == 1 << size && size < 12 {
                size += 1;
            }
        }
        // The string of `code`, last byte first.
        stack.clear();
        let mut c = code;
        while len[c] > 1 {
            stack.push(suffix[c]);
            c = prefix[c] as usize;
        }
        stack.push(suffix[c]);
        out.extend(stack.iter().rev().take(limit - out.len()));
        prev = Some(code);
    }
    Some(pad(out, limit))
}

/// A short image is completed with index 0, as decoders usually do.
fn pad(mut v: Vec<u8>, n: usize) -> Vec<u8> {
    v.resize(n, 0);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2 x 2 GIF: red, green / blue, transparent (index 3).
    const GIF: &[u8] = &[
        b'G', b'I', b'F', b'8', b'9', b'a', 2, 0, 2, 0, 0x81, 0, 0, // screen, 4 colours
        255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255, // table
        0x21, 0xf9, 4, 1, 0, 0, 3, 0, // transparent index 3
        0x2c, 0, 0, 0, 0, 2, 0, 2, 0, 0, // image
        2, 3, 0x44, 0x34, 0x05, 0, // LZW: clear 0 1 2 (3 bits), 3 end (4 bits)
        0x3b,
    ];

    #[test]
    fn gif_first_image() {
        let img = gif(GIF).expect("decoded");
        assert_eq!((img.width, img.height), (2, 2));
        assert_eq!(
            img.pixels,
            vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 0, 0, 0, 0]
        );
        // Cut anywhere: no panic.
        for n in 0..GIF.len() {
            let _ = gif(&GIF[..n]);
        }
    }

    #[test]
    fn gif_interlaced() {
        // 1 x 4, interlaced: the rows come as 0, 2, 1, 3.
        let mut g = GIF.to_vec();
        g[6..10].copy_from_slice(&[1, 0, 4, 0]);
        let d = GIF.iter().position(|&b| b == 0x2c).unwrap();
        g[d + 5..d + 10].copy_from_slice(&[1, 0, 4, 0, 0x40]);
        let img = gif(&g).expect("decoded");
        let rows: Vec<&[u8]> = img.pixels.chunks(4).collect();
        assert_eq!(
            rows,
            [
                &[255, 0, 0, 255][..],
                &[0, 0, 255, 255],
                &[0, 255, 0, 255],
                &[0, 0, 0, 0]
            ]
        );
    }

    fn bmp_file(
        header_extra: &[u8],
        bpp: u16,
        compression: u32,
        w: i32,
        h: i32,
        palette: &[u8],
        data: &[u8],
    ) -> Vec<u8> {
        let mut dib = Vec::new();
        dib.extend_from_slice(&40u32.to_le_bytes());
        dib.extend_from_slice(&w.to_le_bytes());
        dib.extend_from_slice(&h.to_le_bytes());
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&bpp.to_le_bytes());
        dib.extend_from_slice(&compression.to_le_bytes());
        dib.extend_from_slice(&[0; 20]);
        dib.extend_from_slice(header_extra);
        dib.extend_from_slice(palette);
        let off = 14 + dib.len();
        let mut f = b"BM".to_vec();
        f.extend_from_slice(&((off + data.len()) as u32).to_le_bytes());
        f.extend_from_slice(&[0; 4]);
        f.extend_from_slice(&(off as u32).to_le_bytes());
        f.extend(dib);
        f.extend_from_slice(data);
        f
    }

    #[test]
    fn bmp_formats() {
        // 24 bits, bottom-up: the first row in the file is the bottom one.
        let f = bmp_file(&[], 24, 0, 1, 2, &[], &[0, 0, 255, 0, 255, 0, 0, 0]);
        let img = bmp(&f).unwrap();
        assert_eq!(img.pixels, vec![0, 0, 255, 255, 255, 0, 0, 255]);
        // 8 bits with a palette, top-down.
        let pal = [0, 0, 255, 0, 255, 0, 0, 0];
        let f = bmp_file(&[], 8, 0, 2, -1, &pal, &[1, 0, 0, 0]);
        assert_eq!(
            bmp(&f).unwrap().pixels,
            vec![0, 0, 255, 255, 255, 0, 0, 255]
        );
        // 1 bit.
        let f = bmp_file(&[], 1, 0, 3, 1, &pal, &[0b1010_0000, 0, 0, 0]);
        assert_eq!(
            bmp(&f).unwrap().pixels,
            vec![0, 0, 255, 255, 255, 0, 0, 255, 0, 0, 255, 255]
        );
        // RLE8: three of colour 1, end of bitmap.
        let f = bmp_file(&[], 8, 1, 3, 1, &pal, &[3, 1, 0, 1]);
        assert_eq!(bmp(&f).unwrap().pixels, [0, 0, 255, 255].repeat(3));
        // RLE4: an absolute run of 3 (1, 0, 1), end of bitmap.
        let f = bmp_file(&[], 4, 2, 3, 1, &pal, &[0, 3, 0x10, 0x10, 0, 1]);
        assert_eq!(
            bmp(&f).unwrap().pixels,
            vec![0, 0, 255, 255, 255, 0, 0, 255, 0, 0, 255, 255]
        );
        // 32 bits with bit fields and alpha (BI_ALPHABITFIELDS).
        let masks: Vec<u8> = [0x00ff_0000u32, 0xff00, 0xff, 0xff00_0000]
            .iter()
            .flat_map(|m| m.to_le_bytes())
            .collect();
        let f = bmp_file(&masks, 32, 6, 1, 1, &[], &[3, 2, 1, 128]);
        assert_eq!(bmp(&f).unwrap().pixels, vec![1, 2, 3, 128]);
        // 16 bits, 5-5-5.
        let f = bmp_file(
            &[],
            16,
            0,
            1,
            1,
            &[],
            &0x7c00u16
                .to_le_bytes()
                .iter()
                .chain(&[0, 0])
                .copied()
                .collect::<Vec<_>>(),
        );
        assert_eq!(bmp(&f).unwrap().pixels, vec![255, 0, 0, 255]);
        // Cut anywhere: no panic.
        for n in 0..f.len() {
            let _ = bmp(&f[..n]);
        }
        let png = bmp(&f).unwrap().to_png();
        assert!(png.starts_with(b"\x89PNG"));
    }
}
