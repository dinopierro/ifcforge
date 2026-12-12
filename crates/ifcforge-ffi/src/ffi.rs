// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The C boundary: the only `unsafe` code of this crate.
//!
//! Why: C (and every language binding through it) calls Rust through
//! exported functions, `#[unsafe(no_mangle)] extern "C"`, receiving raw
//! pointers. This module keeps the unsafe operations to a few helpers and
//! checks what it can:
//! - every handle (`IfcSchemas*`, `IfcModel*`) and every string or byte
//!   buffer this library returns is recorded in a table when created and
//!   removed when freed; a pointer not in the table, of the wrong kind, or
//!   already freed is refused with `IFC_ERR_ARGUMENT` instead of being
//!   dereferenced, so wrong calls cannot corrupt memory or double-free;
//! - strings received must be NUL-terminated (the header says so) and are
//!   checked to be UTF-8; buffers received are read or written only within
//!   the length given with them; NULL is refused where not allowed;
//! - no panic crosses the boundary: each call runs under `catch_unwind`
//!   and a panic becomes `IFC_ERR_PANIC`.
//!
//! What cannot be checked: that a buffer pointer and its length describe
//! memory the caller owns, and that a handle is not used by two threads at
//! once (see the header).
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Mutex;

use ifcforge_model::Value;

use crate::{ERR_PANIC, Error, Handle, Progress, Result, Schemas, argument};

/// What a recorded pointer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Schemas,
    Model,
    Text,
    Bytes(usize),
    Buffer(usize),
}

static LIVE: Mutex<Option<HashMap<usize, Kind>>> = Mutex::new(None);

fn with_live<T>(f: impl FnOnce(&mut HashMap<usize, Kind>) -> T) -> T {
    let mut g = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(HashMap::new))
}

fn record(p: usize, k: Kind) {
    with_live(|m| m.insert(p, k));
}

fn is_live(p: usize, k: Kind) -> bool {
    with_live(|m| m.get(&p) == Some(&k))
}

fn forget(p: usize, k: Kind) -> bool {
    with_live(|m| {
        if m.get(&p) == Some(&k) {
            m.remove(&p);
            true
        } else {
            false
        }
    })
}

thread_local! {
    static LAST: RefCell<(i32, CString)> = RefCell::new((0, CString::default()));
}

fn set_last(e: &Error) {
    let msg = CString::new(e.message.replace('\0', " ")).unwrap_or_default();
    LAST.with(|l| *l.borrow_mut() = (e.code, msg));
}

/// Runs `f`, turning errors and panics into `fail` and the last error.
fn guard<T>(fail: T, f: impl FnOnce() -> Result<T>) -> T {
    LAST.with(|l| *l.borrow_mut() = (0, CString::default()));
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            set_last(&e);
            fail
        }
        Err(_) => {
            set_last(&Error {
                code: ERR_PANIC,
                message: "internal error (panic): please report it".into(),
            });
            fail
        }
    }
}

/// A status code: 0, or the code of the error.
fn status(f: impl FnOnce() -> Result<()>) -> i32 {
    match guard(false, || f().map(|()| true)) {
        true => 0,
        false => LAST.with(|l| l.borrow().0),
    }
}

// --- Receiving ------------------------------------------------------------

fn text<'a>(p: *const c_char, what: &str) -> Result<&'a str> {
    if p.is_null() {
        return Err(argument(format!("{what} is NULL")));
    }
    // SAFETY: the header requires a NUL-terminated string, alive for the
    // call; it is only read.
    let c = unsafe { CStr::from_ptr(p) };
    c.to_str()
        .map_err(|_| argument(format!("{what} is not UTF-8")))
}

fn optional_text<'a>(p: *const c_char, what: &str) -> Result<Option<&'a str>> {
    if p.is_null() {
        Ok(None)
    } else {
        text(p, what).map(Some)
    }
}

fn bytes<'a>(p: *const u8, len: usize, what: &str) -> Result<&'a [u8]> {
    if len == 0 {
        return Ok(&[]);
    }
    if p.is_null() {
        return Err(argument(format!("{what} is NULL")));
    }
    if len > isize::MAX as usize {
        return Err(argument(format!("{what} is too long")));
    }
    // SAFETY: the header requires `len` readable bytes at `p`, alive for
    // the call; they are only read.
    Ok(unsafe { std::slice::from_raw_parts(p, len) })
}

fn ids_out<'a>(p: *mut u64, cap: usize) -> Result<&'a mut [u64]> {
    if cap == 0 {
        return Ok(&mut []);
    }
    if p.is_null() {
        return Err(argument("the output buffer is NULL"));
    }
    if !p.is_aligned() {
        return Err(argument("the output buffer is not aligned to 8 bytes"));
    }
    if cap > isize::MAX as usize / 8 {
        return Err(argument("the output capacity is too large"));
    }
    // SAFETY: the header requires room for `cap` ids at `p`, which this
    // call alone writes.
    Ok(unsafe { std::slice::from_raw_parts_mut(p, cap) })
}

fn put<T>(p: *mut T, v: T, what: &str) -> Result<()> {
    if p.is_null() {
        return Err(argument(format!("{what} is NULL")));
    }
    if !p.is_aligned() {
        return Err(argument(format!("{what} is not aligned")));
    }
    // SAFETY: the header requires `p` to point to writable storage for a
    // `T`; it is written once.
    unsafe { p.write(v) };
    Ok(())
}

fn schemas<'a>(p: *mut c_void) -> Result<&'a mut Schemas> {
    if !is_live(p as usize, Kind::Schemas) {
        return Err(argument("not a live IfcSchemas handle"));
    }
    // SAFETY: recorded when made by `Box::into_raw` of a `Schemas` and
    // not freed since (freeing removes it); one thread at a time.
    Ok(unsafe { &mut *(p as *mut Schemas) })
}

fn model<'a>(p: *const c_void) -> Result<&'a Handle> {
    if !is_live(p as usize, Kind::Model) {
        return Err(argument("not a live IfcModel handle"));
    }
    // SAFETY: as for `schemas`, for a `Handle`.
    Ok(unsafe { &*(p as *const Handle) })
}

