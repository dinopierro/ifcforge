// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Arrays that keep at most a given number of bytes in memory and move the
//! rest to a spill store: a temporary file on desktops and servers, an OPFS
//! file (or anything else the host provides) in browsers.
//!
//! Items live in pages of [`PAGE`] items. Full pages beyond the budget are
//! written to the store, oldest first, and read back through a small cache
//! of blocks of [`BLOCK`] items, so random access to a spilled array costs
//! one small read per cache miss.

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io;
use std::path::PathBuf;
use std::rc::Rc;

/// Where spilled pages go: bytes written once at increasing offsets and
/// read back at any offset.
pub trait SpillStore {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> io::Result<()>;
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()>;
}

/// Creates a spill store when an array first exceeds its budget. A
/// closure, so that a host can capture what its store needs (for example
/// an OPFS directory handle in a browser).
#[derive(Clone)]
pub struct SpillFactory(Rc<dyn Fn() -> io::Result<Box<dyn SpillStore>>>);

impl SpillFactory {
    pub fn new(make: impl Fn() -> io::Result<Box<dyn SpillStore>> + 'static) -> Self {
        Self(Rc::new(make))
    }

    /// Temporary files ([`TempFileStore`]).
    pub fn temp_files() -> Self {
        Self::new(|| Ok(Box::new(TempFileStore::new()?)))
    }

    pub fn make(&self) -> io::Result<Box<dyn SpillStore>> {
        (self.0)()
    }
}

impl std::fmt::Debug for SpillFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SpillFactory")
    }
}

/// A spill store in a new file of the system temporary directory, removed
/// when the store is dropped (on Unix, as soon as it is opened).
#[derive(Debug)]
pub struct TempFileStore {
    file: File,
    #[cfg(not(unix))]
    path: PathBuf,
}

impl TempFileStore {
    pub fn new() -> io::Result<Self> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        if cfg!(all(target_family = "wasm", target_os = "unknown")) {
            // No file system: the host must provide a store.
            return Err(io::ErrorKind::Unsupported.into());
        }
        let dir = std::env::temp_dir();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let mut last = None;
        for _ in 0..16 {
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path: PathBuf =
                dir.join(format!("ifcforge-{}-{stamp}-{n}.spill", std::process::id()));
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => {
                    #[cfg(unix)]
                    {
                        // Unlinked now: the space is freed even after a crash.
                        let _ = std::fs::remove_file(&path);
                        return Ok(Self { file });
                    }
                    #[cfg(not(unix))]
                    return Ok(Self { file, path });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = Some(e),
                Err(e) => return Err(e),
            }
        }
        Err(last.unwrap_or_else(|| io::Error::other("no temporary file name available")))
    }
}

#[cfg(not(unix))]
impl Drop for TempFileStore {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl SpillStore for TempFileStore {
    #[cfg(unix)]
    fn write_at(&mut self, offset: u64, data: &[u8]) -> io::Result<()> {
        std::os::unix::fs::FileExt::write_all_at(&self.file, data, offset)
    }

    #[cfg(unix)]
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        std::os::unix::fs::FileExt::read_exact_at(&self.file, buf, offset)
    }

    #[cfg(windows)]
    fn write_at(&mut self, mut offset: u64, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() {
            let n = std::os::windows::fs::FileExt::seek_write(&self.file, data, offset)?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            data = &data[n..];
            offset += n as u64;
        }
        Ok(())
    }

    #[cfg(windows)]
    fn read_at(&self, mut offset: u64, mut buf: &mut [u8]) -> io::Result<()> {
        while !buf.is_empty() {
            let n = std::os::windows::fs::FileExt::seek_read(&self.file, buf, offset)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            buf = &mut buf[n..];
            offset += n as u64;
        }
        Ok(())
    }

    #[cfg(not(any(unix, windows)))]
    fn write_at(&mut self, offset: u64, data: &[u8]) -> io::Result<()> {
        use std::io::{Seek, SeekFrom, Write};
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.write_all(data)
    }

