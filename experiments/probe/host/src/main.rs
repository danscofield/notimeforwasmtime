//! Probe for task 8.1: what does Hyperlight 0.20 on macOS (HVF) actually do?
//! Measures sandbox creation, call latency, snapshot/restore cost against scratch
//! size, and the real limits on input size, output size and guest heap.
//!
//! Run: cargo run --release   (the runner in .cargo/config.toml signs the binary)
use std::time::{Duration, Instant};

use hyperlight_host::{Sandbox, SandboxBuilder};

const GUEST: &str = "../guest/target/aarch64-hyperlight-none/release/probe-guest";
const KIB: usize = 1024;
const MIB: usize = 1024 * 1024;

#[derive(Clone, Copy, Default)]
struct Cfg {
    scratch: Option<usize>,
    h2g_buffer: Option<usize>,
    h2g_pages: Option<usize>,
    g2h_buffer: Option<usize>,
    g2h_pages: Option<usize>,
}

fn build(cfg: Cfg) -> hyperlight_host::Result<Sandbox> {
    let mut b = SandboxBuilder::from_file(GUEST);
    if let Some(n) = cfg.scratch {
        b = b.scratch_size(n);
    }
    if let Some(n) = cfg.h2g_buffer {
        b = b.host_to_guest_buffer_size(n);
    }
    if let Some(n) = cfg.h2g_pages {
        b = b.host_to_guest_pool_pages(n);
    }
    if let Some(n) = cfg.g2h_buffer {
        b = b.guest_to_host_buffer_size(n);
    }
    if let Some(n) = cfg.g2h_pages {
        b = b.guest_to_host_pool_pages(n);
    }
    b.build()
}