fn model_mut<'a>(p: *mut c_void) -> Result<&'a mut Handle> {
    if !is_live(p as usize, Kind::Model) {
        return Err(argument("not a live IfcModel handle"));
    }
    // SAFETY: as for `schemas`, for a `Handle`.
    Ok(unsafe { &mut *(p as *mut Handle) })
}

// --- Giving ---------------------------------------------------------------

fn give_text(s: String) -> Result<*mut c_char> {
    let c = CString::new(s).map_err(|_| argument("a NUL character in a returned string"))?;
    let p = c.into_raw();
    record(p as usize, Kind::Text);
    Ok(p)
}

fn give_handle<T>(v: T, k: Kind) -> *mut c_void {
    let p = Box::into_raw(Box::new(v)) as *mut c_void;
    record(p as usize, k);
    p
}

/// Progress callback: stage, done, total (0: unknown), detail, user data.
pub type ProgressCallback =
    Option<extern "C" fn(*const c_char, u64, u64, *const c_char, *mut c_void)>;

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "ifcforge")]
unsafe extern "C" {
    /// The JavaScript host's progress function (WebAssembly only).
    fn progress(
        stage: *const u8,
        stage_len: usize,
        done: f64,
        total: f64,
        detail: *const u8,
        detail_len: usize,
        user: usize,
    );
}

fn progress_of(cb: ProgressCallback, user: *mut c_void) -> Option<Progress> {
    match cb {
        Some(f) => Some(Rc::new(move |stage: &str, done, total, detail: &str| {
            let s = CString::new(stage).unwrap_or_default();
            let d = CString::new(detail.replace('\0', " ")).unwrap_or_default();
            f(s.as_ptr(), done, total, d.as_ptr(), user);
        })),
        #[cfg(target_arch = "wasm32")]
        None if !user.is_null() => Some(Rc::new(move |stage: &str, done, total, detail: &str| {
            // SAFETY: the import reads the two strings, which are alive
            // for the call, within the lengths given.
            unsafe {
                progress(
                    stage.as_ptr(),
                    stage.len(),
                    done as f64,
                    total as f64,
                    detail.as_ptr(),
                    detail.len(),
                    user as usize,
                )
            }
        })),
        None => None,
    }
}

/// Reads up to `len` bytes at `offset` of the host's file into `buf`;
/// returns the bytes read (0 at the end) or -1.
pub type ReadCallback = Option<extern "C" fn(*mut c_void, u64, *mut u8, usize) -> i64>;
/// Writes `len` bytes at `offset` of the host's spill device; 0 on success.
pub type SpillWriteCallback = Option<extern "C" fn(*mut c_void, u64, *const u8, usize) -> i32>;
/// Reads exactly `len` bytes at `offset` of the spill device; 0 on success.
pub type SpillReadCallback = Option<extern "C" fn(*mut c_void, u64, *mut u8, usize) -> i32>;
/// Receives the next `len` bytes written; 0 on success.
pub type WriteCallback = Option<extern "C" fn(*mut c_void, *const u8, usize) -> i32>;

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "ifcforge")]
unsafe extern "C" {
    /// The host's file: bytes read into `ptr`, or -1 (WebAssembly only).
    #[link_name = "read"]
    fn host_read(user: usize, offset: f64, ptr: *mut u8, len: usize) -> i32;
    /// The host's spill device: 0 on success.
    #[link_name = "spill_write"]
    fn host_spill_write(user: usize, offset: f64, ptr: *const u8, len: usize) -> i32;
    #[link_name = "spill_read"]
    fn host_spill_read(user: usize, offset: f64, ptr: *mut u8, len: usize) -> i32;
    /// The host's output: 0 on success.
    #[link_name = "write"]
    fn host_write(user: usize, ptr: *const u8, len: usize) -> i32;
}

/// How the host is reached: C function pointers, or (WebAssembly) the
/// module's imports with a token.
#[derive(Clone, Copy)]
enum Host<F> {
    C(F, usize),
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    Import(usize),
}

/// Function pointer `f`, or the imports when `f` is NULL and `user` is
/// not (WebAssembly).
fn host<F>(f: Option<F>, user: *mut c_void, what: &str) -> Result<Host<F>> {
    match f {
        Some(f) => Ok(Host::C(f, user as usize)),
        #[cfg(target_arch = "wasm32")]
        None if !user.is_null() => Ok(Host::Import(user as usize)),
        None => Err(argument(format!("{what} is NULL"))),
    }
}

/// A file of the host, read through a callback.
struct HostFile {
    len: u64,
    read: Host<extern "C" fn(*mut c_void, u64, *mut u8, usize) -> i64>,
}

impl ifcforge_step::ByteSource for HostFile {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        let n: i64 = match self.read {
            Host::C(f, user) => f(user as *mut c_void, offset, buf.as_mut_ptr(), buf.len()),
            #[cfg(target_arch = "wasm32")]
            // SAFETY: the import writes at most `buf.len()` bytes at the
            // pointer, which this call alone borrows.
            Host::Import(user) => unsafe {
                i64::from(host_read(user, offset as f64, buf.as_mut_ptr(), buf.len()))
            },
            #[cfg(not(target_arch = "wasm32"))]
            Host::Import(_) => -1,
        };
        if n < 0 || n as usize > buf.len() {
            return Err(std::io::Error::other("the host could not read its file"));
        }
        Ok(n as usize)
    }
}

/// The spill device of the host.
struct HostDevice {
    write: Host<extern "C" fn(*mut c_void, u64, *const u8, usize) -> i32>,
    read: Host<extern "C" fn(*mut c_void, u64, *mut u8, usize) -> i32>,
}