    #[cfg(not(any(unix, windows)))]
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = &self.file;
        f.seek(SeekFrom::Start(offset))?;
        f.read_exact(buf)
    }
}

/// An item of fixed size in bytes, stored little-endian.
pub trait Fixed: Copy + Default {
    const SIZE: usize;
    fn put(self, out: &mut [u8]);
    fn take(b: &[u8]) -> Self;
}

impl Fixed for u8 {
    const SIZE: usize = 1;
    fn put(self, out: &mut [u8]) {
        out[0] = self;
    }
    fn take(b: &[u8]) -> Self {
        b[0]
    }
}

impl Fixed for u32 {
    const SIZE: usize = 4;
    fn put(self, out: &mut [u8]) {
        out[..4].copy_from_slice(&self.to_le_bytes());
    }
    fn take(b: &[u8]) -> Self {
        let mut a = [0u8; 4];
        a.copy_from_slice(&b[..4]);
        u32::from_le_bytes(a)
    }
}

impl Fixed for u64 {
    const SIZE: usize = 8;
    fn put(self, out: &mut [u8]) {
        out[..8].copy_from_slice(&self.to_le_bytes());
    }
    fn take(b: &[u8]) -> Self {
        let mut a = [0u8; 8];
        a.copy_from_slice(&b[..8]);
        u64::from_le_bytes(a)
    }
}

impl<A: Fixed, B: Fixed> Fixed for (A, B) {
    const SIZE: usize = A::SIZE + B::SIZE;
    fn put(self, out: &mut [u8]) {
        self.0.put(&mut out[..A::SIZE]);
        self.1.put(&mut out[A::SIZE..]);
    }
    fn take(b: &[u8]) -> Self {
        (A::take(&b[..A::SIZE]), B::take(&b[A::SIZE..]))
    }
}

pub const PAGE_BITS: u32 = 16;
/// Items per page.
pub const PAGE: usize = 1 << PAGE_BITS;
const BLOCK_BITS: u32 = 8;
/// Items read back at a time from a spilled page.
pub const BLOCK: usize = 1 << BLOCK_BITS;

enum Page<T> {
    Resident(Vec<T>),
    /// Offset in the store.
    Spilled(u64),
}

/// Cached block of a spilled page.
struct Block<T> {
    /// Index of the block (item index >> BLOCK_BITS), or `usize::MAX`.
    index: usize,
    items: Vec<T>,
}

/// A growable array of [`Fixed`] items within a memory budget.
///
/// Growing never copies the items nor reserves twice the memory, which
/// matters where memory cannot be given back (WebAssembly).
pub struct SpillVec<T: Fixed> {
    pages: Vec<Page<T>>,
    len: usize,
    /// Bytes of resident pages allowed (`usize::MAX`: unlimited).
    budget: usize,
    resident: usize,
    factory: Option<SpillFactory>,
    store: Option<Box<dyn SpillStore>>,
    next: u64,
    cache: RefCell<Vec<Block<T>>>,
    /// First read error met (reads then give default items).
    failed: Cell<bool>,
}

impl<T: Fixed> std::fmt::Debug for SpillVec<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpillVec")
            .field("len", &self.len)
            .field("resident", &self.resident)
            .field("spilled", &self.spilled_bytes())
            .finish()
    }
}

impl<T: Fixed> Default for SpillVec<T> {
    fn default() -> Self {
        Self::new(None, None)
    }
}

