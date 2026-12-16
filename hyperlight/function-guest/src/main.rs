//! Hyperlight guest for one lifted Shopify Function. It exposes a single guest
//! function, `Run(input) -> result`, that calls the freestanding runtime's rt_run().
//!
//! Result layout (all integers little-endian):
//!   i32 trap        wasm_rt_trap_t of the function's trap, 0 if none
//!   i32 error       rt_error_t, 0 if none (output and logs are then empty)
//!   u32 status_len  length of the status text
//!   u32 output_len
//!   u32 logs_len
//!   status text     "<trap class>\n<message>" for a trap, "<error name>" for an error, "ok"
//!   output bytes, then log bytes
#![no_std]
#![no_main]
extern crate alloc;

use alloc::alloc::{alloc, dealloc, Layout};
use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::{c_char, CStr};

use hyperlight_guest_bin::error::{ErrorCode, HyperlightGuestError, Result};
use hyperlight_guest_bin::guest_function;

// pub const MAX_MEMORY_PAGES: u64; pub const ARENA_BYTES: usize;  (from build.rs)
include!(concat!(env!("OUT_DIR"), "/config.rs"));

#[repr(C)]
struct RtLimits {
    max_memory_pages: u64,
}

#[repr(C)]
struct RtResult {
    trap: i32,
    error: i32,
    output: *const u8,
    output_len: u32,
    logs: [*const u8; 2],
    logs_len: [u32; 2],
}

unsafe extern "C" {
    fn rt_configure(arena: *mut u8, arena_size: usize, limits: *const RtLimits);
    fn rt_run(input: *const u8, input_len: u32, result: *mut RtResult) -> i32;
    fn rt_prepare() -> i32;
    fn rt_prefault_memories(extra_pages: u64);
    fn rt_prepare_warm() -> i32;
    fn rt_run_warm(input: *const u8, input_len: u32, result: *mut RtResult) -> i32;
    fn rt_run_prepared(input: *const u8, input_len: u32, result: *mut RtResult) -> i32;
    fn rt_trap_class(trap: i32) -> *const c_char;
    fn rt_trap_message(trap: i32) -> *const c_char;
    fn rt_error_name(error: i32) -> *const c_char;
}

fn cstr(p: *const c_char) -> String {
    unsafe { CStr::from_ptr(p) }.to_str().unwrap_or("?").into()
}

fn guest_error(msg: &str) -> HyperlightGuestError {
    HyperlightGuestError::new(ErrorCode::GuestError, String::from(msg))
}

/// Encodes the result header followed by the status text, output and logs (see the top of the file).
fn encode_result(err: i32, result: &RtResult) -> Vec<u8> {
    let status = if err != 0 {
        cstr(unsafe { rt_error_name(err) })
    } else if result.trap != 0 {
        let mut s = cstr(unsafe { rt_trap_class(result.trap) });
        s.push('\n');
        s.push_str(&cstr(unsafe { rt_trap_message(result.trap) }));
        s
    } else {
        String::from("ok")
    };

    // The views point into the arena, so copy them out before the caller frees it.
    let (output, logs): (&[u8], [&[u8]; 2]) = if err == 0 {
        unsafe {
            (
                core::slice::from_raw_parts(result.output, result.output_len as usize),
                [
                    core::slice::from_raw_parts(result.logs[0], result.logs_len[0] as usize),
                    core::slice::from_raw_parts(result.logs[1], result.logs_len[1] as usize),
                ],
            )
        }
    } else {
        (&[], [&[], &[]])
    };
    let logs_len = logs[0].len() + logs[1].len();

    let mut out = Vec::with_capacity(20 + status.len() + output.len() + logs_len);
    out.extend_from_slice(&result.trap.to_le_bytes());
    out.extend_from_slice(&err.to_le_bytes());
    out.extend_from_slice(&(status.len() as u32).to_le_bytes());
    out.extend_from_slice(&(output.len() as u32).to_le_bytes());
    out.extend_from_slice(&(logs_len as u32).to_le_bytes());
    out.extend_from_slice(status.as_bytes());
    out.extend_from_slice(output);
    out.extend_from_slice(logs[0]);
    out.extend_from_slice(logs[1]);
    out
}

