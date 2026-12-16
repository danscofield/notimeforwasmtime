#![no_std]
#![no_main]
extern crate alloc;

use alloc::vec::Vec;

use hyperlight_guest_bin::error::Result;
use hyperlight_guest_bin::guest_function;

#[guest_function("Add")]
fn add(a: i32, b: i32) -> Result<i32> {
    Ok(a + b)
}

/// Returns the length of the input, to measure how large an argument can be.
#[guest_function("Len")]
fn len(data: Vec<u8>) -> Result<i32> {
    Ok(data.len() as i32)
}

/// Returns the input unchanged, to measure how large a return value can be.
#[guest_function("Echo")]
fn echo(data: Vec<u8>) -> Result<Vec<u8>> {
    Ok(data)
}

/// Returns `n` bytes, to measure output size separately from input size.
#[guest_function("Make")]
fn make(n: i32) -> Result<Vec<u8>> {
    Ok(alloc::vec![0xAB; n as usize])
}

/// Allocates and touches `kib` KiB of heap, to find how much memory the guest really has.
#[guest_function("Alloc")]
fn alloc_test(kib: i32) -> Result<i32> {
    let mut v: Vec<u8> = Vec::new();
    v.try_reserve_exact(kib as usize * 1024).map_err(|_| {
        hyperlight_guest_bin::error::HyperlightGuestError::new(
            hyperlight_guest_bin::error::ErrorCode::GuestError,
            alloc::string::String::from("alloc failed"),
        )
    })?;
    v.resize(kib as usize * 1024, 0x5A);
    Ok(v.iter().map(|b| *b as i32).sum::<i32>() & 0xFFFF)
}

unsafe extern "C" {
    fn c_add(a: i32, b: i32) -> i32;
}

/// Calls C code that was compiled into the guest by build.rs + cc.
#[guest_function("CAdd")]
fn c_add_fn(a: i32, b: i32) -> Result<i32> {
    Ok(unsafe { c_add(a, b) })
}

/// Recursion with ~528-byte frames, to find how deep the guest stack goes.
#[inline(never)]
fn recurse(n: u32) -> u32 {
    let mut buf = [0u8; 512];
    buf[(n as usize) % 512] = n as u8;
    let s: u32 = core::hint::black_box(&mut buf).iter().map(|b| *b as u32).sum();
    if n == 0 { s } else { recurse(n - 1) + core::hint::black_box(buf[0]) as u32 + s }
}

#[guest_function("Recurse")]
fn recurse_fn(n: i32) -> Result<i32> {
    Ok(recurse(n as u32) as i32)
}

// --- Base-memory experiment: does a static array in the guest image survive snapshot/restore,
// and what does it cost? ARENA_MIB (build time) sets its size.
include!(concat!(env!("OUT_DIR"), "/arena.rs"));
static mut ARENA: [u8; ARENA_BYTES] = [0; ARENA_BYTES];

fn arena() -> *mut u8 {
    core::ptr::addr_of_mut!(ARENA) as *mut u8
}

/// Writes a recognisable pattern over the first `kib` KiB. Returns a checksum.
#[guest_function("Fill")]
fn fill(kib: i32) -> Result<i32> {
    let n = (kib as usize * 1024).min(ARENA_BYTES);
    let mut sum = 0u32;
    for i in 0..n {
        let b = (i as u32).wrapping_mul(31).wrapping_add(7) as u8;
        unsafe { arena().add(i).write(b) };
        sum = sum.wrapping_add(b as u32);
    }
    Ok(sum as i32)
}

/// Overwrites the first `kib` KiB with 0xFF.
#[guest_function("Scribble")]
fn scribble(kib: i32) -> Result<i32> {
    let n = (kib as usize * 1024).min(ARENA_BYTES);
    unsafe { core::ptr::write_bytes(arena(), 0xFF, n) };
    Ok(n as i32)
}

/// Checksum of the first `kib` KiB (compare with Fill's).
#[guest_function("Check")]
fn check(kib: i32) -> Result<i32> {
    let n = (kib as usize * 1024).min(ARENA_BYTES);
    let mut sum = 0u32;
    for i in 0..n {
        sum = sum.wrapping_add(unsafe { arena().add(i).read() } as u32);
    }
    Ok(sum as i32)
}

// --- W^X probe: can the guest write its own code or read-only data, or run code from the heap?
// Each writes back the byte it read, so a successful write changes nothing.

/// Writes to the first byte of this crate's own `add` function (code).
#[guest_function("WriteText")]
fn write_text() -> Result<i32> {
    let p = add as usize as *mut u8;
    unsafe {
        let b = core::ptr::read_volatile(p);
        core::ptr::write_volatile(p, b);
    }
    Ok(1)
}

static RODATA: [u8; 64] = [7; 64];

/// Writes to a `static` that is not `mut` (placed in read-only data).
#[guest_function("WriteRodata")]
fn write_rodata() -> Result<i32> {
    let p = core::ptr::addr_of!(RODATA) as *mut u8;
    unsafe {
        let b = core::ptr::read_volatile(p);
        core::ptr::write_volatile(p, b);
    }
    Ok(1)
}

/// Writes to a `static mut` (writable data / bss). Expected to work.
#[guest_function("WriteData")]
fn write_data() -> Result<i32> {
    unsafe { *arena() = *arena() };
    Ok(1)
}

