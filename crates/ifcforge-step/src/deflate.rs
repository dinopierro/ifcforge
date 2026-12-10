// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! DEFLATE compression (RFC 1951), streaming: bytes written are compressed
//! a block at a time (LZ77 over a 32 KiB window with hash chains, then
//! dynamic Huffman codes, or a stored block when that is smaller), so
//! memory stays at about 300 KiB whatever the size.

use std::io::{self, Write};

const WINDOW: usize = 1 << 15;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
/// New bytes compressed per block.
const BLOCK: usize = 1 << 16;
const HASH_BITS: u32 = 15;
const NONE: u32 = u32::MAX;

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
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
/// Order of the code length code lengths in a dynamic block header.
const CL_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// How hard to look for matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Level {
    /// Candidates examined per position.
    pub chain: u32,
    /// A match this long is taken at once.
    pub nice: usize,
    /// Try the next position before taking a match shorter than this
    /// (lazy matching; 0: never).
    pub lazy: usize,
}

impl Level {
    /// Fast, still close to the usual ratio on IFC data.
    pub const FAST: Level = Level {
        chain: 8,
        nice: 32,
        lazy: 0,
    };
    pub const DEFAULT: Level = Level {
        chain: 48,
        nice: 128,
        lazy: 16,
    };
    pub const BEST: Level = Level {
        chain: 1024,
        nice: MAX_MATCH,
        lazy: MAX_MATCH,
    };
}

impl Default for Level {
    fn default() -> Self {
        Level::DEFAULT
    }
}

/// A symbol of a block: a literal (`dist == 0`) or a match.
#[derive(Clone, Copy)]
struct Token {
    /// The byte, or the match length.
    value: u16,
    dist: u16,
}

/// Compresses what is written to it into `out`. Call [`Deflater::finish`]
/// at the end: it writes the last block.
pub struct Deflater<W: Write> {
    out: W,
    level: Level,
    bits: u64,
    nbits: u32,
    /// History (up to `WINDOW` bytes before `pos`) and pending bytes.
    buf: Vec<u8>,
    /// Next position of `buf` to compress.
    pos: usize,
    /// Most recent position of each hash, relative to `buf`.
    head: Vec<u32>,
    /// Previous position with the same hash, by position modulo `WINDOW`.
    prev: Vec<u32>,
    /// Positions inserted into the hash chains: up to here.
    inserted: usize,
    tokens: Vec<Token>,
    /// First position of the current block in `buf`.
    block_start: usize,
    total_in: u64,
    total_out: u64,
}

impl<W: Write> std::fmt::Debug for Deflater<W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deflater")
            .field("total_in", &self.total_in)
            .field("total_out", &self.total_out)
            .finish()
    }
}

impl<W: Write> Deflater<W> {
    pub fn new(out: W, level: Level) -> Self {
        Self {
            out,
            level,
            bits: 0,
            nbits: 0,
            buf: Vec::with_capacity(WINDOW + BLOCK + MAX_MATCH),
            pos: 0,
            head: vec![NONE; 1 << HASH_BITS],
            prev: vec![NONE; WINDOW],
            inserted: 0,
            tokens: Vec::with_capacity(BLOCK),
            block_start: 0,
            total_in: 0,
            total_out: 0,
        }
    }

    /// Bytes given and bytes written so far.
    pub fn totals(&self) -> (u64, u64) {
        (self.total_in, self.total_out)
    }

    fn put(&mut self, value: u32, n: u32) -> io::Result<()> {
        debug_assert!(n <= 32);
        self.bits |= u64::from(value) << self.nbits;
        self.nbits += n;
        if self.nbits >= 32 {
            let b = (self.bits as u32).to_le_bytes();
            self.out.write_all(&b)?;
            self.total_out += 4;
            self.bits >>= 32;
            self.nbits -= 32;
        }
        Ok(())
    }

    /// Writes the bits held, padding to a byte.
    fn align(&mut self) -> io::Result<()> {
        while self.nbits > 0 {
            let n = self.nbits.min(8);
            self.out.write_all(&[self.bits as u8])?;
            self.total_out += 1;
            self.bits >>= 8;
            self.nbits -= n;
        }
        self.bits = 0;
        Ok(())
    }