fn empty_result() -> RtResult {
    RtResult {
        trap: 0,
        error: 0,
        output: core::ptr::null(),
        output_len: 0,
        logs: [core::ptr::null(); 2],
        logs_len: [0; 2],
    }
}

// Code protection. The host maps the guest image (code, read-only data, data) as copy-on-write
// pages: a write to code or to a `static` that is not `mut` does not fault, it silently gets a
// private writable copy. A host restore throws that copy away, but the warm path does not restore,
// so tampering would persist into later calls. `protect_image` rewrites those pages as plain
// read-only pages, so a write faults and aborts the guest instead.
#[cfg(target_arch = "aarch64")]
unsafe extern "C" {
    static __executable_start: u8;
    static etext: u8;
}

/// Makes the image's code and read-only data read-only. Returns how many mappings it visited.
/// Fails closed: zero mappings visited is an error.
#[cfg(target_arch = "aarch64")]
fn protect_image() -> Result<i32> {
    use hyperlight_common::vmem::{BasicMapping, MappingKind};
    let start = (core::ptr::addr_of!(__executable_start) as usize) & !0xFFF;
    let end = (core::ptr::addr_of!(etext) as usize + 0xFFF) & !0xFFF;
    let mut visited = 0;
    unsafe {
        hyperlight_guest::paging::modify_mapping(start as *mut u8, (end - start) as u64, |_va, m| {
            visited += 1;
            match m.kind {
                MappingKind::Basic(b) => MappingKind::Basic(BasicMapping { readable: true, writable: false, executable: b.executable }),
                MappingKind::Cow(c) => MappingKind::Basic(BasicMapping { readable: c.readable, writable: false, executable: c.executable }),
                other => other,
            }
        });
        hyperlight_guest::paging::barrier::downgrade_in_place(start as u64..end as u64);
    }
    if visited == 0 {
        return Err(guest_error("could not make the image read-only"));
    }
    Ok(visited)
}

/// Not implemented for other architectures yet; the image stays writable there.
#[cfg(not(target_arch = "aarch64"))]
fn protect_image() -> Result<i32> {
    Ok(0)
}

#[guest_function("Run")]
fn run(input: Vec<u8>) -> Result<Vec<u8>> {
    // The arena comes from the guest heap, which is carved out of the sandbox scratch.
    let layout = Layout::from_size_align(ARENA_BYTES, 4096).map_err(|_| guest_error("bad arena layout"))?;
    let arena = unsafe { alloc(layout) };
    if arena.is_null() {
        return Err(guest_error("could not allocate the arena: scratch is too small"));
    }
    let limits = RtLimits { max_memory_pages: MAX_MEMORY_PAGES };
    let mut result = empty_result();
    let err = unsafe {
        rt_configure(arena, ARENA_BYTES, &limits);
        rt_run(input.as_ptr(), input.len() as u32, &mut result)
    };
    let out = encode_result(err, &result);
    unsafe { dealloc(arena, layout) };
    Ok(out)
}

// --- Pre-initialized variant (prototype) -------------------------------------------------------
// `Init` allocates the arena and instantiates the provider and the function once. The host then
// takes a snapshot. `RunPrepared` runs one invocation on that state; it mutates the instances
// and arena, so it is only correct if the host restores the snapshot before EVERY call.

#[guest_function("Init")]
fn init() -> Result<i32> {
    protect_image()?;
    let layout = Layout::from_size_align(ARENA_BYTES, 4096).map_err(|_| guest_error("bad arena layout"))?;
    let arena = unsafe { alloc(layout) }; // deliberately never freed: it lives in the snapshot
    if arena.is_null() {
        return Err(guest_error("could not allocate the arena: scratch is too small"));
    }
    let limits = RtLimits { max_memory_pages: MAX_MEMORY_PAGES };
    let err = unsafe {
        rt_configure(arena, ARENA_BYTES, &limits);
        rt_prepare()
    };
    if err != 0 {
        return Err(guest_error(&cstr(unsafe { rt_error_name(err) })));
    }
    Ok(0)
}

