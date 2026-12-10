// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! DEFLATE decompression (RFC 1951), streaming: compressed bytes are pulled
//! from a reader a buffer at a time and decompressed bytes are pushed to a
//! sink, so memory stays at a 32 KiB window plus two buffers whatever the
//! size. Malformed data yields an error, never a panic.

use std::fmt;

/// Why decompression failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InflateError {
    /// The compressed data ends before the last block.
    Truncated,
    /// The compressed data is not valid DEFLATE.
    Invalid(&'static str),
    /// Reading the input or writing the output failed.
    Io(String),
    /// The sink asked to stop.
    Stopped,
}

impl fmt::Display for InflateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InflateError::Truncated => f.write_str("compressed data ends too early"),
            InflateError::Invalid(why) => write!(f, "invalid compressed data: {why}"),
            InflateError::Io(e) => write!(f, "{e}"),
            InflateError::Stopped => f.write_str("stopped"),
        }
    }
}

impl std::error::Error for InflateError {}

const WINDOW: usize = 1 << 15;
/// Output buffered before it is passed to the sink (a multiple of the
/// window, which is kept at its start after each flush).
const OUT: usize = 1 << 18;

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const CL_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// A canonical Huffman code as one table indexed by the next `width` bits
/// (bit-reversed): symbol << 4 | length, or 0 for an unused code.
struct Huffman {
    table: Vec<u16>,
    width: u32,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Self, InflateError> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[l as usize & 15] += 1;
        }
        counts[0] = 0;
        // Over-subscribed codes are invalid; incomplete ones are allowed
        // (a single distance code, for instance).
        let mut left: i32 = 1;
        for &c in &counts[1..] {
            left = (left << 1) - i32::from(c);
            if left < 0 {
                return Err(InflateError::Invalid("over-subscribed code"));
            }
        }
        let width = (1..16).rev().find(|&l| counts[l] != 0).unwrap_or(1) as u32;
        let mut next = [0u32; 16];
        let mut code = 0u32;
        for l in 1..16 {
            code = (code + u32::from(counts[l - 1])) << 1;
            next[l] = code;
        }
        let mut table = vec![0u16; 1 << width];
        for (sym, &l) in lengths.iter().enumerate() {
            if l == 0 {
                continue;
            }
            let len = u32::from(l);
            let rev = reverse(next[l as usize], len);
            next[l as usize] += 1;
            let mut k = rev as usize;
            while k < table.len() {
                table[k] = ((sym as u16) << 4) | len as u16;
                k += 1 << len;
            }
        }
        Ok(Self { table, width })
    }
}

fn reverse(code: u32, len: u32) -> u32 {
    code.reverse_bits() >> (32 - len)
}

/// Decompresses DEFLATE data. `read` fills a buffer with compressed bytes
/// and returns how many (0 at the end); `write` receives decompressed bytes
/// in order and may return `false` to stop. Returns the compressed bytes
/// consumed and the decompressed bytes produced.
pub fn inflate(
    mut read: impl FnMut(&mut [u8]) -> Result<usize, String>,
    mut write: impl FnMut(&[u8]) -> Result<bool, String>,
) -> Result<(u64, u64), InflateError> {
    let mut d = Decoder {
        input: vec![0u8; 1 << 16],
        start: 0,
        end: 0,
        eof: false,
        bits: 0,
        nbits: 0,
        consumed: 0,
        out: Vec::with_capacity(OUT + 2 * WINDOW),
        kept: 0,
        flushed: 0,
    };
    let read: &mut dyn FnMut(&mut [u8]) -> Result<usize, String> = &mut read;
    let write: &mut dyn FnMut(&[u8]) -> Result<bool, String> = &mut write;
    loop {
        let last = d.bits(1, read)? == 1;
        match d.bits(2, read)? {
            0 => d.stored(read, write)?,
            1 => {
                let (lit, dist) = fixed();
                d.codes(&lit, &dist, read, write)?;
            }
            2 => {
                let (lit, dist) = d.dynamic(read)?;
                d.codes(&lit, &dist, read, write)?;
            }
            _ => return Err(InflateError::Invalid("block type 3")),
        }
        if last {
            break;
        }
    }
    d.flush(write, true)?;
    // Bytes held in the bit buffer were not consumed.
    let unused = u64::from(d.nbits / 8) + (d.end - d.start) as u64;
    Ok((d.consumed - unused, d.flushed))
}