impl<T: Fixed> SpillVec<T> {
    /// An empty array keeping at most `budget` bytes in memory (`None`:
    /// no limit); pages beyond it go to a store made by `factory`.
    pub fn new(budget: Option<usize>, factory: Option<SpillFactory>) -> Self {
        Self {
            pages: Vec::new(),
            len: 0,
            budget: budget.unwrap_or(usize::MAX),
            resident: 0,
            factory,
            store: None,
            next: 0,
            cache: RefCell::new(Vec::new()),
            failed: Cell::new(false),
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn push(&mut self, item: T) -> io::Result<()> {
        if self.len % PAGE == 0 {
            if !self.pages.is_empty() {
                self.enforce()?;
            }
            // Pages grow by doubling up to PAGE (a power of two), so small
            // arrays stay small and full pages are exactly PAGE items.
            self.pages.push(Page::Resident(Vec::new()));
        }
        if let Some(Page::Resident(page)) = self.pages.last_mut() {
            let before = page.capacity();
            page.push(item);
            self.resident += (page.capacity() - before) * std::mem::size_of::<T>();
        }
        self.len += 1;
        Ok(())
    }

    /// Appends a slice (as `push` for each item, page by page).
    pub fn extend_from_slice(&mut self, items: &[T]) -> io::Result<()> {
        let mut rest = items;
        while !rest.is_empty() {
            if self.len % PAGE == 0 {
                self.push(rest[0])?;
                rest = &rest[1..];
                continue;
            }
            let n = (PAGE - self.len % PAGE).min(rest.len());
            if let Some(Page::Resident(page)) = self.pages.last_mut() {
                let before = page.capacity();
                page.extend_from_slice(&rest[..n]);
                self.resident += (page.capacity() - before) * std::mem::size_of::<T>();
            }
            self.len += n;
            rest = &rest[n..];
        }
        Ok(())
    }

    /// Changes the budget, spilling pages if needed.
    pub fn set_budget(&mut self, budget: Option<usize>) -> io::Result<()> {
        self.budget = budget.unwrap_or(usize::MAX);
        self.enforce()
    }

    /// Spills full resident pages, oldest first, while over the budget.
    fn enforce(&mut self) -> io::Result<()> {
        if self.resident <= self.budget {
            return Ok(());
        }
        let full = self.len / PAGE;
        for k in 0..full {
            if self.resident <= self.budget {
                break;
            }
            let Page::Resident(items) = &self.pages[k] else {
                continue;
            };
            if self.store.is_none() {
                let factory = self.factory.as_ref().ok_or_else(|| {
                    io::Error::other("memory budget exceeded and no spill store available")
                })?;
                self.store = Some(factory.make()?);
                // A few cached blocks for reading spilled pages back.
                let blocks = (self.budget / 8 / (BLOCK * T::SIZE).max(1)).clamp(16, 4096);
                *self.cache.borrow_mut() = (0..blocks)
                    .map(|_| Block {
                        index: usize::MAX,
                        items: Vec::new(),
                    })
                    .collect();
            }
            let mut bytes = vec![0u8; items.len() * T::SIZE];
            for (i, item) in items.iter().enumerate() {
                item.put(&mut bytes[i * T::SIZE..(i + 1) * T::SIZE]);
            }
            let offset = self.next;
            if let Some(store) = self.store.as_mut() {
                store.write_at(offset, &bytes)?;
            }
            self.next += bytes.len() as u64;
            self.resident -= items.capacity() * std::mem::size_of::<T>();
            self.pages[k] = Page::Spilled(offset);
        }
        Ok(())
    }

    /// Sets item `i` (`i < len`); a spilled item is written through.
    pub fn set(&mut self, i: usize, item: T) -> io::Result<()> {
        match &mut self.pages[i >> PAGE_BITS] {
            Page::Resident(items) => {
                items[i & (PAGE - 1)] = item;
                Ok(())
            }
            Page::Spilled(offset) => {
                let at = *offset + ((i & (PAGE - 1)) * T::SIZE) as u64;
                let mut bytes = vec![0u8; T::SIZE];
                item.put(&mut bytes);
                self.write_through(at, &bytes, i, 1)
            }
        }
    }

    /// Sets the items from `start` on (`start + items.len() <= len`), with
    /// one write per spilled page.
    pub fn set_range(&mut self, start: usize, items: &[T]) -> io::Result<()> {
        let mut done = 0;
        while done < items.len() {
            let i = start + done;
            let in_page = i & (PAGE - 1);
            let n = (PAGE - in_page).min(items.len() - done);
            let part = &items[done..done + n];
            match &mut self.pages[i >> PAGE_BITS] {
                Page::Resident(page) => page[in_page..in_page + n].copy_from_slice(part),
                Page::Spilled(offset) => {
                    let at = *offset + (in_page * T::SIZE) as u64;
                    let mut bytes = vec![0u8; n * T::SIZE];
                    for (k, item) in part.iter().enumerate() {
                        item.put(&mut bytes[k * T::SIZE..(k + 1) * T::SIZE]);
                    }
                    self.write_through(at, &bytes, i, n)?;
                }
            }
            done += n;
        }
        Ok(())
    }

    /// Writes to the store the bytes of items `i..i + n` of a spilled page
    /// and forgets the cached blocks holding them.
    fn write_through(&mut self, at: u64, bytes: &[u8], i: usize, n: usize) -> io::Result<()> {
        let store = self
            .store
            .as_mut()
            .ok_or_else(|| io::Error::other("spilled page without a store"))?;
        store.write_at(at, bytes)?;
        let (first, last) = (i >> BLOCK_BITS, (i + n - 1) >> BLOCK_BITS);
        for b in self.cache.get_mut() {
            if (first..=last).contains(&b.index) {
                b.index = usize::MAX;
            }
        }
        Ok(())
    }

    /// Item `i` (`i < len`).
    #[inline]
    pub fn get(&self, i: usize) -> T {
        match &self.pages[i >> PAGE_BITS] {
            Page::Resident(items) => items[i & (PAGE - 1)],
            Page::Spilled(offset) => self.spilled(*offset, i),
        }
    }

    #[cold]
    fn spilled(&self, offset: u64, i: usize) -> T {
        let block = i >> BLOCK_BITS;
        let mut cache = self.cache.borrow_mut();
        let slots = cache.len().max(1);
        let Some(slot) = cache.get_mut(block % slots) else {
            return T::default();
        };
        if slot.index != block {
            let in_page = (i & (PAGE - 1)) & !(BLOCK - 1);
            let mut bytes = vec![0u8; BLOCK * T::SIZE];
            let read = self
                .store
                .as_ref()
                .map(|s| s.read_at(offset + (in_page * T::SIZE) as u64, &mut bytes));
            if !matches!(read, Some(Ok(()))) {
                self.failed.set(true);
                return T::default();
            }
            slot.items = bytes.chunks_exact(T::SIZE).map(T::take).collect();
            slot.index = block;
        }
        slot.items[i & (BLOCK - 1)]
    }

    /// Reads the items from `start` into `out` (`start + out.len() <=
    /// len`), with one read per spilled page.
    pub fn read_range(&self, start: usize, out: &mut [T]) -> io::Result<()> {
        let mut done = 0;
        let mut bytes = Vec::new();
        while done < out.len() {
            let i = start + done;
            let in_page = i & (PAGE - 1);
            let n = (PAGE - in_page).min(out.len() - done);
            match &self.pages[i >> PAGE_BITS] {
                Page::Resident(page) => {
                    out[done..done + n].copy_from_slice(&page[in_page..in_page + n]);
                }
                Page::Spilled(offset) => {
                    bytes.resize(n * T::SIZE, 0);
                    let store = self
                        .store
                        .as_ref()
                        .ok_or_else(|| io::Error::other("spilled page without a store"))?;
                    store.read_at(*offset + (in_page * T::SIZE) as u64, &mut bytes)?;
                    for (k, chunk) in bytes.chunks_exact(T::SIZE).enumerate() {
                        out[done + k] = T::take(chunk);
                    }
                }
            }
            done += n;
        }
        Ok(())
    }

    /// Whether reading a spilled page failed (the items read were zero).
    pub fn failed(&self) -> bool {
        self.failed.get()
    }

    /// Bytes in memory: resident pages and the block cache.
    pub fn resident_bytes(&self) -> usize {
        self.resident
            + self.cache.borrow().len() * (BLOCK * std::mem::size_of::<T>() + 32)
            + self.pages.capacity() * std::mem::size_of::<Page<T>>()
    }

    /// Bytes written to the store.
    pub fn spilled_bytes(&self) -> u64 {
        self.next
    }

    /// Items in order.
    pub fn iter(&self) -> impl Iterator<Item = T> + '_ {
        (0..self.len).map(|i| self.get(i))
    }
}

/// A spill store in memory (for tests, and for hosts without storage when
/// no budget is set).
#[derive(Debug, Default)]
pub struct MemoryStore(Vec<u8>);

impl SpillStore for MemoryStore {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> io::Result<()> {
        let start = usize::try_from(offset).map_err(|_| io::ErrorKind::OutOfMemory)?;
        let end = start + data.len();
        if self.0.len() < end {
            self.0.resize(end, 0);
        }
        self.0[start..end].copy_from_slice(data);
        Ok(())
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let start = usize::try_from(offset).map_err(|_| io::ErrorKind::UnexpectedEof)?;
        let src = self
            .0
            .get(start..start + buf.len())
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        buf.copy_from_slice(src);
        Ok(())
    }
}

/// A file a host can read and write at offsets: the one file behind
/// [`ChunkedStores`] (an OPFS file in a browser).
pub trait BlockDevice {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> io::Result<()>;
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()>;
}

impl BlockDevice for TempFileStore {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> io::Result<()> {
        SpillStore::write_at(self, offset, data)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        SpillStore::read_at(self, offset, buf)
    }
}

const CHUNK_BITS: u32 = 20;
const CHUNK: u64 = 1 << CHUNK_BITS;

struct Device {
    dev: Box<dyn BlockDevice>,
    /// Chunks allocated so far, and those freed by dropped stores.
    chunks: u32,
    free: Vec<u32>,
}

/// Any number of spill stores in one device: each store maps its 1 MiB
/// chunks to chunks of the device, given back when the store is dropped.
#[derive(Clone)]
pub struct ChunkedStores(Rc<std::cell::RefCell<Device>>);

impl std::fmt::Debug for ChunkedStores {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChunkedStores")
    }
}