impl ifcforge_step::spill::BlockDevice for HostDevice {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> std::io::Result<()> {
        let r = match self.write {
            Host::C(f, user) => f(user as *mut c_void, offset, data.as_ptr(), data.len()),
            #[cfg(target_arch = "wasm32")]
            // SAFETY: the import reads `data.len()` bytes at the pointer.
            Host::Import(user) => unsafe {
                host_spill_write(user, offset as f64, data.as_ptr(), data.len())
            },
            #[cfg(not(target_arch = "wasm32"))]
            Host::Import(_) => -1,
        };
        if r == 0 {
            Ok(())
        } else {
            Err(std::io::Error::other(
                "writing the host's spill store failed",
            ))
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        let r = match self.read {
            Host::C(f, user) => f(user as *mut c_void, offset, buf.as_mut_ptr(), buf.len()),
            #[cfg(target_arch = "wasm32")]
            // SAFETY: the import writes `buf.len()` bytes at the pointer.
            Host::Import(user) => unsafe {
                host_spill_read(user, offset as f64, buf.as_mut_ptr(), buf.len())
            },
            #[cfg(not(target_arch = "wasm32"))]
            Host::Import(_) => -1,
        };
        if r == 0 {
            Ok(())
        } else {
            Err(std::io::Error::other(
                "reading the host's spill store failed",
            ))
        }
    }
}

/// The host's output.
struct HostOutput(Host<extern "C" fn(*mut c_void, *const u8, usize) -> i32>);

impl std::io::Write for HostOutput {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let r = match self.0 {
            Host::C(f, user) => f(user as *mut c_void, data.as_ptr(), data.len()),
            #[cfg(target_arch = "wasm32")]
            // SAFETY: the import reads `data.len()` bytes at the pointer.
            Host::Import(user) => unsafe { host_write(user, data.as_ptr(), data.len()) },
            #[cfg(not(target_arch = "wasm32"))]
            Host::Import(_) => -1,
        };
        if r == 0 {
            Ok(data.len())
        } else {
            Err(std::io::Error::other("the host could not take the output"))
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// --- Exports --------------------------------------------------------------

/// The library version (static string).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_version() -> *const c_char {
    concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr() as *const c_char
}

/// The code of the last error on this thread (0: the last call succeeded).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_last_error_code() -> i32 {
    LAST.with(|l| l.borrow().0)
}

/// The message of the last error on this thread, valid until the next call
/// on this thread ("" when the last call succeeded).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_last_error() -> *const c_char {
    LAST.with(|l| l.borrow().1.as_ptr())
}

/// Frees a string returned by the library (NULL is ignored).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_string_free(s: *mut c_char) {
    if s.is_null() || !forget(s as usize, Kind::Text) {
        return;
    }
    // SAFETY: recorded when made by `CString::into_raw`, now forgotten so
    // it is retaken once.
    drop(unsafe { CString::from_raw(s) });
}

/// Frees bytes returned by the library, with their length.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_bytes_free(p: *mut u8, len: usize) {
    if p.is_null() || !forget(p as usize, Kind::Bytes(len)) {
        return;
    }
    // SAFETY: recorded when made by `Box::<[u8]>::into_raw` with this
    // length, now forgotten so it is retaken once.
    drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, len)) });
}

/// Allocates `len` bytes, aligned for any value the API reads or writes
/// (8 bytes), for a host that must place data in the library's memory
/// (WebAssembly); free with `ifc_dealloc` and the same length.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_alloc(len: usize) -> *mut u8 {
    guard(std::ptr::null_mut(), || {
        let words = len.max(1).div_ceil(8);
        let b = vec![0u64; words].into_boxed_slice();
        let p = Box::into_raw(b) as *mut u8;
        record(p as usize, Kind::Buffer(words));
        Ok(p)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_dealloc(p: *mut u8, len: usize) {
    let words = len.max(1).div_ceil(8);
    if p.is_null() || !forget(p as usize, Kind::Buffer(words)) {
        return;
    }
    // SAFETY: recorded when made by `ifc_alloc` as `words` u64s.
    drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(p as *mut u64, words)) });
}

/// The registered IFC schemas as JSON.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_schema_registry_json() -> *mut c_char {
    guard(std::ptr::null_mut(), || give_text(crate::registry_json()))
}

/// The registry id of the schema of a file in memory (free the string).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_detect_schema(data: *const u8, len: usize) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let data = bytes(data, len, "data")?;
        give_text(crate::detect_schema(&data)?)
    })
}

/// The registry id of the schema of the file at `path` (free the string).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_detect_schema_file(path: *const c_char) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let path = text(path, "path")?;
        let source = ifcforge_step::FileSource::open(std::path::Path::new(path)).map_err(|e| {
            Error::from(ifcforge_model::ModelError::Io(format!(
                "cannot open {path}: {e}"
            )))
        })?;
        give_text(crate::detect_schema(&source)?)
    })
}

/// The registry id of the schema of a host file, `len` bytes long, read a
/// slice at a time through `read` (free the string). An ifcZIP of any size
/// is read where its directory is, at the end.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_detect_schema_reader(
    len: u64,
    read: ReadCallback,
    read_user: *mut c_void,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let file = HostFile {
            len,
            read: host(read, read_user, "read")?,
        };
        let source = ifcforge_step::CachedSource::new(file, 1 << 20);
        give_text(crate::detect_schema(&source)?)
    })
}

/// A schema library reading `<dir>/<id>.exp` (`dir` may be NULL).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_schemas_new(dir: *const c_char) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        let lib = match optional_text(dir, "dir")? {
            Some(d) => ifcforge_model::SchemaLibrary::new(d),
            None => ifcforge_model::SchemaLibrary::empty(),
        };
        Ok(give_handle(Schemas { lib, spill: None }, Kind::Schemas))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_schemas_add_dir(s: *mut c_void, dir: *const c_char) -> i32 {
    status(|| {
        let dir = text(dir, "dir")?;
        schemas(s)?.lib.add_dir(dir);
        Ok(())
    })
}