    fn hash(&self, at: usize) -> usize {
        let b = &self.buf[at..at + 3];
        let v = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        (v.wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)) as usize
    }

    fn insert(&mut self, at: usize) {
        if at + MIN_MATCH > self.buf.len() {
            return;
        }
        let h = self.hash(at);
        self.prev[at % WINDOW] = self.head[h];
        self.head[h] = at as u32;
    }

    /// Inserts positions up to `upto` (excluded) into the chains.
    fn insert_upto(&mut self, upto: usize) {
        while self.inserted < upto {
            let at = self.inserted;
            self.insert(at);
            self.inserted += 1;
        }
    }

    /// The longest match for `at` (length, distance), from the chains.
    fn longest(&self, at: usize, end: usize) -> (usize, usize) {
        let max = MAX_MATCH.min(end - at);
        if max < MIN_MATCH {
            return (0, 0);
        }
        let mut best = (0usize, 0usize);
        let mut cand = self.head[self.hash(at)];
        let mut chain = self.level.chain;
        let data = &self.buf[..end];
        while cand != NONE && chain > 0 {
            let c = cand as usize;
            if c >= at || at - c > WINDOW {
                break;
            }
            if data[c + best.0.min(max - 1)] == data[at + best.0.min(max - 1)] {
                let n = data[c..c + max]
                    .iter()
                    .zip(&data[at..at + max])
                    .take_while(|(a, b)| a == b)
                    .count();
                if n > best.0 {
                    best = (n, at - c);
                    if n >= self.level.nice || n == max {
                        break;
                    }
                }
            }
            let p = self.prev[c % WINDOW];
            if p == NONE || p as usize >= c {
                break;
            }
            cand = p;
            chain -= 1;
        }
        if best.0 >= MIN_MATCH { best } else { (0, 0) }
    }

    /// Parses `buf[pos..end]` into tokens, positions within `MAX_MATCH` of
    /// the end of the data being left for later unless `last`.
    fn parse(&mut self, last: bool) {
        let end = self.buf.len();
        let stop = if last {
            end
        } else {
            end.saturating_sub(MAX_MATCH)
        };
        while self.pos < stop {
            let at = self.pos;
            self.insert_upto(at);
            let (mut len, mut dist) = self.longest(at, end);
            if len >= MIN_MATCH && len < self.level.lazy && at + 1 < stop {
                self.insert_upto(at + 1);
                let (l2, d2) = self.longest(at + 1, end);
                if l2 > len {
                    self.tokens.push(Token {
                        value: u16::from(self.buf[at]),
                        dist: 0,
                    });
                    self.pos = at + 1;
                    len = l2;
                    dist = d2;
                    self.insert_upto(self.pos);
                    let at = self.pos;
                    self.tokens.push(Token {
                        value: len as u16,
                        dist: dist as u16,
                    });
                    self.insert_upto(at + len);
                    self.pos = at + len;
                    continue;
                }
            }
            if len >= MIN_MATCH {
                self.tokens.push(Token {
                    value: len as u16,
                    dist: dist as u16,
                });
                self.insert_upto(at + len);
                self.pos = at + len;
            } else {
                self.tokens.push(Token {
                    value: u16::from(self.buf[at]),
                    dist: 0,
                });
                self.pos = at + 1;
            }
        }
    }

    /// Drops history older than the window, keeping positions valid.
    fn slide(&mut self) {
        let keep_from = self.pos.saturating_sub(WINDOW).min(self.block_start);
        if keep_from == 0 {
            return;
        }
        self.buf.drain(..keep_from);
        let shift = keep_from as u32;
        let fix = |v: &mut u32| {
            *v = if *v == NONE || *v < shift {
                NONE
            } else {
                *v - shift
            };
        };
        self.head.iter_mut().for_each(fix);
        // `prev` is indexed by position modulo WINDOW: rebuild it in the new
        // numbering.
        let mut prev = vec![NONE; WINDOW];
        let lo = self.inserted.saturating_sub(WINDOW).max(keep_from);
        for at in lo..self.inserted {
            let mut v = self.prev[at % WINDOW];
            fix(&mut v);
            prev[(at - keep_from) % WINDOW] = v;
        }
        self.prev = prev;
        self.pos -= keep_from;
        self.inserted -= keep_from;
        self.block_start -= keep_from;
    }

    /// Writes the tokens as one block.
    fn emit(&mut self, last: bool) -> io::Result<()> {
        let mut lit = [0u32; 286];
        let mut dist = [0u32; 30];
        for t in &self.tokens {
            if t.dist == 0 {
                lit[t.value as usize] += 1;
            } else {
                lit[257 + length_code(t.value)] += 1;
                dist[dist_code(t.dist)] += 1;
            }
        }
        lit[256] = 1;
        let lit_len = lengths(&lit, 15);
        let dist_len = lengths(&dist, 15);
        // Header: run-length coded code lengths.
        let hlit = 257.max(lit_len.iter().rposition(|&l| l > 0).map_or(0, |i| i + 1));
        let hdist = 1.max(dist_len.iter().rposition(|&l| l > 0).map_or(0, |i| i + 1));
        let mut all: Vec<u8> = lit_len[..hlit].to_vec();
        all.extend_from_slice(&dist_len[..hdist]);
        let runs = run_lengths(&all);
        let mut cl_freq = [0u32; 19];
        for &(sym, _) in &runs {
            cl_freq[sym as usize] += 1;
        }
        let cl_len = lengths(&cl_freq, 7);
        let hclen = 4.max(
            CL_ORDER
                .iter()
                .rposition(|&s| cl_len[s] > 0)
                .map_or(0, |i| i + 1),
        );
        // Sizes in bits, to choose between dynamic and stored.
        let mut dyn_bits: u64 = 3 + 5 + 5 + 4 + 3 * hclen as u64;
        for &(sym, _) in &runs {
            dyn_bits += u64::from(cl_len[sym as usize])
                + match sym {
                    16 => 2,
                    17 => 3,
                    18 => 7,
                    _ => 0,
                };
        }
        for (s, &f) in lit.iter().enumerate() {
            dyn_bits += u64::from(f) * u64::from(lit_len[s]);
            if s > 256 {
                dyn_bits += u64::from(f) * u64::from(LENGTH_EXTRA[s - 257]);
            }
        }
        for (s, &f) in dist.iter().enumerate() {
            dyn_bits += u64::from(f) * (u64::from(dist_len[s]) + u64::from(DIST_EXTRA[s]));
        }
        let raw = self.pos - self.block_start;
        let stored_bits = 3 + 7 + 32 + 8 * raw as u64 + 40 * (raw / 0xFFFF) as u64;
        if stored_bits < dyn_bits {
            return self.stored(last);
        }
        self.put(u32::from(last) | 2 << 1, 3)?;
        self.put((hlit - 257) as u32, 5)?;
        self.put((hdist - 1) as u32, 5)?;
        self.put((hclen - 4) as u32, 4)?;
        for &s in &CL_ORDER[..hclen] {
            self.put(u32::from(cl_len[s]), 3)?;
        }
        let cl_code = codes(&cl_len);
        for &(sym, extra) in &runs {
            let s = sym as usize;
            self.put(cl_code[s], u32::from(cl_len[s]))?;
            match sym {
                16 => self.put(u32::from(extra), 2)?,
                17 => self.put(u32::from(extra), 3)?,
                18 => self.put(u32::from(extra), 7)?,
                _ => {}
            }
        }
        let lit_code = codes(&lit_len);
        let dist_code_table = codes(&dist_len);
        let tokens = std::mem::take(&mut self.tokens);
        for t in &tokens {
            if t.dist == 0 {
                let s = t.value as usize;
                self.put(lit_code[s], u32::from(lit_len[s]))?;
            } else {
                let lc = length_code(t.value);
                let s = 257 + lc;
                self.put(lit_code[s], u32::from(lit_len[s]))?;
                let e = LENGTH_EXTRA[lc];
                if e > 0 {
                    self.put(u32::from(t.value - LENGTH_BASE[lc]), u32::from(e))?;
                }
                let dc = dist_code(t.dist);
                self.put(dist_code_table[dc], u32::from(dist_len[dc]))?;
                let e = DIST_EXTRA[dc];
                if e > 0 {
                    self.put(u32::from(t.dist - DIST_BASE[dc]), u32::from(e))?;
                }
            }
        }
        self.tokens = tokens;
        self.tokens.clear();
        self.put(lit_code[256], u32::from(lit_len[256]))?;
        self.block_start = self.pos;
        Ok(())
    }

    /// Writes the bytes of the block as stored blocks.
    fn stored(&mut self, last: bool) -> io::Result<()> {
        self.tokens.clear();
        let mut at = self.block_start;
        let end = self.pos;
        loop {
            let n = (end - at).min(0xFFFF);
            let fin = last && at + n == end;
            self.put(u32::from(fin), 3)?;
            self.align()?;
            let len = n as u16;
            let mut h = [0u8; 4];
            h[..2].copy_from_slice(&len.to_le_bytes());
            h[2..].copy_from_slice(&(!len).to_le_bytes());
            self.out.write_all(&h)?;
            self.out.write_all(&self.buf[at..at + n])?;
            self.total_out += 4 + n as u64;
            at += n;
            if at == end {
                break;
            }
        }
        self.block_start = self.pos;
        Ok(())
    }

    fn compress(&mut self, last: bool) -> io::Result<()> {
        self.parse(last);
        if last || self.pos - self.block_start >= BLOCK {
            self.emit(last)?;
        }
        self.slide();
        Ok(())
    }

    /// Writes the last block and returns the output.
    pub fn finish(mut self) -> io::Result<W> {
        self.compress(true)?;
        self.align()?;
        self.out.flush()?;
        Ok(self.out)
    }
}