fn fixed() -> (Huffman, Huffman) {
    let mut l = [0u8; 288];
    l[..144].fill(8);
    l[144..256].fill(9);
    l[256..280].fill(7);
    l[280..].fill(8);
    // The fixed codes are valid by construction.
    let lit = Huffman::new(&l).unwrap_or_else(|_| unreachable_code());
    let dist = Huffman::new(&[5u8; 30]).unwrap_or_else(|_| unreachable_code());
    (lit, dist)
}

#[cold]
fn unreachable_code() -> Huffman {
    Huffman {
        table: vec![0; 2],
        width: 1,
    }
}

struct Decoder {
    input: Vec<u8>,
    start: usize,
    end: usize,
    eof: bool,
    bits: u64,
    nbits: u32,
    /// Compressed bytes read so far.
    consumed: u64,
    /// Decompressed bytes not yet passed to the sink, after the window.
    out: Vec<u8>,
    /// Bytes at the start of `out` already passed to the sink (history).
    kept: usize,
    /// Decompressed bytes passed to the sink.
    flushed: u64,
}

type Read<'a> = &'a mut dyn FnMut(&mut [u8]) -> Result<usize, String>;
type Write<'a> = &'a mut dyn FnMut(&[u8]) -> Result<bool, String>;

impl Decoder {
    /// Fills the bit buffer with at least `need` bits if the input allows.
    #[inline]
    fn refill(&mut self, need: u32, read: Read<'_>) -> Result<(), InflateError> {
        while self.nbits < need {
            if self.start == self.end {
                if self.eof {
                    return Err(InflateError::Truncated);
                }
                let n = read(&mut self.input).map_err(InflateError::Io)?;
                if n == 0 {
                    self.eof = true;
                    return Err(InflateError::Truncated);
                }
                self.start = 0;
                self.end = n.min(self.input.len());
                self.consumed += self.end as u64;
            }
            while self.nbits <= 56 && self.start < self.end {
                self.bits |= u64::from(self.input[self.start]) << self.nbits;
                self.start += 1;
                self.nbits += 8;
            }
        }
        Ok(())
    }

    /// Fills the bit buffer as much as possible without failing at the end.
    #[inline]
    fn top_up(&mut self, read: Read<'_>) -> Result<(), InflateError> {
        if self.nbits > 32 {
            return Ok(());
        }
        if self.end - self.start >= 8 {
            // Eight bytes at once; the bytes beyond those taken are loaded
            // again, at the same position, by the next refill.
            let mut w = [0u8; 8];
            w.copy_from_slice(&self.input[self.start..self.start + 8]);
            self.bits |= u64::from_le_bytes(w) << self.nbits;
            let take = (63 - self.nbits) / 8;
            self.start += take as usize;
            self.nbits += take * 8;
            return Ok(());
        }
        match self.refill(57, read) {
            Ok(()) | Err(InflateError::Truncated) => Ok(()),
            Err(e) => Err(e),
        }
    }

    #[inline]
    fn bits(&mut self, n: u32, read: Read<'_>) -> Result<u32, InflateError> {
        if n == 0 {
            return Ok(0);
        }
        if self.nbits < n {
            self.top_up(read)?;
            self.refill(n, read)?;
        }
        let v = (self.bits & ((1u64 << n) - 1)) as u32;
        self.bits >>= n;
        self.nbits -= n;
        Ok(v)
    }

    #[inline]
    fn decode(&mut self, h: &Huffman, read: Read<'_>) -> Result<u16, InflateError> {
        if self.nbits < h.width {
            self.top_up(read)?;
        }
        let e = h.table[(self.bits & ((1u64 << h.width) - 1)) as usize];
        let len = u32::from(e & 15);
        if len == 0 {
            return Err(if self.nbits < h.width {
                InflateError::Truncated
            } else {
                InflateError::Invalid("bad code")
            });
        }
        if len > self.nbits {
            return Err(InflateError::Truncated);
        }
        self.bits >>= len;
        self.nbits -= len;
        Ok(e >> 4)
    }

