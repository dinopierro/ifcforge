// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Reading ZIP archives (PKWARE APPNOTE 6.3), as used by ifcZIP: the
//! central directory (ZIP64 included) and the data of an entry, stored or
//! DEFLATE-compressed, checked against its CRC-32 and size.

use std::fmt;
use std::io;

use crate::inflate::{InflateError, crc32, inflate};
use crate::source::ByteSource;

/// Most entries read from a central directory.
const MAX_ENTRIES: usize = 1 << 16;

/// An entry of the central directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntry {
    /// Name as stored (UTF-8 when flagged, otherwise read as Latin-1).
    pub name: String,
    /// 0: stored, 8: DEFLATE; others are not supported.
    pub method: u16,
    pub compressed_size: u64,
    pub size: u64,
    pub crc: u32,
    pub encrypted: bool,
    /// Offset of the local header.
    pub header_offset: u64,
}

impl ZipEntry {
    pub fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }

    pub fn method_name(&self) -> String {
        match self.method {
            0 => "stored".into(),
            8 => "DEFLATE".into(),
            9 => "DEFLATE64 (not supported)".into(),
            12 => "BZIP2 (not supported)".into(),
            14 => "LZMA (not supported)".into(),
            93 => "Zstandard (not supported)".into(),
            m => format!("method {m} (not supported)"),
        }
    }
}

#[derive(Debug)]
pub enum ZipError {
    Io(io::Error),
    /// Not a ZIP archive, or a damaged one.
    Invalid(String),
    /// A feature this reader does not support (encryption, a method).
    Unsupported(String),
    Inflate(InflateError),
    /// The data does not match the CRC or size of the directory.
    Mismatch(String),
}

impl fmt::Display for ZipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ZipError::Io(e) => write!(f, "{e}"),
            ZipError::Invalid(m) => write!(f, "invalid ZIP archive: {m}"),
            ZipError::Unsupported(m) => write!(f, "unsupported ZIP feature: {m}"),
            ZipError::Inflate(e) => write!(f, "{e}"),
            ZipError::Mismatch(m) => write!(f, "damaged ZIP entry: {m}"),
        }
    }
}

impl std::error::Error for ZipError {}

impl From<io::Error> for ZipError {
    fn from(e: io::Error) -> Self {
        ZipError::Io(e)
    }
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

fn u64_at(b: &[u8], i: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[i..i + 8]);
    u64::from_le_bytes(a)
}

/// Whether the source starts like a ZIP archive.
pub fn is_zip(head: &[u8]) -> bool {
    head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06")
}