impl<W: Write> Write for Deflater<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut rest = data;
        while !rest.is_empty() {
            let room = (WINDOW + BLOCK + MAX_MATCH).saturating_sub(self.buf.len());
            if room == 0 {
                self.compress(false)?;
                continue;
            }
            let n = room.min(rest.len());
            self.buf.extend_from_slice(&rest[..n]);
            rest = &rest[n..];
            self.total_in += n as u64;
            if self.buf.len() - self.pos >= BLOCK + MAX_MATCH {
                self.compress(false)?;
            }
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn length_code(len: u16) -> usize {
    match LENGTH_BASE.binary_search(&len) {
        Ok(i) => i,
        Err(i) => i - 1,
    }
}

fn dist_code(d: u16) -> usize {
    match DIST_BASE.binary_search(&d) {
        Ok(i) => i,
        Err(i) => i - 1,
    }
}

/// Code lengths for `freq`, at most `max` bits, forming a complete code
/// (at least two symbols get a length, as some inflaters reject a lone
/// code).
fn lengths(freq: &[u32], max: u8) -> Vec<u8> {
    let n = freq.len();
    let mut out = vec![0u8; n];
    let mut syms: Vec<usize> = (0..n).filter(|&s| freq[s] > 0).collect();
    let mut weight: Vec<u64> = freq.iter().map(|&f| u64::from(f)).collect();
    while syms.len() < 2 {
        let extra = (0..n).find(|s| !syms.contains(s)).unwrap_or(0);
        weight[extra] = weight[extra].max(1);
        syms.push(extra);
    }
    syms.sort_by_key(|&s| (weight[s], s));
    let m = syms.len();
    // Huffman tree by two queues: leaves 0..m, internal nodes m..2m-1.
    let mut w: Vec<u64> = syms.iter().map(|&s| weight[s]).collect();
    w.resize(2 * m - 1, 0);
    let mut parent = vec![0usize; 2 * m - 1];
    let (mut leaf, mut node) = (0usize, m);
    for next in m..2 * m - 1 {
        let mut pick = || {
            if leaf < m && (node >= next || w[leaf] <= w[node]) {
                leaf += 1;
                leaf - 1
            } else {
                node += 1;
                node - 1
            }
        };
        let a = pick();
        let b = pick();
        w[next] = w[a] + w[b];
        parent[a] = next;
        parent[b] = next;
    }
    let mut depth = vec![0u32; 2 * m - 1];
    for i in (0..2 * m - 2).rev() {
        depth[i] = depth[parent[i]] + 1;
    }
    let max = u32::from(max);
    let mut count = vec![0u64; max as usize + 1];
    for &d in &depth[..m] {
        count[d.min(max) as usize] += 1;
    }
    // Clamping made the code over-full; each step below moves a leaf one
    // level down and two clamped leaves under it, lowering the Kraft sum
    // (in units of 2^-max) by one, until the code is exactly complete.
    let full = 1u64 << max;
    let mut kraft: u64 = (1..=max).map(|l| count[l as usize] << (max - l)).sum();
    while kraft > full {
        let mut bits = max as usize - 1;
        while count[bits] == 0 {
            bits -= 1;
        }
        count[bits] -= 1;
        count[bits + 1] += 2;
        count[max as usize] -= 1;
        kraft -= 1;
    }
    // The least frequent symbols get the longest codes.
    let mut it = syms.iter();
    for len in (1..=max as usize).rev() {
        for _ in 0..count[len] {
            if let Some(&s) = it.next() {
                out[s] = len as u8;
            }
        }
    }
    out
}

/// Canonical codes for `lengths`, bit-reversed for LSB-first output.
fn codes(lengths: &[u8]) -> Vec<u32> {
    let mut count = [0u32; 16];
    for &l in lengths {
        count[l as usize] += 1;
    }
    count[0] = 0;
    let mut next = [0u32; 16];
    let mut code = 0;
    for bits in 1..16 {
        code = (code + count[bits - 1]) << 1;
        next[bits] = code;
    }
    lengths
        .iter()
        .map(|&l| {
            if l == 0 {
                return 0;
            }
            let c = next[l as usize];
            next[l as usize] += 1;
            c.reverse_bits() >> (32 - u32::from(l))
        })
        .collect()
}

/// Code lengths as code length symbols (with 16, 17, 18 runs) and their
/// extra bits.
fn run_lengths(all: &[u8]) -> Vec<(u8, u8)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < all.len() {
        let v = all[i];
        let mut run = 1;
        while i + run < all.len() && all[i + run] == v {
            run += 1;
        }
        let mut left = run;
        if v == 0 {
            while left >= 11 {
                let k = left.min(138);
                out.push((18, (k - 11) as u8));
                left -= k;
            }
            if left >= 3 {
                out.push((17, (left - 3) as u8));
                left = 0;
            }
        } else {
            out.push((v, 0));
            left -= 1;
            while left >= 3 {
                let k = left.min(6);
                out.push((16, (k - 3) as u8));
                left -= k;
            }
        }
        for _ in 0..left {
            out.push((v, 0));
        }
        i += run;
    }
    out
}

