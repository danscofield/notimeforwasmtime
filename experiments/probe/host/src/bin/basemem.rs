//! Does a static array in the guest image (base memory, not scratch) survive snapshot/restore,
//! and what does restore cost as it grows? Images: /tmp/probe-arena-<MiB>.elf, built with
//! ARENA_MIB=<MiB>. Default scratch, so scratch zeroing is negligible and what is left is the
//! cost of restoring base memory.
use std::time::Instant;

use hyperlight_host::SandboxBuilder;

/// Enough scratch to dirty 2 MiB of the static array. Same for every row, so the cost of
/// zeroing it is a constant.
const SCRATCH: usize = 8 * 1024 * 1024;

fn median(v: &mut Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn main() -> hyperlight_host::Result<()> {
    println!("static arena in the guest image (.bss), scratch 8 MiB for every row. Microseconds, medians.");
    println!(
        "{:>9} | {:>10} | {:>11} | {:>16} | {:>22} | {:>22} | {}",
        "arena", "build()", "snapshot()", "restore (clean)", "restore after 64K dirty", "restore after 2M dirty", "state survives?"
    );
    for mib in [1usize, 2, 8, 33] {
        let elf = format!("/tmp/probe-arena-{mib}.elf");
        let mut build = vec![];
        for _ in 0..15 {
            let t = Instant::now();
            let sb = SandboxBuilder::from_file(&elf).scratch_size(SCRATCH).build()?;
            build.push(t.elapsed().as_secs_f64() * 1e6);
            drop(sb);
        }
        let mut sb = SandboxBuilder::from_file(&elf).scratch_size(SCRATCH).build()?;
        let want: i32 = sb.call("Fill", 64_i32)?; // state that must survive
        let t = Instant::now();
        let snap = sb.snapshot()?;
        let snap_us = t.elapsed().as_secs_f64() * 1e6;

        let time_restore = |sb: &mut hyperlight_host::Sandbox, dirty_kib: i32| -> hyperlight_host::Result<f64> {
            let mut v = vec![];
            for _ in 0..40 {
                if dirty_kib > 0 {
                    let _: i32 = sb.call("Scribble", dirty_kib)?;
                }
                let t = Instant::now();
                sb.restore(snap.clone())?;
                v.push(t.elapsed().as_secs_f64() * 1e6);
            }
            Ok(median(&mut v))
        };
        let clean = time_restore(&mut sb, 0)?;
        let d64 = time_restore(&mut sb, 64)?;
        let d2m = time_restore(&mut sb, 2048.min(mib as i32 * 1024))?;

        // Persistence: scribble over the filled region, restore, and the fill must be back.
        let _: i32 = sb.call("Scribble", 64_i32)?;
        sb.restore(snap.clone())?;
        let got: i32 = sb.call("Check", 64_i32)?;
        println!(
            "{:>6} MiB | {:>10.0} | {:>11.0} | {:>16.0} | {:>22.0} | {:>22.0} | {}",
            mib,
            median(&mut build),
            snap_us,
            clean,
            d64,
            d2m,
            if got == want { "yes" } else { "NO" }
        );
    }
    Ok(())
}