/// Gives the EXPRESS text of registered schema `id` (`len` bytes, UTF-8).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_schemas_add_text(
    s: *mut c_void,
    id: *const c_char,
    express: *const u8,
    len: usize,
) -> i32 {
    status(|| {
        let id = text(id, "id")?;
        let t = std::str::from_utf8(bytes(express, len, "express")?)
            .map_err(|_| argument("the EXPRESS text is not UTF-8"))?;
        Ok(schemas(s)?.lib.add_text(id, t.to_string())?)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_schemas_free(s: *mut c_void) {
    if s.is_null() || !forget(s as usize, Kind::Schemas) {
        return;
    }
    // SAFETY: made by `give_handle` for a `Schemas`, now forgotten.
    drop(unsafe { Box::from_raw(s as *mut Schemas) });
}

/// Sets where the models opened (or created) with `s` from now on spill
/// beyond their memory budget: a device of the host read and written at
/// offsets. Both callbacks NULL and `user` NULL: temporary files (the
/// default). In WebAssembly, both NULL and `user` not NULL: the imports
/// `ifcforge.spill_write` and `ifcforge.spill_read`, given `user`.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_schemas_set_spill(
    s: *mut c_void,
    write: SpillWriteCallback,
    read: SpillReadCallback,
    user: *mut c_void,
) -> i32 {
    status(|| {
        let lib = schemas(s)?;
        if write.is_none() && read.is_none() && user.is_null() {
            lib.spill = None;
            return Ok(());
        }
        let device = HostDevice {
            write: host(write, user, "write")?,
            read: host(read, user, "read")?,
        };
        lib.spill = Some(ifcforge_step::spill::ChunkedStores::new(Box::new(device)).factory());
        Ok(())
    })
}

/// Opens a file of the host, `len` bytes long, read a slice at a time
/// through `read` (called with `read_user`) while the model lives. In
/// WebAssembly, `read` NULL and `read_user` not NULL: the import
/// `ifcforge.read`.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn ifc_model_open_reader(
    s: *mut c_void,
    len: u64,
    read: ReadCallback,
    read_user: *mut c_void,
    strict: i32,
    memory_budget: u64,
    progress: ProgressCallback,
    user: *mut c_void,
) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        let file = HostFile {
            len,
            read: host(read, read_user, "read")?,
        };
        // Instances are read back one at a time, each read a call to the
        // host (a slice of a browser File costs about 0.2 ms): from blocks
        // kept in memory, a quarter of the budget, 1 to 32 MiB.
        let cache = if memory_budget == 0 {
            32 << 20
        } else {
            (memory_budget / 4).clamp(1 << 20, 32 << 20) as usize
        };
        let source = ifcforge_step::CachedSource::new(file, cache);
        let lib = schemas(s)?;
        let h = crate::open(
            lib,
            Box::new(source),
            strict != 0,
            memory_budget,
            progress_of(progress, user),
        )?;
        Ok(give_handle(h, Kind::Model))
    })
}

/// Opens a file (STEP, ifcXML, ifcZIP). `memory_budget`: bytes, 0 for no
/// limit. `progress` may be NULL.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_open(
    s: *mut c_void,
    path: *const c_char,
    strict: i32,
    memory_budget: u64,
    progress: ProgressCallback,
    user: *mut c_void,
) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        let path = text(path, "path")?;
        let lib = schemas(s)?;
        let source = ifcforge_step::FileSource::open(std::path::Path::new(path)).map_err(|e| {
            Error::from(ifcforge_model::ModelError::Io(format!(
                "cannot open {path}: {e}"
            )))
        })?;
        let h = crate::open(
            lib,
            Box::new(source),
            strict != 0,
            memory_budget,
            progress_of(progress, user),
        )?;
        Ok(give_handle(h, Kind::Model))
    })
}

/// Opens IFC5 (IFCX) files as layers of one model: `count` paths, the
/// first the weakest.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_open_layers(
    s: *mut c_void,
    paths: *const *const c_char,
    count: u32,
    strict: i32,
    memory_budget: u64,
    progress: ProgressCallback,
    user: *mut c_void,
) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        if paths.is_null() || count == 0 {
            return Err(argument("no layer to open"));
        }
        // SAFETY: the caller gives an array of `count` C strings, as the
        // header documents; each one is checked by `text`.
        let ptrs = unsafe { std::slice::from_raw_parts(paths, count as usize) };
        let mut sources: Vec<ifcforge_model::Source> = Vec::with_capacity(ptrs.len());
        for &p in ptrs {
            let path = text(p, "path")?;
            let f = ifcforge_step::FileSource::open(std::path::Path::new(path)).map_err(|e| {
                Error::from(ifcforge_model::ModelError::Io(format!(
                    "cannot open {path}: {e}"
                )))
            })?;
            sources.push(Box::new(f));
        }
        let lib = schemas(s)?;
        let h = crate::open_layers(
            lib,
            sources,
            strict != 0,
            memory_budget,
            progress_of(progress, user),
        )?;
        Ok(give_handle(h, Kind::Model))
    })
}

/// Opens IFC5 (IFCX) files of the host as layers of one model: `count`
/// files, `lens[i]` bytes long, read through `read` with `read_users[i]`
/// while the model is built (not after).
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn ifc_model_open_layers_reader(
    s: *mut c_void,
    count: u32,
    lens: *const u64,
    read: ReadCallback,
    read_users: *const *mut c_void,
    strict: i32,
    memory_budget: u64,
    progress: ProgressCallback,
    user: *mut c_void,
) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        if lens.is_null() || read_users.is_null() || count == 0 {
            return Err(argument("no layer to open"));
        }
        // SAFETY: the caller gives two arrays of `count` elements, as the
        // header documents.
        let (lens, users) = unsafe {
            (
                std::slice::from_raw_parts(lens, count as usize),
                std::slice::from_raw_parts(read_users, count as usize),
            )
        };
        let cache = if memory_budget == 0 {
            8 << 20
        } else {
            (memory_budget / 16).clamp(1 << 20, 8 << 20) as usize
        };
        let mut sources: Vec<ifcforge_model::Source> = Vec::with_capacity(lens.len());
        for (&len, &u) in lens.iter().zip(users) {
            let file = HostFile {
                len,
                read: host(read, u, "read")?,
            };
            sources.push(Box::new(ifcforge_step::CachedSource::new(file, cache)));
        }
        let lib = schemas(s)?;
        let h = crate::open_layers(
            lib,
            sources,
            strict != 0,
            memory_budget,
            progress_of(progress, user),
        )?;
        Ok(give_handle(h, Kind::Model))
    })
}

/// Opens `len` bytes of a file in memory (copied).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_open_memory(
    s: *mut c_void,
    data: *const u8,
    len: usize,
    strict: i32,
    memory_budget: u64,
    progress: ProgressCallback,
    user: *mut c_void,
) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        let data = bytes(data, len, "data")?.to_vec();
        let lib = schemas(s)?;
        let h = crate::open(
            lib,
            Box::new(data),
            strict != 0,
            memory_budget,
            progress_of(progress, user),
        )?;
        Ok(give_handle(h, Kind::Model))
    })
}

/// A buffer made by `ifc_alloc`, owned by a model as its source.
struct OwnedBuffer {
    words: Box<[u64]>,
    len: usize,
}

