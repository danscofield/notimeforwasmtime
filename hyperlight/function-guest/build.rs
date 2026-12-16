//! Compiles the lifted Shopify Function, the lifted provider and the freestanding
//! runtime (all C) into the guest, and generates the build-time parameters.
//!
//! Inputs (environment, set by hyperlight/build_function.sh):
//!   FN_LIFTED_DIR      dir with guest.c / guest.h  (`wasm2c -n guest`)
//!   FN_PROVIDER_DIR    dir with provider.c / provider.h  (`wasm2c -n shopify_function_v2`)
//!   FN_RT_DIR          the rt/ directory (runtime sources and shim headers)
//!   FN_WASM_RT_INCLUDE dir with wasm-rt.h
//!   RT_MAX_MEMORY_PAGES  cap on each linear memory in 64 KiB pages (default 256)
//!   RT_CALL_DEPTH        call depth limit baked into the lifted code (default 500)
use std::{env, fs, path::PathBuf};

fn need(name: &str) -> String {
    println!("cargo:rerun-if-env-changed={name}");
    env::var(name).unwrap_or_else(|_| panic!("{name} is not set; build with hyperlight/build_function.sh"))
}

fn opt(name: &str, default: &str) -> String {
    println!("cargo:rerun-if-env-changed={name}");
    env::var(name).unwrap_or_else(|_| default.to_string())
}

fn main() {
    let lifted = PathBuf::from(need("FN_LIFTED_DIR"));
    let provider = PathBuf::from(need("FN_PROVIDER_DIR"));
    let rt = PathBuf::from(need("FN_RT_DIR"));
    let wasm_rt = PathBuf::from(need("FN_WASM_RT_INCLUDE"));
    let max_pages: u64 = opt("RT_MAX_MEMORY_PAGES", "256").parse().expect("RT_MAX_MEMORY_PAGES");
    let depth = opt("RT_CALL_DEPTH", "500");
    let profile = opt("FN_PROFILE", "0") == "1";

    // Arena: the guest's own memory and the provider's memory each reserve `max_pages`
    // up front, plus room for the two funcref tables (admission caps them at 10,000
    // elements of 32 bytes each) and alignment.
    let page = 65536u64;
    // The warm path also keeps a pristine copy of each memory's initial extent (at most the cap)
    // in the arena, so it reserves twice as much. Reserved address space costs nothing until used.
    let warm = opt("FN_WARM", "0") == "1";
    let copies = if warm { 2 } else { 0 };
    let arena_bytes = (2 + copies) * max_pages * page + 1024 * 1024;

    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::write(
        out.join("config.rs"),
        format!(
            "pub const MAX_MEMORY_PAGES: u64 = {max_pages};\npub const ARENA_BYTES: usize = {arena_bytes};\n"
        ),
    )
    .unwrap();

    let mut b = cc::Build::new();
    b.include(rt.join("include")) // shim headers first
        .include(&rt)
        .include(&wasm_rt)
        .include(&provider)
        .include(&lifted)
        .flag("-ffreestanding")
        .flag("-fno-stack-protector")
        .flag("-Wno-unused-value")
        .flag("-Wno-unused-function")
        .define("_Thread_local", "")
        .define("WASM_RT_USE_MMAP", "0")
        .define("WASM_RT_MEMCHECK_BOUNDS_CHECK", "1")
        .define("WASM_RT_STACK_DEPTH_COUNT", "1")
        .define("WASM_RT_MAX_CALL_STACK_DEPTH", depth.as_str())
        .opt_level(2)
        .std("c11")
        .file(provider.join("provider.c"))
        .file(lifted.join("guest.c"))
        .file(rt.join("run.c"))
        .file(rt.join("wasm-rt-fs.c"))
        .file(rt.join("setjmp-asm.c"));
    if profile {
        b.define("RT_PROFILE", "1");
    }
    // Warm path: the generated C was patched by rt/patch_dirty.py (build_function.sh HL_WARM=1).
    if warm {
        b.define("RT_WARM", "1");
        let arena = arena_bytes.to_string();
        b.define("RT_ARENA_BYTES", arena.as_str());
        // Negative control for the tests: patched code that does not actually mark pages.
        if opt("FN_NO_DIRTY", "0") == "1" {
            b.define("RT_NO_DIRTY", "1");
        }
    }
    b.compile("lifted_function");

    for f in [
        provider.join("provider.c"),
        lifted.join("guest.c"),
        rt.join("run.c"),
        rt.join("wasm-rt-fs.c"),
        rt.join("setjmp-asm.c"),
        rt.join("rt.h"),
    ] {
        println!("cargo:rerun-if-changed={}", f.display());
    }
}
