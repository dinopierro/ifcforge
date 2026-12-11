// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Random-access byte sources. A file is never loaded whole: the reader
//! scans it in fixed-size chunks and later reads single instances back by
//! offset, so the same code works on a memory buffer, a local file or, in a
//! browser, a `Blob`/OPFS handle wrapped in this trait.

use std::fs::File;
use std::io;
use std::path::Path;

/// Bytes readable at any offset.
/// A progress callback: given a count (bytes read, instances checked) now
/// and then during a long operation.
#[derive(Clone)]
pub struct Progress(std::rc::Rc<dyn Fn(u64)>);

impl Progress {
    pub fn new(f: impl Fn(u64) + 'static) -> Self {
        Self(std::rc::Rc::new(f))
    }

    pub fn call(&self, n: u64) {
        (self.0)(n)
    }
}

impl std::fmt::Debug for Progress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Progress")
    }
}

pub trait ByteSource {
    /// Total length in bytes.
    fn len(&self) -> u64;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Reads up to `buf.len()` bytes at `offset`; returns how many were
    /// read (0 only at or past the end).
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize>;

    /// Fills `buf` from `offset`, failing if the source ends first.
    fn read_exact_at(&self, mut offset: u64, mut buf: &mut [u8]) -> io::Result<()> {
        while !buf.is_empty() {
            match self.read_at(offset, buf) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => {
                    offset += n as u64;
                    buf = &mut buf[n..];
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

/// A source whose small reads are served from a bounded cache of blocks:
/// for sources where each read is costly (a browser `Blob` read through
/// the host), when instances are read back one at a time. Large reads go
/// to the source directly.
pub struct CachedSource<S> {
    inner: S,
    block: usize,
    capacity: usize,
    blocks: std::cell::RefCell<CachedBlocks>,
}

#[derive(Default)]
struct CachedBlocks {
    map: std::collections::HashMap<u64, Box<[u8]>>,
    order: std::collections::VecDeque<u64>,
}

impl<S> std::fmt::Debug for CachedSource<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CachedSource")
            .field("block", &self.block)
            .field("capacity", &self.capacity)
            .finish()
    }
}

impl<S: ByteSource> CachedSource<S> {
    /// Caches at most `bytes` (at least one block) in blocks of 64 KiB.
    pub fn new(inner: S, bytes: usize) -> Self {
        const BLOCK: usize = 64 << 10;
        CachedSource {
            inner,
            block: BLOCK,
            capacity: (bytes / BLOCK).max(1),
            blocks: Default::default(),
        }
    }

    /// Copies from block `b` at `within` into `buf`; gives the bytes
    /// copied (0 past the end).
    fn read_block(&self, b: u64, within: usize, buf: &mut [u8]) -> io::Result<usize> {
        let mut c = self.blocks.borrow_mut();
        if !c.map.contains_key(&b) {
            let start = b * self.block as u64;
            let len = (self.inner.len().saturating_sub(start)).min(self.block as u64) as usize;
            let mut data = vec![0u8; len];
            self.inner.read_exact_at(start, &mut data)?;
            if c.map.len() >= self.capacity
                && let Some(old) = c.order.pop_front()
            {
                c.map.remove(&old);
            }
            c.map.insert(b, data.into_boxed_slice());
            c.order.push_back(b);
        }
        let data: &[u8] = &c.map[&b];
        let n = <[u8]>::len(data).saturating_sub(within).min(buf.len());
        buf[..n].copy_from_slice(&data[within..within + n]);
        Ok(n)
    }
}

impl<S: ByteSource> ByteSource for CachedSource<S> {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if buf.len() >= self.block {
            return self.inner.read_at(offset, buf);
        }
        let b = offset / self.block as u64;
        let within = (offset % self.block as u64) as usize;
        self.read_block(b, within, buf)
    }
}

impl ByteSource for [u8] {
    fn len(&self) -> u64 {
        <[u8]>::len(self) as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let Ok(start) = usize::try_from(offset) else {
            return Ok(0);
        };
        let Some(rest) = self.get(start..) else {
            return Ok(0);
        };
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }
}

impl ByteSource for Vec<u8> {
    fn len(&self) -> u64 {
        self.as_slice().len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.as_slice().read_at(offset, buf)
    }
}

impl<T: ByteSource + ?Sized> ByteSource for &T {
    fn len(&self) -> u64 {
        (**self).len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        (**self).read_at(offset, buf)
    }
}

impl<T: ByteSource + ?Sized> ByteSource for Box<T> {
    fn len(&self) -> u64 {
        (**self).len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        (**self).read_at(offset, buf)
    }
}

/// A file read with positioned reads (no shared cursor).
#[derive(Debug)]
pub struct FileSource {
    #[cfg(any(unix, windows))]
    file: File,
    #[cfg(not(any(unix, windows)))]
    file: std::sync::Mutex<File>,
    len: u64,
}

impl FileSource {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        #[cfg(not(any(unix, windows)))]
        let file = std::sync::Mutex::new(file);
        Ok(Self { file, len })
    }
}

impl ByteSource for FileSource {
    fn len(&self) -> u64 {
        self.len
    }

    #[cfg(unix)]
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        std::os::unix::fs::FileExt::read_at(&self.file, buf, offset)
    }

    #[cfg(windows)]
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        std::os::windows::fs::FileExt::seek_read(&self.file, buf, offset)
    }

    #[cfg(not(any(unix, windows)))]
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = self
            .file
            .lock()
            .map_err(|_| io::Error::other("file lock poisoned"))?;
        f.seek(SeekFrom::Start(offset))?;
        f.read(buf)
    }
}