/// Like `Init`, for the warm path: also keeps a pristine copy of everything a call can change.
/// Only works in an image built with HL_WARM=1 (otherwise it returns an error).
#[guest_function("InitWarm")]
fn init_warm() -> Result<i32> {
    protect_image()?;
    let layout = Layout::from_size_align(ARENA_BYTES, 4096).map_err(|_| guest_error("bad arena layout"))?;
    let arena = unsafe { alloc(layout) }; // never freed: the warm state lives in it
    if arena.is_null() {
        return Err(guest_error("could not allocate the arena: scratch is too small"));
    }
    let limits = RtLimits { max_memory_pages: MAX_MEMORY_PAGES };
    let err = unsafe {
        rt_configure(arena, ARENA_BYTES, &limits);
        rt_prepare_warm()
    };
    if err != 0 {
        return Err(guest_error(&cstr(unsafe { rt_error_name(err) })));
    }
    Ok(0)
}

/// One invocation on a warm sandbox: resets what the previous call changed (dirty pages only),
/// then runs. No host-side restore is needed between calls.
#[guest_function("RunWarm")]
fn run_warm(input: Vec<u8>) -> Result<Vec<u8>> {
    let mut result = empty_result();
    let err = unsafe { rt_run_warm(input.as_ptr(), input.len() as u32, &mut result) };
    Ok(encode_result(err, &result))
}

/// Maps in the memory later calls will use, so that a snapshot or golden image taken afterwards
/// already contains it: allocates and frees `heap_kib` KiB of heap (written, so the guest maps it)
/// and touches `stack_kib` KiB of stack. Leaves program state unchanged (the heap block is freed,
/// the stack unwinds), so it is safe to call after Init and before capturing the image.
#[guest_function("Prefault")]
fn prefault(heap_kib: i32, stack_kib: i32) -> Result<i32> {
    let n = heap_kib.max(0) as usize * 1024;
    let mut v: Vec<u8> = Vec::new();
    if v.try_reserve_exact(n).is_err() {
        return Err(guest_error("prefault: heap too small"));
    }
    v.resize(n, 0);
    core::hint::black_box(&mut v);
    drop(v);
    Ok(touch_stack(stack_kib.max(0) as usize) as i32)
}

#[inline(never)]
fn touch_stack(kib: usize) -> u8 {
    let mut frame = [0u8; 1024];
    core::hint::black_box(&mut frame);
    if kib <= 1 { frame[0] } else { touch_stack(kib - 1).wrapping_add(frame[1023]) }
}

/// After `Init`: maps in up to `pages` 64 KiB wasm pages above each memory's current size by
/// reading them (contents unchanged, memory sizes unchanged). A golden image or snapshot taken
/// afterwards contains those mappings, so `memory.grow` after a restore does not take a guest
/// page fault per 4 KiB. Costs scratch: up to `pages` x 64 KiB per memory.
#[guest_function("PrefaultMemories")]
fn prefault_memories(pages: i32) -> Result<i32> {
    unsafe { rt_prefault_memories(pages.max(0) as u64) };
    Ok(0)
}

#[guest_function("RunPrepared")]
fn run_prepared(input: Vec<u8>) -> Result<Vec<u8>> {
    let mut result = empty_result();
    let err = unsafe { rt_run_prepared(input.as_ptr(), input.len() as u32, &mut result) };
    Ok(encode_result(err, &result))
}

// Test hooks (cargo feature `profile`): try to write the guest's own code and read-only data.
// Each writes back the byte it read, so success changes nothing.
#[cfg(all(feature = "profile", target_arch = "aarch64"))]
mod tamper {
    use super::*;
    static RODATA: [u8; 64] = [7; 64];
    #[guest_function("TryWriteCode")]
    fn try_write_code() -> Result<i32> {
        let p = try_write_code as *const () as usize as *mut u8;
        unsafe { core::ptr::write_volatile(p, core::ptr::read_volatile(p)) };
        Ok(1)
    }
    #[guest_function("TryWriteRodata")]
    fn try_write_rodata() -> Result<i32> {
        let p = core::ptr::addr_of!(RODATA) as *mut u8;
        unsafe { core::ptr::write_volatile(p, core::ptr::read_volatile(p)) };
        Ok(1)
    }
}