fn median(v: &mut Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

fn us(d: Duration) -> String {
    format!("{:.0} us", d.as_secs_f64() * 1e6)
}

fn size(n: usize) -> String {
    if n >= MIB {
        format!("{} MiB", n / MIB)
    } else if n >= KIB {
        format!("{} KiB", n / KIB)
    } else {
        format!("{n} B")
    }
}

fn first_line(e: impl std::fmt::Debug) -> String {
    let s = format!("{e:?}");
    let s: String = s.chars().take(110).collect();
    s.replace('\n', " ")
}

fn main() -> hyperlight_host::Result<()> {
    // --- G. C code compiled into the guest by build.rs + cc ------------------------
    {
        let mut sb = build(Cfg::default())?;
        let r: i32 = sb.call("CAdd", (10_i32, 5_i32))?;
        println!("== G. C code in the guest: CAdd(10, 5) = {r} (expected 15) {}", if r == 15 { "ok" } else { "WRONG" });
    }

    // --- H. guest stack depth (528-byte frames) --------------------------------
    for scratch in [None, Some(4 * MIB), Some(64 * MIB)] {
        let label = scratch.map(size).unwrap_or_else(|| "default".into());
        let mut ok_max = 0;
        let mut first_err = String::new();
        for depth in [50, 100, 200, 400, 800, 1600, 3200, 6400, 12800, 25600, 51200, 102400] {
            let mut sb = build(Cfg { scratch, ..Cfg::default() })?;
            match sb.call::<i32>("Recurse", depth as i32) {
                Ok(_) => ok_max = depth,
                Err(e) => {
                    if first_err.is_empty() {
                        first_err = format!("depth {depth}: {}", first_line(e));
                    }
                }
            }
        }
        println!("== H. stack, scratch {label:>8}: deepest ok {ok_max} frames (~{} KiB); first failure {first_err}", ok_max * 528 / 1024);
    }

    // --- A. creation -------------------------------------------------------
    println!("== A. sandbox creation (default config)");
    let mut t = Vec::new();
    for _ in 0..10 {
        let s = Instant::now();
        let sb = build(Cfg::default())?;
        t.push(s.elapsed());
        drop(sb);
    }
    println!("   build(): median {}, min {}", us(median(&mut t.clone())), us(*t.iter().min().unwrap()));

    // --- B. call latency ---------------------------------------------------
    println!("== B. call latency (Add, 2 small args)");
    let mut sb = build(Cfg::default())?;
    let mut t = Vec::new();
    for _ in 0..2000 {
        let s = Instant::now();
        let _: i32 = sb.call("Add", (2_i32, 3_i32))?;
        t.push(s.elapsed());
    }
    let max = *t.iter().max().unwrap();
    println!("   median {}, max {}", us(median(&mut t)), us(max));

    // --- C. snapshot / restore vs scratch size ------------------------------
    println!("== C. snapshot and restore vs scratch size (macOS/HVF: zero-in-place reset)");
    println!("   {:>10} {:>14} {:>16} {:>22}", "scratch", "snapshot()", "restore (clean)", "restore (dirtied)");
    for scratch in [None, Some(MIB), Some(4 * MIB), Some(16 * MIB), Some(32 * MIB), Some(64 * MIB)] {
        let mut sb = build(Cfg { scratch, ..Cfg::default() })?;
        let s = Instant::now();
        let snap = sb.snapshot()?;
        let snap_t = s.elapsed();
        let mut clean = Vec::new();
        for _ in 0..20 {
            let s = Instant::now();
            sb.restore(snap.clone())?;
            clean.push(s.elapsed());
        }
        // Dirty some heap before each restore (64 KiB fits the default 400 KiB scratch).
        let dirty_kib: i32 = if scratch.is_none() { 64 } else { 256 };
        let mut dirty = Vec::new();
        for _ in 0..20 {
            let _: i32 = sb.call("Alloc", dirty_kib)?;
            let s = Instant::now();
            sb.restore(snap.clone())?;
            dirty.push(s.elapsed());
        }
        println!(
            "   {:>10} {:>14} {:>16} {:>22}",
            scratch.map(size).unwrap_or_else(|| "default".into()),
            us(snap_t),
            us(median(&mut clean)),
            format!("{} ({}K)", us(median(&mut dirty)), dirty_kib)
        );
    }

    // --- D/E. argument and return size limits --------------------------------
    let sizes = [KIB, 4 * KIB, 16 * KIB, 64 * KIB, 256 * KIB, MIB, 4 * MIB, 16 * MIB];
    for (label, cfg) in [
        (
            "4 KiB buffers, h2g+g2h pool 4400 pages, scratch 64 MiB",
            Cfg { scratch: Some(64 * MIB), h2g_pages: Some(4400), g2h_pages: Some(4400), ..Cfg::default() },
        ),
        (
            "1 MiB buffers, h2g+g2h pool 4400 pages, scratch 64 MiB",
            Cfg {
                scratch: Some(64 * MIB),
                h2g_buffer: Some(MIB),
                h2g_pages: Some(4400),
                g2h_buffer: Some(MIB),
                g2h_pages: Some(4400),
            },
        ),
    ] {
        println!("== D. input size limit: Len(Vec<u8>), {label}");
        for n in sizes {
            let mut sb = build(cfg)?;
            let s = Instant::now();
            let r: hyperlight_host::Result<i32> = sb.call("Len", vec![7u8; n]);
            let d = s.elapsed();
            match r {
                Ok(len) if len as usize == n => println!("   {:>8}: ok ({})", size(n), us(d)),
                Ok(len) => println!("   {:>8}: WRONG length {len}", size(n)),
                Err(e) => println!("   {:>8}: error {}", size(n), first_line(e)),
            }
        }
        println!("== E. output size limit: Make(n) -> Vec<u8>, {label}");
        for n in sizes {
            let mut sb = build(cfg)?;
            let s = Instant::now();
            let r: hyperlight_host::Result<Vec<u8>> = sb.call("Make", n as i32);
            let d = s.elapsed();
            match r {
                Ok(v) if v.len() == n && v.iter().all(|b| *b == 0xAB) => println!("   {:>8}: ok ({})", size(n), us(d)),
                Ok(v) => println!("   {:>8}: WRONG result len {}", size(n), v.len()),
                Err(e) => println!("   {:>8}: error {}", size(n), first_line(e)),
            }
        }
    }

    // --- F. guest heap ------------------------------------------------------
    println!("== F. guest heap: Alloc(kib) touches that much memory");
    for scratch in [None, Some(4 * MIB), Some(64 * MIB)] {
        let label = scratch.map(size).unwrap_or_else(|| "default (400 KiB)".into());
        let mut ok_max = 0;
        let mut first_err = String::new();
        for kib in [64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 49152] {
            let mut sb = build(Cfg { scratch, ..Cfg::default() })?;
            let r: hyperlight_host::Result<i32> = sb.call("Alloc", kib as i32);
            match r {
                Ok(_) => ok_max = kib,
                Err(e) => {
                    if first_err.is_empty() {
                        first_err = format!("at {} KiB: {}", kib, first_line(e));
                    }
                }
            }
        }
        println!("   scratch {label:>18}: largest ok {} KiB; {}", ok_max, if first_err.is_empty() { "no failure".into() } else { first_err });
    }
    Ok(())
}
