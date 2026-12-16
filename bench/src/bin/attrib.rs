//! FORK, measurement only: attribute the extra cost of a call right after a golden restore.
use std::time::Instant;
use anyhow::{anyhow, Result};
use hyperlight_host::{Sandbox, SandboxBuilder};

fn median(v: &mut Vec<f64>) -> f64 { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); v[v.len() / 2] }

fn build(r: &std::path::Path, example: &str) -> Result<Sandbox> {
    SandboxBuilder::from_file(r.join(format!("out/hl-small/{example}/guest.elf"))).scratch_size(12 << 20)
        .host_to_guest_buffer_size(64 << 10).host_to_guest_pool_pages(48).guest_to_host_buffer_size(64 << 10).guest_to_host_pool_pages(48)
        .build().map_err(|e| anyhow!("{e:?}"))
}

fn time(n: usize, mut f: impl FnMut() -> Result<()>) -> Result<f64> {
    let mut v = vec![];
    for i in 0..n + 50 { let t = Instant::now(); f()?; if i >= 50 { v.push(t.elapsed().as_secs_f64() * 1e6); } }
    Ok(median(&mut v))
}

fn main() -> Result<()> {
    unsafe { std::env::set_var("HL_FORK_VCPU_RESET", "inplace") };
    let r = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    println!("| case | A: reused | B: reused + vCPU reset | C: golden restore, NO vCPU reset (TLB flush only) | D: golden restore + vCPU reset (isolating) | E: like C but NO page copy (generation bump + ring rebuild only) |");
    println!("|---|---:|---:|---:|---:|---:|");
    for (case, example) in [("echo-small", "echo"), ("cart-2", "cart-checkout-validation-wasm-api"), ("echo-64k", "echo")] {
        let input = std::fs::read(r.join(format!("bench/inputs/{case}.mp")))?;
        let call = |sb: &mut Sandbox| -> Result<()> { let _: Vec<u8> = sb.call("RunPrepared", input.clone()).map_err(|e| anyhow!("{e:?}"))?; Ok(()) };

        let mut sb = build(&r, example)?;
        let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("{e:?}"))?;
        let a = time(3000, || call(&mut sb))?;
        let b = time(3000, || { sb.fork_request_vcpu_reset()?; call(&mut sb) })?;

        let mut sb = build(&r, example)?;
        let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("{e:?}"))?;
        let _: i32 = sb.call("Prefault", (512_i32, 32_i32)).map_err(|e| anyhow!("{e:?}"))?;
        let mut g = sb.fork_capture_golden().map_err(|e| anyhow!("{e:?}"))?;
        sb.fork_restore_golden(&g).map_err(|e| anyhow!("{e:?}"))?; call(&mut sb)?;
        sb.fork_protect_golden(&mut g).map_err(|e| anyhow!("{e:?}"))?;
        for _ in 0..4 { sb.fork_restore_golden(&g).map_err(|e| anyhow!("{e:?}"))?; call(&mut sb)?; sb.fork_promote_faulted(&mut g).map_err(|e| anyhow!("{e:?}"))?; }
        unsafe { std::env::set_var("HL_FORK_TEST_SKIP_VCPU_RESET", "1") };
        let c = time(3000, || { sb.fork_restore_golden(&g).map_err(|e| anyhow!("{e:?}"))?; call(&mut sb) })?;
        unsafe { std::env::set_var("HL_FORK_TEST_SKIP_COPY", "1") };
        let e = time(3000, || { sb.fork_restore_golden(&g).map_err(|e| anyhow!("{e:?}"))?; call(&mut sb) })?;
        unsafe { std::env::remove_var("HL_FORK_TEST_SKIP_COPY") };
        unsafe { std::env::remove_var("HL_FORK_TEST_SKIP_VCPU_RESET") };
        let d = time(3000, || { sb.fork_restore_golden(&g).map_err(|e| anyhow!("{e:?}"))?; call(&mut sb) })?;
        println!("| {case} | {a:.1} | {b:.1} | {c:.1} | {d:.1} | {e:.1} |");
    }
    Ok(())
}