impl ifcforge_step::ByteSource for OwnedBuffer {
    fn len(&self) -> u64 {
        self.len as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        // SAFETY: `len` bytes of the allocation of `words` (at least
        // `len` bytes long), read as bytes, which any memory can be.
        let bytes =
            unsafe { std::slice::from_raw_parts(self.words.as_ptr() as *const u8, self.len) };
        bytes.read_at(offset, buf)
    }
}

/// Opens a file the host placed in a buffer from `ifc_alloc(len)`, which
/// the model then owns (no copy): do not free it, whatever the result.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_open_buffer(
    s: *mut c_void,
    data: *mut u8,
    len: usize,
    strict: i32,
    memory_budget: u64,
    progress: ProgressCallback,
    user: *mut c_void,
) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        let words = len.max(1).div_ceil(8);
        if data.is_null() || !forget(data as usize, Kind::Buffer(words)) {
            return Err(argument(
                "data is not a live buffer of ifc_alloc with this length",
            ));
        }
        // SAFETY: recorded when made by `ifc_alloc` as `words` u64s, now
        // forgotten so it is retaken once.
        let words =
            unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(data as *mut u64, words)) };
        let lib = schemas(s)?;
        let source = OwnedBuffer { words, len };
        let h = crate::open(
            lib,
            Box::new(source),
            strict != 0,
            memory_budget,
            progress_of(progress, user),
        )?;
        Ok(give_handle(h, Kind::Model))
    })
}

/// An empty model of `schema` (a registry id or a FILE_SCHEMA name).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_new(
    s: *mut c_void,
    schema: *const c_char,
    memory_budget: u64,
) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        let schema = text(schema, "schema")?;
        let h = crate::new_model(schemas(s)?, schema, memory_budget)?;
        Ok(give_handle(h, Kind::Model))
    })
}

/// The model migrated to schema `target` (registry id, FILE_SCHEMA name,
/// or IFC2X3 / IFC4 / IFC4X3): a new model; `m` is unchanged. The report
/// goes to `*report_json` and `*report_html` (each may be NULL; freed
/// with `ifc_string_free`).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_migrate(
    m: *const c_void,
    s: *mut c_void,
    target: *const c_char,
    tables: i32,
    memory_budget: u64,
    validate: i32,
    progress: ProgressCallback,
    user: *mut c_void,
    report_json: *mut *mut c_char,
    report_html: *mut *mut c_char,
) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        let target = text(target, "target")?;
        let h = model(m)?;
        let lib = schemas(s)?;
        let (out, json, html) = crate::migrate(
            h,
            lib,
            target,
            tables != 0,
            memory_budget,
            validate != 0,
            progress_of(progress, user),
        )?;
        let json = give_text(json)?;
        let html = give_text(html)?;
        // SAFETY: each out pointer is either NULL or points to a `char *`
        // the caller owns, as the header documents.
        unsafe {
            if report_json.is_null() {
                ifc_string_free(json);
            } else {
                *report_json = json;
            }
            if report_html.is_null() {
                ifc_string_free(html);
            } else {
                *report_html = html;
            }
        }
        Ok(give_handle(out, Kind::Model))
    })
}

/// Models of one project federated into a new model: `models` is an array
/// of `count` model handles, the first being the base; `options` is JSON
/// (NULL: the defaults). The report (JSON) goes to `*report_json` (may be
/// NULL; freed with `ifc_string_free`).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_federate(
    models: *const *const c_void,
    count: u32,
    s: *mut c_void,
    options: *const c_char,
    memory_budget: u64,
    progress: ProgressCallback,
    user: *mut c_void,
    report_json: *mut *mut c_char,
) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        if models.is_null() || count == 0 {
            return Err(argument("no model to federate"));
        }
        // SAFETY: the caller gives an array of `count` pointers, as the
        // header documents; each one is checked as a live handle below.
        let ptrs = unsafe { std::slice::from_raw_parts(models, count as usize) };
        let mut handles = Vec::with_capacity(ptrs.len());
        for &p in ptrs {
            handles.push(model(p)?);
        }
        let options = if options.is_null() {
            ""
        } else {
            text(options, "options")?
        };
        let lib = schemas(s)?;
        let (out, json) = crate::federate(
            &handles,
            lib,
            options,
            memory_budget,
            progress_of(progress, user),
        )?;
        let json = give_text(json)?;
        // SAFETY: `report_json` is NULL or points to a `char *` the caller
        // owns, as the header documents.
        unsafe {
            if report_json.is_null() {
                ifc_string_free(json);
            } else {
                *report_json = json;
            }
        }
        Ok(give_handle(out, Kind::Model))
    })
}

