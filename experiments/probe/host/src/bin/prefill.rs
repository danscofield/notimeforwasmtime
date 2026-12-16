//! Restore cost when the snapshot itself holds P KiB of state (as a pre-initialized wasm
//! memory image would), after the guest has overwritten all of it. Static arena 8 MiB,
//! scratch 8 MiB for every row.
use std::time::Instant;
use hyperlight_host::SandboxBuilder;

fn median(v: &mut Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn main() -> hyperlight_host::Result<()> {
    let elf = "/tmp/probe-arena-8.elf";
    let scratch = 8 * 1024 * 1024;
    println!("snapshot holds P KiB of state; guest overwrites all of it; then restore. Microseconds, medians of 40.");
    println!("{:>10} | {:>11} | {:>9} | {:>20} | {}", "P in snapshot", "snapshot()", "restore", "first call after it", "state back?");
    for p in [64i32, 256, 1024, 2048, 4096] {
        let mut sb = SandboxBuilder::from_file(elf).scratch_size(scratch).build()?;
        let want: i32 = sb.call("Fill", p)?;
        let t = Instant::now();
        let snap = sb.snapshot()?;
        let snap_us = t.elapsed().as_secs_f64() * 1e6;
        let (mut restore, mut first) = (vec![], vec![]);
        let mut ok = true;
        for _ in 0..40 {
            let _: i32 = sb.call("Scribble", p)?;
            let t = Instant::now();
            sb.restore(snap.clone())?;
            restore.push(t.elapsed().as_secs_f64() * 1e6);
            let t = Instant::now();
            let got: i32 = sb.call("Check", p)?; // reads all P KiB, as the function would
            first.push(t.elapsed().as_secs_f64() * 1e6);
            ok &= got == want;
        }
        println!("{:>7} KiB | {:>11.0} | {:>9.0} | {:>20.0} | {}", p, snap_us, median(&mut restore), median(&mut first), if ok { "yes" } else { "NO" });
    }
    Ok(())
}