impl ChunkedStores {
    pub fn new(dev: Box<dyn BlockDevice>) -> Self {
        Self(Rc::new(std::cell::RefCell::new(Device {
            dev,
            chunks: 0,
            free: Vec::new(),
        })))
    }

    /// A factory of stores in this device.
    pub fn factory(&self) -> SpillFactory {
        let me = self.clone();
        SpillFactory::new(move || {
            Ok(Box::new(ChunkedStore {
                device: me.clone(),
                map: Vec::new(),
            }))
        })
    }

    /// Bytes of the device in use or reusable.
    pub fn device_bytes(&self) -> u64 {
        u64::from(self.0.borrow().chunks) * CHUNK
    }
}

struct ChunkedStore {
    device: ChunkedStores,
    /// Device chunk of each chunk of the store (`u32::MAX`: never written).
    map: Vec<u32>,
}

impl ChunkedStore {
    fn each(
        &self,
        offset: u64,
        len: usize,
        mut f: impl FnMut(Option<u64>, usize, usize) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut done = 0usize;
        while done < len {
            let at = offset + done as u64;
            let chunk = (at >> CHUNK_BITS) as usize;
            let within = at & (CHUNK - 1);
            let n = ((CHUNK - within) as usize).min(len - done);
            let phys = self
                .map
                .get(chunk)
                .filter(|&&c| c != u32::MAX)
                .map(|&c| (u64::from(c) << CHUNK_BITS) + within);
            f(phys, done, n)?;
            done += n;
        }
        Ok(())
    }
}