/// What migrating a model of schema `from` to `to` changes (JSON array).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_migration_preview_json(
    s: *mut c_void,
    from: *const c_char,
    to: *const c_char,
    tables: i32,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let from = text(from, "from")?;
        let to = text(to, "to")?;
        give_text(crate::migration_preview_json(
            schemas(s)?,
            from,
            to,
            tables != 0,
        )?)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_free(m: *mut c_void) {
    if m.is_null() || !forget(m as usize, Kind::Model) {
        return;
    }
    // SAFETY: made by `give_handle` for a `Handle`, now forgotten.
    drop(unsafe { Box::from_raw(m as *mut Handle) });
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_info_json(m: *const c_void) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        give_text(crate::info_json(model(m)?))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_set_header_json(m: *mut c_void, json: *const c_char) -> i32 {
    status(|| crate::set_header_json(model_mut(m)?, text(json, "json")?))
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_count(m: *const c_void) -> i64 {
    guard(-1, || Ok(model(m)?.model.len() as i64))
}

/// Writes up to `cap` ids into `out`; returns how many there are (-1 on
/// error). Call with `cap` 0 to learn the size.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_ids(m: *const c_void, out: *mut u64, cap: usize) -> i64 {
    guard(-1, || {
        let h = model(m)?;
        Ok(crate::fill(h.model.ids(), ids_out(out, cap)?) as i64)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_instances_of(
    m: *const c_void,
    entity: *const c_char,
    subtypes: i32,
    out: *mut u64,
    cap: usize,
) -> i64 {
    guard(-1, || {
        let h = model(m)?;
        let ids = h
            .model
            .instances_of(text(entity, "entity")?, subtypes != 0)?;
        Ok(crate::fill(ids.into_iter(), ids_out(out, cap)?) as i64)
    })
}

/// 1 if `#id` exists, 0 if not, -1 on error.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_contains(m: *const c_void, id: u64) -> i32 {
    guard(-1, || Ok(i32::from(model(m)?.model.contains(id))))
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_entity_name(m: *const c_void, id: u64) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        give_text(model(m)?.model.entity_name(id)?)
    })
}

/// 1 if `#id` is an `entity` (or a subtype), 0 if not, -1 on error.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_is_kind_of(m: *const c_void, id: u64, entity: *const c_char) -> i32 {
    guard(-1, || {
        Ok(i32::from(
            model(m)?.model.is_kind_of(id, text(entity, "entity")?)?,
        ))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_attributes_json(
    m: *const c_void,
    entity: *const c_char,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        give_text(crate::attributes_json(model(m)?, text(entity, "entity")?)?)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_instance_json(m: *const c_void, id: u64) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        give_text(crate::instance_json(model(m)?, id)?)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_get_json(
    m: *const c_void,
    id: u64,
    attribute: *const c_char,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        give_text(crate::get_json(
            model(m)?,
            id,
            text(attribute, "attribute")?,
        )?)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_set_json(
    m: *mut c_void,
    id: u64,
    attribute: *const c_char,
    json: *const c_char,
) -> i32 {
    status(|| {
        crate::set_json(
            model_mut(m)?,
            id,
            text(attribute, "attribute")?,
            text(json, "json")?,
        )
    })
}

/// Creates an instance; returns its id, or 0 on error.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_create_json(
    m: *mut c_void,
    entity: *const c_char,
    attributes: *const c_char,
) -> u64 {
    guard(0, || {
        let attrs = optional_text(attributes, "attributes")?.unwrap_or("");
        crate::create_json(model_mut(m)?, text(entity, "entity")?, attrs)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_delete(m: *mut c_void, id: u64) -> i32 {
    status(|| Ok(model_mut(m)?.model.delete(id)?))
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_used_in(
    m: *const c_void,
    id: u64,
    role: *const c_char,
    out: *mut u64,
    cap: usize,
) -> i64 {
    guard(-1, || {
        let role = optional_text(role, "role")?.unwrap_or("");
        let ids = crate::used_in(model(m)?, id, role)?;
        Ok(crate::fill(ids.into_iter(), ids_out(out, cap)?) as i64)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_validate_json(
    m: *const c_void,
    rules: i32,
    max_items: u32,
    progress: ProgressCallback,
    user: *mut c_void,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let report = crate::validate_json(
            model(m)?,
            rules != 0,
            max_items as usize,
            progress_of(progress, user),
        )?;
        give_text(report)
    })
}

/// The model in `format` (IFC_FORMAT_*), in memory: `*data` and `*len`,
/// freed with `ifc_bytes_free`.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_write(
    m: *const c_void,
    format: i32,
    data: *mut *mut u8,
    len: *mut usize,
) -> i32 {
    status(|| {
        if data.is_null() || len.is_null() {
            return Err(argument("data or len is NULL"));
        }
        if !data.is_aligned() || !len.is_aligned() {
            return Err(argument("data or len is not aligned"));
        }
        let out = crate::write(model(m)?, format)?.into_boxed_slice();
        let n = out.len();
        let p = Box::into_raw(out) as *mut u8;
        record(p as usize, Kind::Bytes(n));
        put(data, p, "data")?;
        put(len, n, "len")
    })
}

/// Writes the model in `format` a piece at a time to `write` (called with
/// `user`), without holding the output in memory. In WebAssembly, `write`
/// NULL and `user` not NULL: the import `ifcforge.write`.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_write_to(
    m: *const c_void,
    format: i32,
    write: WriteCallback,
    user: *mut c_void,
    progress: ProgressCallback,
    progress_user: *mut c_void,
) -> i32 {
    status(|| {
        let out = HostOutput(host(write, user, "write")?);
        let h = model(m)?;
        crate::with_write_progress(h, progress_of(progress, progress_user), || {
            crate::write_to(h, format, std::io::BufWriter::with_capacity(1 << 16, out))
        })
    })
}

/// Refuses (1) or allows (0) changes: SDAI read-only access.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_set_read_only(m: *mut c_void, read_only: i32) -> i32 {
    status(|| {
        model_mut(m)?.model.set_read_only(read_only != 0);
        Ok(())
    })
}

/// Starts a transaction: the changes until `ifc_model_commit` can be
/// undone together by `ifc_model_rollback`.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_begin(m: *mut c_void) -> i32 {
    status(|| Ok(model_mut(m)?.model.begin()?))
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_commit(m: *mut c_void) -> i32 {
    status(|| Ok(model_mut(m)?.model.commit()?))
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_rollback(m: *mut c_void) -> i32 {
    status(|| Ok(model_mut(m)?.model.rollback()?))
}

/// Elements of aggregate attribute `attribute` of `#id` (0 when unset).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_aggregate_len(
    m: *const c_void,
    id: u64,
    attribute: *const c_char,
) -> i64 {
    guard(-1, || {
        let a = text(attribute, "attribute")?;
        Ok(model(m)?.model.aggregate_len(id, a)? as i64)
    })
}

/// Element `index` (from 0) of an aggregate attribute, as JSON.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_aggregate_get_json(
    m: *const c_void,
    id: u64,
    attribute: *const c_char,
    index: usize,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let a = text(attribute, "attribute")?;
        give_text(crate::aggregate_get_json(model(m)?, id, a, index)?)
    })
}

fn put_element(
    m: *mut c_void,
    id: u64,
    attribute: *const c_char,
    index: i64,
    replace: bool,
    json: *const c_char,
) -> i32 {
    status(|| {
        let a = text(attribute, "attribute")?;
        let j = text(json, "json")?;
        crate::aggregate_put_json(model_mut(m)?, id, a, index, replace, j)
    })
}

/// Appends a JSON value to an aggregate attribute (an unset one becomes a
/// one-element aggregate). Elements are checked against the element type;
/// the size bounds are left to validation.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_aggregate_add_json(
    m: *mut c_void,
    id: u64,
    attribute: *const c_char,
    json: *const c_char,
) -> i32 {
    put_element(m, id, attribute, -1, false, json)
}

/// Inserts a JSON value before element `index` (`index` = length appends).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_aggregate_insert_json(
    m: *mut c_void,
    id: u64,
    attribute: *const c_char,
    index: usize,
    json: *const c_char,
) -> i32 {
    match i64::try_from(index) {
        Ok(i) => put_element(m, id, attribute, i, false, json),
        Err(_) => status(|| Err(argument("index is too large"))),
    }
}

/// Replaces element `index` with a JSON value.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_aggregate_set_json(
    m: *mut c_void,
    id: u64,
    attribute: *const c_char,
    index: usize,
    json: *const c_char,
) -> i32 {
    match i64::try_from(index) {
        Ok(i) => put_element(m, id, attribute, i, true, json),
        Err(_) => status(|| Err(argument("index is too large"))),
    }
}