    fn stored(&mut self, read: Read<'_>, write: Write<'_>) -> Result<(), InflateError> {
        // Skip to a byte boundary.
        let skip = self.nbits % 8;
        self.bits >>= skip;
        self.nbits -= skip;
        let len = self.bits(16, read)?;
        let nlen = self.bits(16, read)?;
        if len != !nlen & 0xffff {
            return Err(InflateError::Invalid("stored block length"));
        }
        let mut left = len as usize;
        // Whole bytes still in the bit buffer first.
        while left > 0 && self.nbits >= 8 {
            let b = self.bits(8, read)? as u8;
            self.push(b, write)?;
            left -= 1;
        }
        // The rest is copied from the input: the bit buffer is empty, but
        // may hold bits of a byte loaded ahead and not taken (see
        // `top_up`), which the next refill would merge with other bytes.
        if left > 0 {
            self.bits = 0;
        }
        while left > 0 {
            if self.start == self.end {
                if self.eof {
                    return Err(InflateError::Truncated);
                }
                let n = read(&mut self.input).map_err(InflateError::Io)?;
                if n == 0 {
                    self.eof = true;
                    return Err(InflateError::Truncated);
                }
                self.start = 0;
                self.end = n.min(self.input.len());
                self.consumed += self.end as u64;
            }
            let n = left.min(self.end - self.start);
            let (s, e) = (self.start, self.start + n);
            self.out.extend_from_slice(&self.input[s..e]);
            self.start = e;
            left -= n;
            if self.out.len() >= OUT + WINDOW {
                self.flush(write, false)?;
            }
        }
        Ok(())
    }

    fn dynamic(&mut self, read: Read<'_>) -> Result<(Huffman, Huffman), InflateError> {
        let nlen = self.bits(5, read)? as usize + 257;
        let ndist = self.bits(5, read)? as usize + 1;
        let ncode = self.bits(4, read)? as usize + 4;
        if nlen > 286 || ndist > 30 {
            return Err(InflateError::Invalid("too many codes"));
        }
        let mut cl = [0u8; 19];
        for &i in &CL_ORDER[..ncode] {
            cl[i] = self.bits(3, read)? as u8;
        }
        let clh = Huffman::new(&cl)?;
        let mut lengths = [0u8; 316];
        let mut i = 0;
        while i < nlen + ndist {
            let sym = self.decode(&clh, read)?;
            let (value, repeat) = match sym {
                0..=15 => (sym as u8, 1),
                16 => {
                    if i == 0 {
                        return Err(InflateError::Invalid("repeat with no previous length"));
                    }
                    (lengths[i - 1], 3 + self.bits(2, read)? as usize)
                }
                17 => (0, 3 + self.bits(3, read)? as usize),
                18 => (0, 11 + self.bits(7, read)? as usize),
                _ => return Err(InflateError::Invalid("bad code length symbol")),
            };
            if i + repeat > nlen + ndist {
                return Err(InflateError::Invalid("too many code lengths"));
            }
            lengths[i..i + repeat].fill(value);
            i += repeat;
        }
        if lengths[256] == 0 {
            return Err(InflateError::Invalid("no end-of-block code"));
        }
        let lit = Huffman::new(&lengths[..nlen])?;
        let dist = Huffman::new(&lengths[nlen..nlen + ndist])?;
        Ok((lit, dist))
    }

    fn codes(
        &mut self,
        lit: &Huffman,
        dist: &Huffman,
        read: Read<'_>,
        write: Write<'_>,
    ) -> Result<(), InflateError> {
        loop {
            let sym = self.decode(lit, read)?;
            match sym {
                0..=255 => self.push(sym as u8, write)?,
                256 => return Ok(()),
                257..=285 => {
                    let k = (sym - 257) as usize;
                    let len =
                        LEN_BASE[k] as usize + self.bits(u32::from(LEN_EXTRA[k]), read)? as usize;
                    let ds = self.decode(dist, read)? as usize;
                    if ds >= 30 {
                        return Err(InflateError::Invalid("bad distance code"));
                    }
                    let d = DIST_BASE[ds] as usize
                        + self.bits(u32::from(DIST_EXTRA[ds]), read)? as usize;
                    let have = self.out.len();
                    if d > have {
                        return Err(InflateError::Invalid("distance beyond the start"));
                    }
                    let from = have - d;
                    if d >= len {
                        self.out.extend_from_within(from..from + len);
                    } else {
                        for k in 0..len {
                            let b = self.out[from + k];
                            self.out.push(b);
                        }
                    }
                    if self.out.len() >= OUT + WINDOW {
                        self.flush(write, false)?;
                    }
                }
                _ => return Err(InflateError::Invalid("bad literal/length code")),
            }
        }
    }

