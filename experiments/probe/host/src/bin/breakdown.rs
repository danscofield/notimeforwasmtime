//! Breakdown of restore + first call, using the fork's counters. Trivial `Add` guest.
use std::time::Instant;
use hyperlight_host::SandboxBuilder;

fn main() -> hyperlight_host::Result<()> {
    let n = 3000u64;
    for kib in [400usize, 4096] {
        let mut sb = SandboxBuilder::from_file("/tmp/probe-wx.elf").scratch_size(kib * 1024).build()?;
        let snap = sb.snapshot()?;
        for _ in 0..50 { sb.restore(snap.clone())?; let _: i32 = sb.call("Add", (1, 2))?; }
        // restored calls
        hyperlight_host::fork_stats::take();
        let t = Instant::now();
        for _ in 0..n { sb.restore(snap.clone())?; let _: i32 = sb.call("Add", (1, 2))?; }
        let total = t.elapsed().as_secs_f64() * 1e6 / n as f64;
        println!("\n### scratch {kib} KiB: restore + Add, {:.1} us per iteration (mean). Per-iteration means:", total);
        for (name, c, ns) in hyperlight_host::fork_stats::take() {
            if c > 0 { println!("  {:<46} {:>6.2} calls  {:>7.2} us", name, c as f64 / n as f64, ns as f64 / 1e3 / n as f64); }
        }
        // reused calls, for comparison
        let t = Instant::now();
        for _ in 0..n { let _: i32 = sb.call("Add", (1, 2))?; }
        let reused = t.elapsed().as_secs_f64() * 1e6 / n as f64;
        println!("  reused Add (no restore), mean {:.1} us. Per call:", reused);
        for (name, c, ns) in hyperlight_host::fork_stats::take() {
            if c > 0 { println!("  {:<46} {:>6.2} calls  {:>7.2} us", name, c as f64 / n as f64, ns as f64 / 1e3 / n as f64); }
        }
    }
    let (a, b, c, d) = hyperlight_host::fork_stats::inplace_reset_coverage();
    if a > 0 {
        println!("\nin-place reset restores {a} system registers, {b} general/special registers, {c} SIMD/FP registers ({d} readable system registers could not be written back)");
    }
    Ok(())
}