/// Removes element `index`.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_aggregate_remove(
    m: *mut c_void,
    id: u64,
    attribute: *const c_char,
    index: usize,
) -> i32 {
    status(|| {
        let a = text(attribute, "attribute")?;
        Ok(model_mut(m)?.model.aggregate_remove(id, a, index)?)
    })
}

/// Instance `#id` alone validated (schema, WHERE rules, inverse
/// cardinalities...), as JSON like `ifc_model_validate_json`.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_validate_instance_json(
    m: *const c_void,
    id: u64,
    max_items: u32,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        give_text(crate::validate_instance_json(
            model(m)?,
            id,
            max_items as usize,
        )?)
    })
}

/// The schema: name, entities, types, global rules (JSON).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_schema_json(m: *const c_void) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        give_text(crate::schema_json(model(m)?))
    })
}

/// An entity: supertypes, subtypes, abstract, attributes, rules (JSON).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_entity_info_json(
    m: *const c_void,
    entity: *const c_char,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let e = text(entity, "entity")?;
        give_text(crate::entity_info_json(model(m)?, e)?)
    })
}

/// A defined type, enumeration or select (JSON).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_type_info_json(m: *const c_void, name: *const c_char) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let n = text(name, "name")?;
        give_text(crate::type_info_json(model(m)?, n)?)
    })
}

/// Writes the model to `path`, the format following the extension.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_save(
    m: *const c_void,
    path: *const c_char,
    progress: ProgressCallback,
    user: *mut c_void,
) -> i32 {
    status(|| {
        let path = text(path, "path")?;
        let h = model(m)?;
        crate::with_write_progress(h, progress_of(progress, user), || crate::save(h, path))
    })
}

// Typed shortcuts.

fn get_value(m: *const c_void, id: u64, attribute: *const c_char) -> Result<Value> {
    let v = model(m)?.model.get(id, text(attribute, "attribute")?)?;
    Ok(match v {
        Value::Typed(_, inner) => *inner,
        v => v,
    })
}

fn mismatch(v: &Value, want: &str) -> Error {
    Error::from(ifcforge_model::ModelError::Value(format!(
        "the value is {v:?}, not {want}"
    )))
}