/// Copies an aarch64 `ret` instruction onto the heap and calls it. Fails if the heap is not executable.
#[guest_function("ExecHeap")]
fn exec_heap() -> Result<i32> {
    #[cfg(target_arch = "aarch64")]
    {
        let mut code: Vec<u8> = Vec::with_capacity(4096);
        code.extend_from_slice(&0xD65F03C0u32.to_le_bytes()); // ret
        let p = code.as_ptr();
        unsafe {
            // Make the new instruction visible to instruction fetch.
            core::arch::asm!("dc cvau, {p}", "dsb ish", "ic ivau, {p}", "dsb ish", "isb", p = in(reg) p);
            let f: extern "C" fn() = core::mem::transmute(p);
            f();
        }
        Ok(1)
    }
    #[cfg(not(target_arch = "aarch64"))]
    Ok(0)
}

// --- Make the guest's own code read-only from inside the guest (the host maps the whole image
// read+write+execute). Uses the guest paging API; the linker supplies the text extent.
unsafe extern "C" {
    static __executable_start: u8;
    static etext: u8;
}

/// Returns the number of page ranges whose permissions were rewritten.
#[guest_function("ProtectCode")]
fn protect_code() -> Result<i32> {
    use hyperlight_common::vmem::{BasicMapping, MappingKind};
    let start = (core::ptr::addr_of!(__executable_start) as usize) & !0xFFF;
    let end = (core::ptr::addr_of!(etext) as usize + 0xFFF) & !0xFFF;
    let mut changed = 0;
    unsafe {
        hyperlight_guest::paging::modify_mapping(start as *mut u8, (end - start) as u64, |_va, m| {
            changed += 1;
            // The host maps the image as copy-on-write pages: a write gets a private writable copy
            // instead of faulting. Turning those into plain read-only pages makes a write fault.
            match m.kind {
                MappingKind::Basic(b) => MappingKind::Basic(BasicMapping { readable: true, writable: false, executable: b.executable }),
                MappingKind::Cow(c) => MappingKind::Basic(BasicMapping { readable: c.readable, writable: false, executable: c.executable }),
                other => other,
            }
        });
        hyperlight_guest::paging::barrier::downgrade_in_place(start as u64..end as u64);
    }
    Ok(changed)
}

/// Where the text extent the linker reports is, for the report.
#[guest_function("TextExtent")]
fn text_extent() -> Result<Vec<u8>> {
    let start = core::ptr::addr_of!(__executable_start) as u64;
    let end = core::ptr::addr_of!(etext) as u64;
    let mut v = Vec::new();
    v.extend_from_slice(&start.to_le_bytes());
    v.extend_from_slice(&end.to_le_bytes());
    Ok(v)
}

/// Describes how the page holding `add` (code) and the page holding RODATA are currently mapped.
#[guest_function("DescribeMappings")]
fn describe_mappings() -> Result<alloc::string::String> {
    use alloc::format;
    let code = (add as usize as u64) & !0xFFF;
    let ro = (core::ptr::addr_of!(RODATA) as u64) & !0xFFF;
    let mut out = alloc::string::String::new();
    for (name, va) in [("code (add)", code), ("rodata", ro)] {
        let ms: Vec<_> = hyperlight_guest::paging::virt_to_phys_range(va, 1).collect();
        out.push_str(&format!("{name} va={va:#x}: {ms:?}\n"));
    }
    Ok(out)
}

// --- Register-isolation probe: write guest-reachable EL1/EL0 registers, read them back later.
#[cfg(target_arch = "aarch64")]
macro_rules! rw_sysreg {
    (write $name:literal, $v:expr) => { unsafe { core::arch::asm!(concat!("msr ", $name, ", {0}"), in(reg) $v) } };
    (read $name:literal) => {{ let v: u64; unsafe { core::arch::asm!(concat!("mrs {0}, ", $name), out(reg) v) }; v }};
}

/// Writes `v` (and simple variations) into a set of registers the guest can reach.
#[guest_function("DirtyRegs")]
fn dirty_regs(v: u64) -> Result<i32> {
    #[cfg(target_arch = "aarch64")]
    {
        rw_sysreg!(write "tpidr_el0", v);
        rw_sysreg!(write "tpidrro_el0", v ^ 1);
        rw_sysreg!(write "contextidr_el1", v & 0xffff_ffff);
        rw_sysreg!(write "afsr0_el1", v ^ 2);
        rw_sysreg!(write "par_el1", v & 0xffff_ffff_f000);
        rw_sysreg!(write "cntv_cval_el0", v ^ 3);
        rw_sysreg!(write "s3_0_c2_c1_0", v ^ 4); // APIAKEYLO_EL1 (pointer-authentication key)
        rw_sysreg!(write "s3_3_c13_c0_5", v ^ 5); // TPIDR2_EL0
        rw_sysreg!(write "fpcr", 0x0040_0000u64); // rounding mode: towards +inf
        unsafe { core::arch::asm!("fmov d31, {0}", in(reg) v ^ 6) };
    }
    Ok(1)
}

/// Reads the same registers back.
#[guest_function("ReadRegs")]
fn read_regs() -> Result<Vec<u8>> {
    let mut out = Vec::new();
    #[cfg(target_arch = "aarch64")]
    {
        let d31: u64;
        unsafe { core::arch::asm!("fmov {0}, d31", out(reg) d31) };
        for x in [
            rw_sysreg!(read "tpidr_el0"),
            rw_sysreg!(read "tpidrro_el0"),
            rw_sysreg!(read "contextidr_el1"),
            rw_sysreg!(read "afsr0_el1"),
            rw_sysreg!(read "par_el1"),
            rw_sysreg!(read "cntv_cval_el0"),
            rw_sysreg!(read "s3_0_c2_c1_0"),
            rw_sysreg!(read "s3_3_c13_c0_5"),
            rw_sysreg!(read "fpcr"),
            d31,
        ] {
            out.extend_from_slice(&x.to_le_bytes());
        }
    }
    Ok(out)
}