// ---------------------------------------------------------------------------------------
// Profiling build only (cargo feature `profile`, FN_PROFILE=1): per-phase cycle counts.
#[cfg(all(feature = "profile", target_arch = "aarch64"))]
mod profile {
    use super::*;

    #[unsafe(no_mangle)]
    pub extern "C" fn rt_now() -> u64 {
        let v: u64;
        unsafe { core::arch::asm!("isb", "mrs {v}, cntvct_el0", v = out(reg) v) };
        v
    }

    fn freq() -> u64 {
        let v: u64;
        unsafe { core::arch::asm!("mrs {v}, cntfrq_el0", v = out(reg) v) };
        v
    }

    unsafe extern "C" {
        static rt_marks: [u64; 8];
        static rt_clear_ticks: u64;
    }

    /// Same work as `Run`, but returns [freq, t_start, t_arena, t_run_done, t_result, t_end,
    /// marks[0..8], ticks spent clearing new memories] as little-endian u64s instead of the
    /// function's result.
    #[guest_function("RunProfile")]
    fn run_profile(input: Vec<u8>) -> Result<Vec<u8>> {
        let t_start = rt_now();
        let layout = Layout::from_size_align(ARENA_BYTES, 4096).map_err(|_| guest_error("bad arena layout"))?;
        let arena = unsafe { alloc(layout) };
        if arena.is_null() {
            return Err(guest_error("arena alloc failed"));
        }
        let t_arena = rt_now();
        let limits = RtLimits { max_memory_pages: MAX_MEMORY_PAGES };
        let mut result = RtResult {
            trap: 0,
            error: 0,
            output: core::ptr::null(),
            output_len: 0,
            logs: [core::ptr::null(); 2],
            logs_len: [0; 2],
        };
        let err = unsafe {
            rt_configure(arena, ARENA_BYTES, &limits);
            rt_run(input.as_ptr(), input.len() as u32, &mut result)
        };
        let t_run = rt_now();
        // Build a result like Run does, so its cost is included.
        let mut out = Vec::with_capacity(20 + result.output_len as usize + 64);
        out.extend_from_slice(&result.trap.to_le_bytes());
        out.extend_from_slice(&err.to_le_bytes());
        if err == 0 {
            out.extend_from_slice(unsafe { core::slice::from_raw_parts(result.output, result.output_len as usize) });
            out.extend_from_slice(unsafe { core::slice::from_raw_parts(result.logs[0], result.logs_len[0] as usize) });
        }
        let t_result = rt_now();
        unsafe { dealloc(arena, layout) };
        let t_end = rt_now();

        let mut v = Vec::with_capacity(8 * 15);
        for x in [freq(), t_start, t_arena, t_run, t_result, t_end] {
            v.extend_from_slice(&x.to_le_bytes());
        }
        for m in unsafe { rt_marks } {
            v.extend_from_slice(&m.to_le_bytes());
        }
        v.extend_from_slice(&unsafe { rt_clear_ticks }.to_le_bytes());
        Ok(v)
    }

    /// Profile of the pre-initialized path: [freq, t_start, t_run_done, t_encoded, marks[0..8]].
    #[guest_function("RunPreparedProfile")]
    fn run_prepared_profile(input: Vec<u8>) -> Result<Vec<u8>> {
        let mut result = empty_result();
        let t_start = rt_now();
        let err = unsafe { rt_run_prepared(input.as_ptr(), input.len() as u32, &mut result) };
        let t_run = rt_now();
        let out = encode_result(err, &result);
        let t_enc = rt_now();
        let mut v = Vec::with_capacity(8 * 12 + out.len());
        for x in [freq(), t_start, t_run, t_enc] {
            v.extend_from_slice(&x.to_le_bytes());
        }
        for m in unsafe { rt_marks } {
            v.extend_from_slice(&m.to_le_bytes());
        }
        Ok(v)
    }
}