/// `*out` gets a new string (free with `ifc_string_free`).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_get_string(
    m: *const c_void,
    id: u64,
    attribute: *const c_char,
    out: *mut *mut c_char,
) -> i32 {
    status(|| match get_value(m, id, attribute)? {
        Value::String(s) | Value::Enumeration(s) => {
            if out.is_null() {
                return Err(argument("out is NULL"));
            }
            let p = give_text(s)?;
            put(out, p, "out")
        }
        v => Err(mismatch(&v, "a string")),
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_get_integer(
    m: *const c_void,
    id: u64,
    attribute: *const c_char,
    out: *mut i64,
) -> i32 {
    status(|| match get_value(m, id, attribute)? {
        Value::Integer(i) => put(out, i, "out"),
        v => Err(mismatch(&v, "an integer")),
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_get_real(
    m: *const c_void,
    id: u64,
    attribute: *const c_char,
    out: *mut f64,
) -> i32 {
    status(|| match get_value(m, id, attribute)? {
        Value::Real(x) => put(out, x, "out"),
        Value::Integer(i) => put(out, i as f64, "out"),
        v => Err(mismatch(&v, "a number")),
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_get_ref(
    m: *const c_void,
    id: u64,
    attribute: *const c_char,
    out: *mut u64,
) -> i32 {
    status(|| match get_value(m, id, attribute)? {
        Value::Ref(r) => put(out, r, "out"),
        v => Err(mismatch(&v, "a reference")),
    })
}

fn set_value(m: *mut c_void, id: u64, attribute: *const c_char, v: Value) -> Result<()> {
    let attribute = text(attribute, "attribute")?;
    Ok(model_mut(m)?.model.set(id, attribute, v)?)
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_set_string(
    m: *mut c_void,
    id: u64,
    attribute: *const c_char,
    value: *const c_char,
) -> i32 {
    status(|| {
        set_value(
            m,
            id,
            attribute,
            Value::String(text(value, "value")?.to_string()),
        )
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_set_integer(
    m: *mut c_void,
    id: u64,
    attribute: *const c_char,
    value: i64,
) -> i32 {
    status(|| set_value(m, id, attribute, Value::Integer(value)))
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_set_real(
    m: *mut c_void,
    id: u64,
    attribute: *const c_char,
    value: f64,
) -> i32 {
    status(|| set_value(m, id, attribute, Value::Real(value)))
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_set_ref(
    m: *mut c_void,
    id: u64,
    attribute: *const c_char,
    value: u64,
) -> i32 {
    status(|| set_value(m, id, attribute, Value::Ref(value)))
}

#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_unset(m: *mut c_void, id: u64, attribute: *const c_char) -> i32 {
    status(|| set_value(m, id, attribute, Value::Null))
}

// --- Geometry ------------------------------------------------------------

/// The geometry of the model in `format` (IFC_GEOMETRY_*), in memory:
/// `*data` and `*len`, freed with `ifc_bytes_free`. `options` (JSON) may
/// be NULL.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_geometry_write(
    m: *const c_void,
    format: i32,
    options: *const c_char,
    data: *mut *mut u8,
    len: *mut usize,
    progress: ProgressCallback,
    progress_user: *mut c_void,
) -> i32 {
    status(|| {
        if data.is_null() || len.is_null() {
            return Err(argument("data or len is NULL"));
        }
        if !data.is_aligned() || !len.is_aligned() {
            return Err(argument("data or len is not aligned"));
        }
        let options = optional_text(options, "options")?;
        let out = crate::geometry_write(
            model(m)?,
            format,
            options,
            progress_of(progress, progress_user),
        )?
        .into_boxed_slice();
        let n = out.len();
        let p = Box::into_raw(out) as *mut u8;
        record(p as usize, Kind::Bytes(n));
        put(data, p, "data")?;
        put(len, n, "len")
    })
}

/// Writes the geometry in `format` a piece at a time to `write` (called
/// with `user`). In WebAssembly, `write` NULL and `user` not NULL: the
/// import `ifcforge.write`.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_geometry_write_to(
    m: *const c_void,
    format: i32,
    options: *const c_char,
    write: WriteCallback,
    user: *mut c_void,
    progress: ProgressCallback,
    progress_user: *mut c_void,
) -> i32 {
    status(|| {
        let out = HostOutput(host(write, user, "write")?);
        let options = optional_text(options, "options")?;
        crate::geometry_write_to(
            model(m)?,
            format,
            options,
            std::io::BufWriter::with_capacity(1 << 16, out),
            progress_of(progress, progress_user),
        )
    })
}

/// Streams every product's shape to `write` in the binary geometry stream
/// format (see the header).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_geometry_stream(
    m: *const c_void,
    options: *const c_char,
    write: WriteCallback,
    user: *mut c_void,
    progress: ProgressCallback,
    progress_user: *mut c_void,
) -> i32 {
    status(|| {
        let out = HostOutput(host(write, user, "write")?);
        let options = optional_text(options, "options")?;
        crate::geometry_stream_to(
            model(m)?,
            options,
            std::io::BufWriter::with_capacity(1 << 16, out),
            progress_of(progress, progress_user),
        )
    })
}

/// The shapes of the products `ids[0..count]` (every product when count
/// is 0) as JSON.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_geometry_json(
    m: *const c_void,
    ids: *const u64,
    count: usize,
    options: *const c_char,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let list: &[u64] = if count == 0 {
            &[]
        } else {
            if ids.is_null() || !ids.is_aligned() {
                return Err(argument("ids is NULL or not aligned"));
            }
            if count > isize::MAX as usize / 8 {
                return Err(argument("count is too large"));
            }
            // SAFETY: the caller gives `count` ids at `ids`, checked not NULL
            // and aligned above.
            unsafe { std::slice::from_raw_parts(ids, count) }
        };
        let options = optional_text(options, "options")?;
        give_text(crate::geometry_json(model(m)?, list, options)?)
    })
}

/// The image of the texture `texture` (PNG or JPEG) in `*data` and
/// `*len`, freed with `ifc_bytes_free`. `options` (JSON) may be NULL.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_texture(
    m: *const c_void,
    texture: u64,
    options: *const c_char,
    data: *mut *mut u8,
    len: *mut usize,
) -> i32 {
    status(|| {
        if data.is_null() || len.is_null() {
            return Err(argument("data or len is NULL"));
        }
        if !data.is_aligned() || !len.is_aligned() {
            return Err(argument("data or len is not aligned"));
        }
        let options = optional_text(options, "options")?;
        let out = crate::texture_image(model(m)?, texture, options)?.into_boxed_slice();
        let n = out.len();
        let p = Box::into_raw(out) as *mut u8;
        record(p as usize, Kind::Bytes(n));
        put(data, p, "data")?;
        put(len, n, "len")
    })
}

/// Units, georeferencing and site of the model as JSON.
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_location_json(m: *const c_void, options: *const c_char) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let options = optional_text(options, "options")?;
        give_text(crate::location_json(model(m)?, options)?)
    })
}

/// Runs the authoring operation `op` (`project`, `element`, ...) with its
/// arguments as JSON; returns the ids it created as JSON (free the
/// string).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_author_json(
    m: *mut c_void,
    op: *const c_char,
    args: *const c_char,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let op = text(op, "op")?;
        let args = optional_text(args, "args")?.unwrap_or("");
        give_text(crate::author_json(model_mut(m)?, op, args)?)
    })
}

/// Coordinate reference systems of the EPSG Dataset: `op` is `info`,
/// `find`, `toLatLon`, `toMap` or `mapConversion` (free the string).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_crs_json(op: *const c_char, args: *const c_char) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let op = text(op, "op")?;
        let args = optional_text(args, "args")?.unwrap_or("");
        give_text(crate::crs_json(op, args)?)
    })
}

/// `a op b` of two triangle meshes as JSON; `op` is `difference`,
/// `union` or `intersection` (free the string).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_mesh_boolean_json(
    a: *const c_char,
    b: *const c_char,
    op: *const c_char,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let (a, b, op) = (text(a, "a")?, text(b, "b")?, text(op, "op")?);
        give_text(crate::mesh_boolean_json(a, b, op)?)
    })
}

/// The shape of a product as one triangle mesh, JSON (free the string).
#[unsafe(no_mangle)]
pub extern "C" fn ifc_model_mesh_json(
    m: *const c_void,
    product: u64,
    options: *const c_char,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let options = optional_text(options, "options")?;
        give_text(crate::product_mesh_json(model(m)?, product, options)?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ERR_ARGUMENT;

    #[test]
    fn wrong_pointers_are_refused() {
        let fake = 0x1000 as *mut c_void;
        assert_eq!(ifc_model_count(fake), -1);
        assert_eq!(ifc_last_error_code(), ERR_ARGUMENT);
        assert!(ifc_model_info_json(std::ptr::null()).is_null());
        ifc_model_free(fake);
        ifc_string_free(0x2000 as *mut c_char);
        ifc_bytes_free(0x3000 as *mut u8, 4);
        let s = ifc_schemas_new(std::ptr::null());
        assert!(!s.is_null());
        assert_eq!(ifc_model_count(s), -1, "a schemas handle is not a model");
        ifc_schemas_free(s);
        ifc_schemas_free(s); // twice: ignored
        assert!(ifc_model_new(s, c"IFC4".as_ptr(), 0).is_null());
        let r = ifc_schema_registry_json();
        assert!(!r.is_null());
        ifc_string_free(r);
        ifc_string_free(r); // twice: ignored
    }
}