/// The entries of the central directory.
pub fn entries<S: ByteSource + ?Sized>(src: &S) -> Result<Vec<ZipEntry>, ZipError> {
    let len = src.len();
    if len < 22 {
        return Err(ZipError::Invalid("too short".into()));
    }
    // The end of central directory record, within the last 64 KiB + 22.
    let tail_len = len.min(65_557) as usize;
    let mut tail = vec![0u8; tail_len];
    src.read_exact_at(len - tail_len as u64, &mut tail)?;
    let eocd = (0..=tail_len - 22)
        .rev()
        .find(|&i| tail[i..i + 4] == *b"PK\x05\x06")
        .ok_or_else(|| ZipError::Invalid("no end of central directory".into()))?;
    let mut count = u64::from(u16_at(&tail, eocd + 10));
    let mut size = u64::from(u32_at(&tail, eocd + 12));
    let mut offset = u64::from(u32_at(&tail, eocd + 16));
    // ZIP64: a locator just before.
    if eocd >= 20 && tail[eocd - 20..eocd - 16] == *b"PK\x06\x07" {
        let at = u64_at(&tail, eocd - 20 + 8);
        let mut rec = [0u8; 56];
        if at.checked_add(56).is_none_or(|e| e > len) {
            return Err(ZipError::Invalid("bad ZIP64 locator".into()));
        }
        src.read_exact_at(at, &mut rec)?;
        if rec[..4] != *b"PK\x06\x06" {
            return Err(ZipError::Invalid(
                "bad ZIP64 end of central directory".into(),
            ));
        }
        count = u64_at(&rec, 32);
        size = u64_at(&rec, 40);
        offset = u64_at(&rec, 48);
    }
    if offset.checked_add(size).is_none_or(|e| e > len) {
        return Err(ZipError::Invalid("central directory beyond the end".into()));
    }
    if count as usize > MAX_ENTRIES || size > 64 << 20 {
        return Err(ZipError::Unsupported(format!("{count} entries")));
    }
    let mut dir = vec![0u8; size as usize];
    src.read_exact_at(offset, &mut dir)?;
    let mut out = Vec::with_capacity(count as usize);
    let mut i = 0usize;
    for _ in 0..count {
        if i + 46 > dir.len() || dir[i..i + 4] != *b"PK\x01\x02" {
            return Err(ZipError::Invalid("bad central directory entry".into()));
        }
        let flags = u16_at(&dir, i + 8);
        let method = u16_at(&dir, i + 10);
        let crc = u32_at(&dir, i + 16);
        let mut compressed_size = u64::from(u32_at(&dir, i + 20));
        let mut size = u64::from(u32_at(&dir, i + 24));
        let name_len = usize::from(u16_at(&dir, i + 28));
        let extra_len = usize::from(u16_at(&dir, i + 30));
        let comment_len = usize::from(u16_at(&dir, i + 32));
        let mut header_offset = u64::from(u32_at(&dir, i + 42));
        let end = i + 46 + name_len + extra_len + comment_len;
        if end > dir.len() {
            return Err(ZipError::Invalid(
                "central directory entry beyond its end".into(),
            ));
        }
        let raw = &dir[i + 46..i + 46 + name_len];
        let name = if flags & 0x800 != 0 {
            String::from_utf8_lossy(raw).into_owned()
        } else {
            raw.iter().map(|&b| char::from(b)).collect()
        };
        // ZIP64 extended information: the values set to all ones.
        let mut extra = &dir[i + 46 + name_len..i + 46 + name_len + extra_len];
        while extra.len() >= 4 {
            let id = u16_at(extra, 0);
            let n = usize::from(u16_at(extra, 2)).min(extra.len() - 4);
            if id == 1 {
                let mut f = &extra[4..4 + n];
                for v in [&mut size, &mut compressed_size, &mut header_offset] {
                    if *v == 0xffff_ffff && f.len() >= 8 {
                        *v = u64_at(f, 0);
                        f = &f[8..];
                    }
                }
            }
            extra = &extra[4 + n..];
        }
        out.push(ZipEntry {
            name,
            method,
            compressed_size,
            size,
            crc,
            encrypted: flags & 1 != 0,
            header_offset,
        });
        i = end;
    }
    Ok(out)
}

/// Offset of the data of `e`, after its local header.
pub fn data_offset<S: ByteSource + ?Sized>(src: &S, e: &ZipEntry) -> Result<u64, ZipError> {
    let mut h = [0u8; 30];
    if e.header_offset
        .checked_add(30)
        .is_none_or(|x| x > src.len())
    {
        return Err(ZipError::Invalid(format!(
            "local header of {} beyond the end",
            e.name
        )));
    }
    src.read_exact_at(e.header_offset, &mut h)?;
    if h[..4] != *b"PK\x03\x04" {
        return Err(ZipError::Invalid(format!("bad local header of {}", e.name)));
    }
    let at = e.header_offset + 30 + u64::from(u16_at(&h, 26)) + u64::from(u16_at(&h, 28));
    if at
        .checked_add(e.compressed_size)
        .is_none_or(|x| x > src.len())
    {
        return Err(ZipError::Invalid(format!(
            "data of {} beyond the end",
            e.name
        )));
    }
    Ok(at)
}

