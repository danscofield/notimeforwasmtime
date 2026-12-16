//! Cost per page first written after a restore. `Scribble(kib)` memsets kib KiB of a static array
//! in the guest image (1 MiB, demand-backed), so it writes kib/4 pages that the restore just
//! reset. Slope over N = cost of one post-restore page fault.
use std::time::Instant;
use hyperlight_host::SandboxBuilder;

fn median(v: &mut Vec<f64>) -> f64 { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); v[v.len() / 2] }

fn main() -> hyperlight_host::Result<()> {
    let mut sb = SandboxBuilder::from_file("/tmp/probe-wx.elf").scratch_size(4 << 20).build()?;
    let snap = sb.snapshot()?;
    println!("| pages written after restore | call (restore excluded) | same call with no restore |");
    println!("|---:|---:|---:|");
    let mut pts = vec![];
    for pages in [0i32, 16, 64, 128, 256] {
        let (mut after, mut warm) = (vec![], vec![]);
        for i in 0..1550 {
            sb.restore(snap.clone())?;
            let t = Instant::now();
            let _: i32 = sb.call("Scribble", pages * 4)?;
            let a = t.elapsed().as_secs_f64() * 1e6;
            let t = Instant::now();
            let _: i32 = sb.call("Scribble", pages * 4)?;
            let w = t.elapsed().as_secs_f64() * 1e6;
            if i >= 50 { after.push(a); warm.push(w); }
        }
        let (a, w) = (median(&mut after), median(&mut warm));
        pts.push((pages as f64, a));
        println!("| {pages} | {a:.1} | {w:.1} |");
    }
    let n = pts.len() as f64;
    let (sx, sy) = (pts.iter().map(|p| p.0).sum::<f64>(), pts.iter().map(|p| p.1).sum::<f64>());
    let sxy = pts.iter().map(|p| p.0 * p.1).sum::<f64>();
    let sxx = pts.iter().map(|p| p.0 * p.0).sum::<f64>();
    let slope = (n * sxy - sx * sy) / (n * sxx - sx * sx);
    println!("\nslope: {:.3} us per page written after a restore (intercept {:.1} us)", slope, (sy - slope * sx) / n);
    Ok(())
}