impl SpillStore for ChunkedStore {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> io::Result<()> {
        // Allocate the chunks first.
        let first = (offset >> CHUNK_BITS) as usize;
        let last = ((offset + data.len().max(1) as u64 - 1) >> CHUNK_BITS) as usize;
        if self.map.len() <= last {
            self.map.resize(last + 1, u32::MAX);
        }
        {
            let mut d = self.device.0.borrow_mut();
            for c in &mut self.map[first..=last] {
                if *c == u32::MAX {
                    *c = match d.free.pop() {
                        Some(f) => f,
                        None => {
                            d.chunks += 1;
                            d.chunks - 1
                        }
                    };
                }
            }
        }
        let device = self.device.clone();
        self.each(offset, data.len(), |phys, at, n| {
            let phys = phys.ok_or(io::ErrorKind::Other)?;
            device.0.borrow_mut().dev.write_at(phys, &data[at..at + n])
        })
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let device = self.device.clone();
        let len = buf.len();
        let mut parts: Vec<(Option<u64>, usize, usize)> = Vec::new();
        self.each(offset, len, |phys, at, n| {
            parts.push((phys, at, n));
            Ok(())
        })?;
        for (phys, at, n) in parts {
            match phys {
                Some(p) => device.0.borrow().dev.read_at(p, &mut buf[at..at + n])?,
                None => return Err(io::ErrorKind::UnexpectedEof.into()),
            }
        }
        Ok(())
    }
}