/// Compresses `data` in one call.
pub fn deflate(data: &[u8], level: Level) -> Vec<u8> {
    let mut d = Deflater::new(Vec::new(), level);
    // Writing to a Vec cannot fail.
    let _ = d.write_all(data);
    d.finish().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inflate::inflate;

    fn round_trip(data: &[u8], level: Level) -> usize {
        let packed = deflate(data, level);
        let mut at = 0;
        let mut out = Vec::new();
        inflate(
            |buf| {
                let n = buf.len().min(packed.len() - at);
                buf[..n].copy_from_slice(&packed[at..at + n]);
                at += n;
                Ok(n)
            },
            |b| {
                out.extend_from_slice(b);
                Ok(true)
            },
        )
        .expect("valid DEFLATE");
        assert_eq!(out.len(), data.len());
        assert!(out == data, "round trip differs");
        packed.len()
    }

    /// Deterministic pseudo-random bytes.
    fn noise(n: usize, seed: u64) -> Vec<u8> {
        let mut x = seed;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect()
    }

    #[test]
    fn edge_cases() {
        for level in [Level::FAST, Level::DEFAULT, Level::BEST] {
            round_trip(b"", level);
            round_trip(b"a", level);
            round_trip(
                b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                level,
            );
            round_trip(&[0u8; 1_000_000], level);
            round_trip(&noise(300_000, 7), level);
        }
    }

    #[test]
    fn text_compresses() {
        let mut s = String::new();
        for i in 0..40_000 {
            s.push_str(&format!(
                "#{i}=IFCCARTESIANPOINT(({}.,{}.,0.));\n",
                i % 97,
                i % 13
            ));
        }
        let n = round_trip(s.as_bytes(), Level::DEFAULT);
        assert!(n * 5 < s.len(), "{n} of {}", s.len());
        // Written in small pieces: the same data.
        let mut d = Deflater::new(Vec::new(), Level::FAST);
        for chunk in s.as_bytes().chunks(777) {
            d.write_all(chunk).unwrap();
        }
        let packed = d.finish().unwrap();
        let mut out = Vec::new();
        let mut at = 0;
        inflate(
            |buf| {
                let n = buf.len().min(packed.len() - at);
                buf[..n].copy_from_slice(&packed[at..at + n]);
                at += n;
                Ok(n)
            },
            |b| {
                out.extend_from_slice(b);
                Ok(true)
            },
        )
        .unwrap();
        assert!(out == s.as_bytes());
    }

    #[test]
    fn mixed_data() {
        let mut data = Vec::new();
        for k in 0..20 {
            data.extend_from_slice(&noise(10_000 + k * 517, k as u64 + 1));
            data.extend(std::iter::repeat_n(b'x', k * 1000));
            data.extend_from_slice(b"IFCWALL IFCSLAB IFCWALL IFCSLAB ");
        }
        for level in [Level::FAST, Level::DEFAULT, Level::BEST] {
            round_trip(&data, level);
        }
    }

    #[test]
    fn limited_lengths_are_complete() {
        // Fibonacci frequencies force depths beyond 15.
        let mut f = vec![0u32; 286];
        let (mut a, mut b) = (1u32, 1u32);
        for x in f.iter_mut().take(30) {
            *x = a;
            let c = a.saturating_add(b);
            a = b;
            b = c;
        }
        let l = lengths(&f, 15);
        assert!(l.iter().all(|&x| x <= 15));
        let kraft: f64 = l
            .iter()
            .filter(|&&x| x > 0)
            .map(|&x| 0.5f64.powi(i32::from(x)))
            .sum();
        assert!((kraft - 1.0).abs() < 1e-12, "{kraft}");
        let l = lengths(&[0, 5, 0], 7);
        assert_eq!(l.iter().filter(|&&x| x > 0).count(), 2);
    }
}
