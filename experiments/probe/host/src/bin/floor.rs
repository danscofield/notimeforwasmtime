//! Floor of a host-isolated call, with no lifted code involved: the probe guest's trivial `Add`.
//!   reused:   call, call, call ... (no reset)
//!   restored: restore + call, timed separately
//! across scratch sizes. Medians of 3000, microseconds.
use std::time::Instant;
use hyperlight_host::SandboxBuilder;

fn median(v: &mut Vec<f64>) -> f64 { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); v[v.len() / 2] }

fn main() -> hyperlight_host::Result<()> {
    println!("| scratch | Add, reused | restore | Add right after restore | restore + Add |");
    println!("|---:|---:|---:|---:|---:|");
    for kib in [400usize, 1024, 2048, 4096, 12288] {
        let mut sb = SandboxBuilder::from_file("/tmp/probe-wx.elf").scratch_size(kib * 1024).build()?;
        let mut reused = vec![];
        for i in 0..3050 {
            let t = Instant::now();
            let _: i32 = sb.call("Add", (2_i32, 3_i32))?;
            if i >= 50 { reused.push(t.elapsed().as_secs_f64() * 1e6); }
        }
        let snap = sb.snapshot()?;
        let (mut rs, mut cs) = (vec![], vec![]);
        for i in 0..3050 {
            let t0 = Instant::now();
            sb.restore(snap.clone())?;
            let t1 = Instant::now();
            let _: i32 = sb.call("Add", (2_i32, 3_i32))?;
            let t2 = Instant::now();
            if i >= 50 { rs.push((t1 - t0).as_secs_f64() * 1e6); cs.push((t2 - t1).as_secs_f64() * 1e6); }
        }
        let (r, c) = (median(&mut rs), median(&mut cs));
        println!("| {} KiB | {:.1} | {:.1} | {:.1} | **{:.1}** |", kib, median(&mut reused), r, c, r + c);
    }
    Ok(())
}