    #[inline]
    fn push(&mut self, b: u8, write: Write<'_>) -> Result<(), InflateError> {
        self.out.push(b);
        if self.out.len() >= OUT + WINDOW {
            self.flush(write, false)?;
        }
        Ok(())
    }

    /// Passes the output to the sink, keeping the last window as history
    /// unless `all`.
    fn flush(&mut self, write: Write<'_>, all: bool) -> Result<(), InflateError> {
        let pending = &self.out[self.kept..];
        if !pending.is_empty() {
            if !write(pending).map_err(InflateError::Io)? {
                return Err(InflateError::Stopped);
            }
            self.flushed += pending.len() as u64;
        }
        if all {
            self.out.clear();
            self.kept = 0;
            return Ok(());
        }
        let keep = self.out.len().min(WINDOW);
        let from = self.out.len() - keep;
        self.out.copy_within(from.., 0);
        self.out.truncate(keep);
        self.kept = keep;
        Ok(())
    }
}

/// CRC-32 (ISO 3309, as in ZIP), updated with `bytes`.
pub fn crc32(crc: u32, bytes: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[[u32; 256]; 8]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [[0u32; 256]; 8];
        for i in 0..256u32 {
            let mut c = i;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            t[0][i as usize] = c;
        }
        for i in 0..256 {
            for k in 1..8 {
                let prev = t[k - 1][i];
                t[k][i] = (prev >> 8) ^ t[0][(prev & 0xff) as usize];
            }
        }
        t
    });
    let mut c = !crc;
    let mut chunks = bytes.chunks_exact(8);
    for b in &mut chunks {
        let lo = c ^ u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let hi = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
        c = t[7][(lo & 0xff) as usize]
            ^ t[6][((lo >> 8) & 0xff) as usize]
            ^ t[5][((lo >> 16) & 0xff) as usize]
            ^ t[4][(lo >> 24) as usize]
            ^ t[3][(hi & 0xff) as usize]
            ^ t[2][((hi >> 8) & 0xff) as usize]
            ^ t[1][((hi >> 16) & 0xff) as usize]
            ^ t[0][(hi >> 24) as usize];
    }
    for &b in chunks.remainder() {
        c = t[0][((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(data: &[u8]) -> Result<Vec<u8>, InflateError> {
        let mut at = 0;
        let mut out = Vec::new();
        inflate(
            |buf| {
                let n = buf.len().min(data.len() - at).min(7);
                buf[..n].copy_from_slice(&data[at..at + n]);
                at += n;
                Ok(n)
            },
            |b| {
                out.extend_from_slice(b);
                Ok(true)
            },
        )?;
        Ok(out)
    }

    #[test]
    fn crc_of_check_string() {
        assert_eq!(crc32(0, b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn stored_and_fixed_blocks() {
        // Stored block "abc", final.
        assert_eq!(
            run(&[1, 3, 0, 0xfc, 0xff, b'a', b'b', b'c']).unwrap(),
            b"abc"
        );
        // Fixed Huffman "a" from zlib (deflate raw of b"a").
        assert_eq!(run(&[0x4b, 0x04, 0x00]).unwrap(), b"a");
    }

    #[test]
    fn malformed_input_is_an_error() {
        assert!(run(&[]).is_err());
        assert!(run(&[0x07]).is_err());
        assert!(run(&[1, 3, 0, 0, 0, b'a']).is_err());
        for seed in 0..2000u32 {
            let mut x = seed.wrapping_mul(2_654_435_761) | 1;
            let data: Vec<u8> = (0..64)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    x as u8
                })
                .collect();
            let _ = run(&data);
        }
    }
}
