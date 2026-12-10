// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The WebAssembly boundary, the only `unsafe` code of ifcforge.
//!
//! Why: a WebAssembly module talks to JavaScript only through exported and
//! imported functions, which Rust declares with `#[unsafe(no_mangle)]` and
//! `unsafe extern "C"`. This module keeps that to the minimum and checks
//! every pointer it receives:
//! - imports take a pointer into this module's own memory and a length,
//!   always obtained from a live Rust slice;
//! - exports receive buffers only through `alloc`, which hands out
//!   `Vec<u8>` capacity that this module owns, and `take`, which turns an
//!   allocation back into a `Vec<u8>` given the same pointer and length:
//!   both are recorded in a table and `take` refuses any other pair, so a
//!   wrong call from JavaScript cannot create an invalid `Vec`.
#![allow(unsafe_code)]

use std::cell::RefCell;

mod host {
    #[link(wasm_import_module = "host")]
    unsafe extern "C" {
        pub fn file_len() -> f64;
        pub fn file_read(offset: f64, ptr: *mut u8, len: u32) -> i32;
        pub fn progress(stage: u32, done: f64, total: f64, detail: *const u8, detail_len: u32);
        pub fn now() -> f64;
        pub fn spill_write(offset: f64, ptr: *const u8, len: u32) -> i32;
        pub fn spill_read(offset: f64, ptr: *mut u8, len: u32) -> i32;
    }
}

/// Length of the file being checked.
pub fn file_len() -> u64 {
    // SAFETY: no arguments; the host returns a number.
    unsafe { host::file_len() as u64 }
}

/// Reads from the file at `offset` into `buf`; bytes read, or `None`.
pub fn file_read(offset: u64, buf: &mut [u8]) -> Option<usize> {
    // SAFETY: `buf` is a live, exclusive slice of this module's memory and
    // the host writes at most `buf.len()` bytes into it.
    let n = unsafe { host::file_read(offset as f64, buf.as_mut_ptr(), buf.len() as u32) };
    usize::try_from(n).ok().filter(|&n| n <= buf.len())
}

/// Progress of a stage (`total` 0: unknown), with what is being done.
pub fn progress(stage: u32, done: u64, total: u64, detail: &str) {
    // SAFETY: numbers, and `detail`, a live slice the host only reads.
    unsafe {
        host::progress(
            stage,
            done as f64,
            total as f64,
            detail.as_ptr(),
            detail.len() as u32,
        )
    }
}

pub fn now() -> f64 {
    // SAFETY: no arguments.
    unsafe { host::now() }
}

/// Writes `data` to the spill file at `offset`.
pub fn spill_write(offset: u64, data: &[u8]) -> bool {
    // SAFETY: `data` is a live slice; the host only reads it.
    unsafe { host::spill_write(offset as f64, data.as_ptr(), data.len() as u32) == 0 }
}

/// Fills `buf` from the spill file at `offset`.
pub fn spill_read(offset: u64, buf: &mut [u8]) -> bool {
    // SAFETY: `buf` is a live, exclusive slice; the host writes at most
    // `buf.len()` bytes into it.
    unsafe { host::spill_read(offset as f64, buf.as_mut_ptr(), buf.len() as u32) == 0 }
}

thread_local! {
    /// Buffers handed to JavaScript: pointer, length, the buffer.
    static BUFFERS: RefCell<Vec<(usize, usize, Vec<u8>)>> = const { RefCell::new(Vec::new()) };
}

/// A buffer of `len` bytes for JavaScript to fill; give it back with
/// `take` (or `release`).
#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: u32) -> *mut u8 {
    let mut v = vec![0u8; len as usize];
    let ptr = v.as_mut_ptr();
    BUFFERS.with(|b| b.borrow_mut().push((ptr as usize, len as usize, v)));
    ptr
}

/// The buffer handed out by `alloc` at `ptr` with `len` bytes.
pub fn take(ptr: *const u8, len: u32) -> Option<Vec<u8>> {
    BUFFERS.with(|b| {
        let mut b = b.borrow_mut();
        let i = b
            .iter()
            .position(|&(p, l, _)| p == ptr as usize && l == len as usize)?;
        Some(b.swap_remove(i).2)
    })
}

/// Frees a buffer handed out by `alloc` (or a result).
#[unsafe(no_mangle)]
pub extern "C" fn release(ptr: *const u8, len: u32) {
    let _ = take(ptr, len);
}

/// Hands `data` to JavaScript: returns its pointer; its length is given by
/// `result_len`, and JavaScript frees it with `release`.
pub fn give(data: Vec<u8>) -> *const u8 {
    let ptr = data.as_ptr();
    let len = data.len();
    RESULT_LEN.with(|r| *r.borrow_mut() = len);
    BUFFERS.with(|b| b.borrow_mut().push((ptr as usize, len, data)));
    ptr
}

thread_local! {
    static RESULT_LEN: RefCell<usize> = const { RefCell::new(0) };
}

/// Length of the last result handed out.
#[unsafe(no_mangle)]
pub extern "C" fn result_len() -> u32 {
    RESULT_LEN.with(|r| *r.borrow() as u32)
}

/// Identifies the file: JSON, see `crate::identify_json`.
#[unsafe(no_mangle)]
pub extern "C" fn identify() -> *const u8 {
    give(crate::identify_json().into_bytes())
}

/// Checks the file. `options` and `schema` are buffers from `alloc`
/// (JSON options, EXPRESS text, possibly empty). Returns the JSON report;
/// the HTML report follows with `html`.
#[unsafe(no_mangle)]
pub extern "C" fn run(
    options: *const u8,
    options_len: u32,
    schema: *const u8,
    schema_len: u32,
) -> *const u8 {
    let options = take(options, options_len).unwrap_or_default();
    let schema = take(schema, schema_len).unwrap_or_default();
    give(crate::run_json(&options, &schema).into_bytes())
}

/// The HTML report of the last run.
#[unsafe(no_mangle)]
pub extern "C" fn html() -> *const u8 {
    give(crate::last_html().into_bytes())
}
