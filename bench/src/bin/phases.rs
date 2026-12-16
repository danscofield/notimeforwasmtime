//! FORK, measurement: phases inside the guest for a reused call vs a call right after a golden
//! restore. Images built with FN_PROFILE=1 (RunPreparedProfile).
use std::time::Instant;
use anyhow::{anyhow, Result};
use hyperlight_host::{Sandbox, SandboxBuilder};

fn median(v: &mut Vec<f64>) -> f64 { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); v[v.len() / 2] }
fn build(r: &std::path::Path, example: &str) -> Result<Sandbox> {
    SandboxBuilder::from_file(r.join(format!("out/hl-profile-small/{example}/guest.elf"))).scratch_size(12 << 20)
        .host_to_guest_buffer_size(64 << 10).host_to_guest_pool_pages(48).guest_to_host_buffer_size(64 << 10).guest_to_host_pool_pages(48)
        .build().map_err(|e| anyhow!("{e:?}"))
}
const NAMES: [&str; 5] = ["provider initialize", "copy input in", "run the function", "provider finalize", "result views"];

fn sample(sb: &mut Sandbox, input: &[u8], golden: Option<&hyperlight_host::GoldenImage>) -> Result<Vec<Vec<f64>>> {
    let mut cols = vec![vec![]; 8];
    for i in 0..2050 {
        if let Some(g) = golden { sb.fork_restore_golden(g).map_err(|e| anyhow!("{e:?}"))?; }
        let t = Instant::now();
        let ret: Vec<u8> = sb.call("RunPreparedProfile", input.to_vec()).map_err(|e| anyhow!("{e:?}"))?;
        let host = t.elapsed().as_secs_f64() * 1e6;
        if i < 50 { continue; }
        let u = |k: usize| u64::from_le_bytes(ret[ret.len() - 12 * 8 + k * 8..][..8].try_into().unwrap());
        let f = u(0) as f64; let us = |a: u64, b: u64| b.saturating_sub(a) as f64 / f * 1e6;
        let m: Vec<u64> = (0..8).map(|k| u(4 + k)).collect();
        let inside = us(u(1), u(3));
        for (k, v) in [us(m[0], m[1]), us(m[1], m[2]), us(m[2], m[3]), us(m[3], m[4]), us(m[4], m[5])].into_iter().enumerate() { cols[k].push(v); }
        cols[5].push(inside); cols[6].push(host - inside); cols[7].push(host);
    }
    Ok(cols)
}

fn main() -> Result<()> {
    unsafe { std::env::set_var("HL_FORK_VCPU_RESET", "inplace") };
    let r = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    for (case, example) in [("echo-small", "echo"), ("echo-64k", "echo"), ("cart-2", "cart-checkout-validation-wasm-api")] {
        let input = std::fs::read(r.join(format!("bench/inputs/{case}.mp")))?;
        let mut sb = build(&r, example)?;
        let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("{e:?}"))?;
        let mut reused = sample(&mut sb, &input, None)?;
        let mut sb = build(&r, example)?;
        let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("{e:?}"))?;
        let _: i32 = sb.call("Prefault", (512_i32, 32_i32)).map_err(|e| anyhow!("{e:?}"))?;
        let mp: i32 = std::env::var("PREFAULT_MEM_PAGES").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        if mp > 0 { let _: i32 = sb.call("PrefaultMemories", mp).map_err(|e| anyhow!("{e:?}"))?; }
        let mut g = sb.fork_capture_golden().map_err(|e| anyhow!("{e:?}"))?;
        sb.fork_restore_golden(&g).map_err(|e| anyhow!("{e:?}"))?;
        let _: Vec<u8> = sb.call("RunPreparedProfile", input.clone()).map_err(|e| anyhow!("{e:?}"))?;
        sb.fork_protect_golden(&mut g).map_err(|e| anyhow!("{e:?}"))?;
        for _ in 0..4 { sb.fork_restore_golden(&g).map_err(|e| anyhow!("{e:?}"))?; let _: Vec<u8> = sb.call("RunPreparedProfile", input.clone()).map_err(|e| anyhow!("{e:?}"))?; sb.fork_promote_faulted(&mut g).map_err(|e| anyhow!("{e:?}"))?; }
        let mut after = sample(&mut sb, &input, Some(&g))?;
        println!("\n### {case} (medians, us)        reused   after golden restore");
        for (k, n) in NAMES.iter().enumerate() { println!("  {:<44} {:>7.1} {:>8.1}", n, median(&mut reused[k]), median(&mut after[k])); }
        println!("  {:<44} {:>7.1} {:>8.1}", "all of rt_run_prepared (one span)", median(&mut reused[5]), median(&mut after[5]));
        println!("  {:<44} {:>7.1} {:>8.1}", "outside it: VM entry/exit, dispatch, transfer", median(&mut reused[6]), median(&mut after[6]));
        println!("  {:<44} {:>7.1} {:>8.1}", "call as the host sees it (restore excluded)", median(&mut reused[7]), median(&mut after[7]));
    }
    Ok(())
}