impl Drop for ChunkedStore {
    fn drop(&mut self) {
        if let Ok(mut d) = self.device.0.try_borrow_mut() {
            d.free
                .extend(self.map.iter().copied().filter(|&c| c != u32::MAX));
        }
    }
}

/// Bytes written once to a spill store and then read at offsets: a
/// decompressed or transcoded file.
pub struct StoreSource {
    store: Box<dyn SpillStore>,
    len: u64,
    /// Bytes not yet written.
    pending: Vec<u8>,
}

impl std::fmt::Debug for StoreSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "StoreSource({} bytes)", self.len)
    }
}

impl StoreSource {
    pub fn new(store: Box<dyn SpillStore>) -> Self {
        Self {
            store,
            len: 0,
            pending: Vec::new(),
        }
    }

    /// Appends bytes (buffered: call [`StoreSource::finish`] at the end).
    pub fn append(&mut self, data: &[u8]) -> io::Result<()> {
        self.pending.extend_from_slice(data);
        if self.pending.len() >= 1 << 20 {
            self.flush()?;
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.pending.is_empty() {
            self.store.write_at(self.len, &self.pending)?;
            self.len += self.pending.len() as u64;
            self.pending.clear();
        }
        Ok(())
    }

    /// Writes what is buffered; the source is then complete.
    pub fn finish(&mut self) -> io::Result<()> {
        self.flush()?;
        self.pending = Vec::new();
        Ok(())
    }

    /// Bytes appended so far.
    pub fn written(&self) -> u64 {
        self.len + self.pending.len() as u64
    }
}

impl crate::source::ByteSource for StoreSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if offset >= self.len {
            return Ok(0);
        }
        let n = buf.len().min((self.len - offset) as usize);
        self.store.read_at(offset, &mut buf[..n])?;
        Ok(n)
    }
}

/// Items kept in memory without a budget, or in a [`SpillVec`] within one;
/// sortable within the same budget.
#[derive(Debug)]
pub enum Stash<T: Fixed> {
    Memory(Vec<T>),
    Spilled(SpillVec<T>),
}

impl<T: Fixed> Stash<T> {
    pub fn new(budget: Option<usize>, spill: Option<SpillFactory>) -> Self {
        match budget {
            None => Stash::Memory(Vec::new()),
            Some(b) => Stash::Spilled(SpillVec::new(Some(b), spill)),
        }
    }