/// Decompresses `e`, passing the data to `sink` in order and checking the
/// CRC-32 and size; `progress` gets the compressed bytes read so far.
pub fn extract<S: ByteSource + ?Sized>(
    src: &S,
    e: &ZipEntry,
    mut sink: impl FnMut(&[u8]) -> Result<(), String>,
    mut progress: impl FnMut(u64),
) -> Result<(), ZipError> {
    if e.encrypted {
        return Err(ZipError::Unsupported(format!("{} is encrypted", e.name)));
    }
    let start = data_offset(src, e)?;
    let mut crc = 0u32;
    let mut produced = 0u64;
    match e.method {
        0 => {
            let mut buf = vec![0u8; 1 << 20];
            let mut at = 0u64;
            while at < e.compressed_size {
                let n = buf.len().min((e.compressed_size - at) as usize);
                src.read_exact_at(start + at, &mut buf[..n])?;
                crc = crc32(crc, &buf[..n]);
                sink(&buf[..n]).map_err(|m| ZipError::Io(io::Error::other(m)))?;
                at += n as u64;
                produced += n as u64;
                progress(at);
            }
        }
        8 => {
            let mut at = 0u64;
            let limit = e.compressed_size;
            inflate(
                |buf| {
                    let n = buf.len().min((limit - at) as usize);
                    if n == 0 {
                        return Ok(0);
                    }
                    src.read_exact_at(start + at, &mut buf[..n])
                        .map_err(|err| err.to_string())?;
                    at += n as u64;
                    progress(at);
                    Ok(n)
                },
                |out| {
                    crc = crc32(crc, out);
                    produced += out.len() as u64;
                    sink(out)?;
                    Ok(true)
                },
            )
            .map_err(ZipError::Inflate)?;
        }
        _ => {
            return Err(ZipError::Unsupported(format!(
                "{}: compression {}",
                e.name,
                e.method_name()
            )));
        }
    }
    if produced != e.size {
        return Err(ZipError::Mismatch(format!(
            "{}: {produced} bytes instead of {}",
            e.name, e.size
        )));
    }
    if crc != e.crc {
        return Err(ZipError::Mismatch(format!("{}: CRC-32 differs", e.name)));
    }
    Ok(())
}

/// A window of another source (a stored ZIP entry, read in place).
#[derive(Debug)]
pub struct SubSource<S> {
    inner: S,
    start: u64,
    len: u64,
}

impl<S: ByteSource> SubSource<S> {
    pub fn new(inner: S, start: u64, len: u64) -> Self {
        Self { inner, start, len }
    }
}

impl<S: ByteSource> ByteSource for SubSource<S> {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if offset >= self.len {
            return Ok(0);
        }
        let n = buf.len().min((self.len - offset) as usize);
        self.inner.read_at(self.start + offset, &mut buf[..n])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ZIP made by `zip` holding "a.ifc" (stored) with "hello".
    fn tiny() -> Vec<u8> {
        let name = b"a.ifc";
        let data = b"hello";
        let crc = crc32(0, data);
        let mut z = Vec::new();
        z.extend_from_slice(b"PK\x03\x04");
        z.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        z.extend_from_slice(&crc.to_le_bytes());
        z.extend_from_slice(&5u32.to_le_bytes());
        z.extend_from_slice(&5u32.to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(name);
        z.extend_from_slice(data);
        let cd = z.len() as u32;
        z.extend_from_slice(b"PK\x01\x02");
        z.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        z.extend_from_slice(&crc.to_le_bytes());
        z.extend_from_slice(&5u32.to_le_bytes());
        z.extend_from_slice(&5u32.to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&[0; 12]);
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(name);
        let cd_len = z.len() as u32 - cd;
        z.extend_from_slice(b"PK\x05\x06");
        z.extend_from_slice(&[0, 0, 0, 0, 1, 0, 1, 0]);
        z.extend_from_slice(&cd_len.to_le_bytes());
        z.extend_from_slice(&cd.to_le_bytes());
        z.extend_from_slice(&[0, 0]);
        z
    }

    #[test]
    fn reads_a_stored_entry() {
        let z = tiny();
        let list = entries(&z[..]).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "a.ifc");
        let mut out = Vec::new();
        extract(
            &z[..],
            &list[0],
            |b| {
                out.extend_from_slice(b);
                Ok(())
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(out, b"hello");
    }

    #[test]
    fn damaged_archives_are_errors() {
        let z = tiny();
        for cut in 0..z.len() {
            let _ = entries(&z[..cut]);
        }
        let mut bad = z.clone();
        bad[30 + 5] = b'j';
        let list = entries(&bad[..]).unwrap();
        let r = extract(&bad[..], &list[0], |_| Ok(()), |_| {});
        assert!(matches!(r, Err(ZipError::Mismatch(_))));
        for i in 0..z.len() {
            let mut m = z.clone();
            m[i] ^= 0x5a;
            if let Ok(list) = entries(&m[..]) {
                for e in &list {
                    let _ = extract(&m[..], e, |_| Ok(()), |_| {});
                }
            }
        }
    }
}
