//! The floor for a warm path: RunPrepared called repeatedly on one sandbox with NO restore and no
//! clearing. Not safe (state leaks between calls); this only measures how fast a call can be if
//! all per-call reset work were free. Compare: full Run reused (clears + re-instantiates), and
//! wasmtime warm.
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{anyhow, Result};
use hyperlight_host::SandboxBuilder;

fn root() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..") }
fn median(v: &mut Vec<f64>) -> f64 { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); v[v.len() / 2] }

fn main() -> Result<()> {
    let r = root();
    println!("| case | full Run, reused (clears + instantiates) | RunPrepared, reused, NO reset (floor) | wasmtime warm (from earlier run) |");
    println!("|---|---:|---:|---:|");
    for (case, example, file, wt) in [("echo-small", "echo", "echo-small", 31), ("cart-2", "cart-checkout-validation-wasm-api", "cart-2", 28), ("cart-100", "cart-checkout-validation-wasm-api", "cart-100", 31), ("echo-64k", "echo", "echo-64k", 48)] {
        let input = std::fs::read(r.join(format!("bench/inputs/{file}.mp")))?;
        let elf = r.join(format!("out/hl-small/{example}/guest.elf"));
        let mk = || -> Result<_> {
            SandboxBuilder::from_file(&elf).scratch_size(12 << 20).host_to_guest_buffer_size(1 << 20).host_to_guest_pool_pages(768)
                .guest_to_host_buffer_size(1 << 20).guest_to_host_pool_pages(768).build().map_err(|e| anyhow!("{e:?}"))
        };
        let mut sb = mk()?;
        let mut full = vec![];
        for i in 0..2050 {
            let t = Instant::now();
            let _: Vec<u8> = sb.call("Run", input.clone()).map_err(|e| anyhow!("{e:?}"))?;
            if i >= 50 { full.push(t.elapsed().as_secs_f64() * 1e6); }
        }
        let mut sb = mk()?;
        let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("{e:?}"))?;
        let mut prep = vec![];
        for i in 0..2050 {
            let t = Instant::now();
            let _: Vec<u8> = sb.call("RunPrepared", input.clone()).map_err(|e| anyhow!("{e:?}"))?;
            if i >= 50 { prep.push(t.elapsed().as_secs_f64() * 1e6); }
        }
        println!("| {case} | {:.0} | **{:.0}** | {wt} |", median(&mut full), median(&mut prep));
    }
    Ok(())
}