    pub fn push(&mut self, item: T) -> io::Result<()> {
        match self {
            Stash::Memory(v) => {
                v.push(item);
                Ok(())
            }
            Stash::Spilled(v) => v.push(item),
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Stash::Memory(v) => v.len(),
            Stash::Spilled(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn get(&self, i: usize) -> T {
        match self {
            Stash::Memory(v) => v[i],
            Stash::Spilled(v) => v.get(i),
        }
    }

    /// Reads the items from `start` into `out`.
    pub fn read_range(&self, start: usize, out: &mut [T]) -> io::Result<()> {
        match self {
            Stash::Memory(v) => {
                out.copy_from_slice(&v[start..start + out.len()]);
                Ok(())
            }
            Stash::Spilled(v) => v.read_range(start, out),
        }
    }

    pub fn resident_bytes(&self) -> usize {
        match self {
            Stash::Memory(v) => v.capacity() * std::mem::size_of::<T>(),
            Stash::Spilled(v) => v.resident_bytes(),
        }
    }

    pub fn spilled_bytes(&self) -> u64 {
        match self {
            Stash::Memory(_) => 0,
            Stash::Spilled(v) => v.spilled_bytes(),
        }
    }

    pub fn failed(&self) -> bool {
        matches!(self, Stash::Spilled(v) if v.failed())
    }

    /// The items in ascending order. Without a budget, or when they fit in
    /// half of it, they are sorted in memory; otherwise sorted runs are
    /// spilled and merged, with at most about `budget` bytes in memory.
    pub fn sorted(self, budget: Option<usize>, spill: Option<SpillFactory>) -> io::Result<Self>
    where
        T: Ord,
    {
        let v = match self {
            Stash::Memory(mut v) => {
                v.sort_unstable();
                return Ok(Stash::Memory(v));
            }
            Stash::Spilled(v) => v,
        };
        let n = v.len();
        let budget = budget.unwrap_or(usize::MAX);
        let run = (budget / 2 / T::SIZE).max(PAGE);
        if n <= run {
            let mut items = vec![T::default(); n];
            v.read_range(0, &mut items)?;
            drop(v);
            items.sort_unstable();
            return Ok(Stash::Memory(items));
        }
        // Sorted runs, one after the other.
        let mut runs: SpillVec<T> = SpillVec::new(Some(budget / 8), spill.clone());
        let mut buf = vec![T::default(); run];
        let mut bounds = Vec::new();
        let mut start = 0;
        while start < n {
            let len = run.min(n - start);
            v.read_range(start, &mut buf[..len])?;
            buf[..len].sort_unstable();
            for &x in &buf[..len] {
                runs.push(x)?;
            }
            bounds.push((start, start + len));
            start += len;
        }
        drop(buf);
        drop(v);
        // Merge, reading each run through a small buffer.
        let k = bounds.len();
        let chunk = (budget / 4 / k.max(1) / T::SIZE).clamp(256, PAGE);
        let mut buffers: Vec<(Vec<T>, usize)> = Vec::with_capacity(k);
        let mut next: Vec<usize> = Vec::with_capacity(k);
        let mut heap = std::collections::BinaryHeap::with_capacity(k);
        for (r, &(a, b)) in bounds.iter().enumerate() {
            let len = chunk.min(b - a);
            let mut items = vec![T::default(); len];
            runs.read_range(a, &mut items)?;
            heap.push(std::cmp::Reverse((items[0], r)));
            buffers.push((items, 1));
            next.push(a + len);
        }
        let mut out: SpillVec<T> = SpillVec::new(Some(budget / 4), spill);
        while let Some(std::cmp::Reverse((x, r))) = heap.pop() {
            out.push(x)?;
            let (items, at) = &mut buffers[r];
            if *at == items.len() {
                let end = bounds[r].1;
                let len = chunk.min(end - next[r]);
                if len == 0 {
                    continue;
                }
                items.truncate(len);
                runs.read_range(next[r], items)?;
                next[r] += len;
                *at = 0;
            }
            heap.push(std::cmp::Reverse((items[*at], r)));
            *at += 1;
        }
        if runs.failed() {
            return Err(io::Error::other("reading spilled runs failed"));
        }
        Ok(Stash::Spilled(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory_store() -> io::Result<Box<dyn SpillStore>> {
        struct Mem(Vec<u8>);
        impl SpillStore for Mem {
            fn write_at(&mut self, offset: u64, data: &[u8]) -> io::Result<()> {
                let end = offset as usize + data.len();
                if self.0.len() < end {
                    self.0.resize(end, 0);
                }
                self.0[offset as usize..end].copy_from_slice(data);
                Ok(())
            }
            fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
                let src = self
                    .0
                    .get(offset as usize..offset as usize + buf.len())
                    .ok_or(io::ErrorKind::UnexpectedEof)?;
                buf.copy_from_slice(src);
                Ok(())
            }
        }
        Ok(Box::new(Mem(Vec::new())))
    }

    #[test]
    fn spills_beyond_the_budget_and_reads_back() {
        let n = PAGE * 5 + 123;
        let mut v: SpillVec<(u32, u8)> =
            SpillVec::new(Some(PAGE * 8), Some(SpillFactory::new(memory_store)));
        for i in 0..n {
            v.push((i as u32, (i % 251) as u8)).unwrap();
        }
        assert!(v.spilled_bytes() > 0);
        assert!(v.resident <= PAGE * 8 + PAGE * 8);
        for i in (0..n).rev().step_by(7).chain(0..n) {
            assert_eq!(v.get(i), (i as u32, (i % 251) as u8));
        }
        assert!(!v.failed());
    }

    #[test]
    fn temporary_files_work() {
        let mut v: SpillVec<u64> = SpillVec::new(Some(0), Some(SpillFactory::temp_files()));
        for i in 0..(PAGE * 2 + 5) as u64 {
            v.push(i * 3).unwrap();
        }
        assert_eq!(v.spilled_bytes(), (PAGE * 2 * 8) as u64);
        assert_eq!(v.get(PAGE + 17), (PAGE as u64 + 17) * 3);
        assert_eq!(v.get(PAGE * 2 + 4), (PAGE as u64 * 2 + 4) * 3);
    }

    #[test]
    fn sorts_within_a_budget() {
        let n = PAGE * 9 + 77;
        let mut s: Stash<(u64, u32)> =
            Stash::new(Some(PAGE * 4), Some(SpillFactory::new(memory_store)));
        for i in 0..n as u64 {
            s.push(((i * 2_654_435_761) % 1_000_003, i as u32)).unwrap();
        }
        let sorted = s
            .sorted(Some(PAGE * 4), Some(SpillFactory::new(memory_store)))
            .unwrap();
        assert!(matches!(sorted, Stash::Spilled(_)));
        assert_eq!(sorted.len(), n);
        let mut seen = vec![false; n];
        for i in 0..n {
            let x = sorted.get(i);
            if i > 0 {
                assert!(sorted.get(i - 1) <= x);
            }
            seen[x.1 as usize] = true;
        }
        assert!(seen.iter().all(|&b| b));
    }

    #[test]
    fn many_stores_share_one_device() {
        #[derive(Default)]
        struct Dev(MemoryStore);
        impl BlockDevice for Dev {
            fn write_at(&mut self, offset: u64, data: &[u8]) -> io::Result<()> {
                SpillStore::write_at(&mut self.0, offset, data)
            }
            fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
                SpillStore::read_at(&self.0, offset, buf)
            }
        }
        let stores = ChunkedStores::new(Box::new(Dev::default()));
        let factory = stores.factory();
        let mut vecs: Vec<SpillVec<u64>> = (0..3)
            .map(|_| SpillVec::new(Some(0), Some(factory.clone())))
            .collect();
        for i in 0..(PAGE * 3) as u64 {
            for (k, v) in vecs.iter_mut().enumerate() {
                v.push(i * 3 + k as u64).unwrap();
            }
        }
        for (k, v) in vecs.iter().enumerate() {
            for i in (0..PAGE * 3).step_by(997) {
                assert_eq!(v.get(i), i as u64 * 3 + k as u64);
            }
        }
        let used = stores.device_bytes();
        drop(vecs);
        let mut again: SpillVec<u64> = SpillVec::new(Some(0), Some(factory));
        for i in 0..(PAGE * 3) as u64 {
            again.push(i).unwrap();
        }
        assert_eq!(stores.device_bytes(), used, "freed chunks are reused");
        let mut src = StoreSource::new(Box::new(MemoryStore::default()));
        src.append(b"hello ").unwrap();
        src.append(b"world").unwrap();
        src.finish().unwrap();
        let mut buf = [0u8; 5];
        crate::source::ByteSource::read_exact_at(&src, 6, &mut buf).unwrap();
        assert_eq!(&buf, b"world");
    }

    #[test]
    fn without_a_store_the_budget_is_an_error() {
        let mut v: SpillVec<u32> = SpillVec::new(Some(0), None);
        let r: io::Result<()> = (0..PAGE as u32 + 1).try_for_each(|i| v.push(i));
        assert!(r.is_err());
    }
}
