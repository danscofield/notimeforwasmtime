//! How small can the scratch and the transfer pools be for the pre-initialized path, and what
//! does that do to the per-call cost? The host-side sizes are not baked into the image, so the
//! same ELF (out/hl-small/<example>) is run under different settings.
//! Run: cargo run --release --bin scratch_sweep
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{anyhow, bail, Result};
use hyperlight_host::SandboxBuilder;

const KIB: usize = 1024;
const MIB: usize = 1024 * 1024;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}
fn median(v: &mut Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// Returns (restore us, call us, result bytes) or why it failed.
fn run(example: &str, input: &[u8], scratch: usize, buf: usize, pages: usize) -> Result<(f64, f64, Vec<u8>)> {
    let elf = root().join(format!("out/hl-small/{example}/guest.elf"));
    let mut sb = SandboxBuilder::from_file(&elf)
        .scratch_size(scratch)
        .host_to_guest_buffer_size(buf)
        .host_to_guest_pool_pages(pages)
        .guest_to_host_buffer_size(buf)
        .guest_to_host_pool_pages(pages)
        .build()
        .map_err(|e| anyhow!("create: {}", format!("{e:?}").chars().take(60).collect::<String>()))?;
    let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("Init: {}", format!("{e:?}").chars().take(60).collect::<String>()))?;
    let snap = sb.snapshot().map_err(|e| anyhow!("snapshot: {e:?}"))?;
    let (mut rs, mut cs) = (vec![], vec![]);
    let mut first = None;
    for i in 0..1250 {
        let t0 = Instant::now();
        sb.restore(snap.clone()).map_err(|e| anyhow!("restore: {e:?}"))?;
        let t1 = Instant::now();
        let ret: Vec<u8> = sb
            .call("RunPrepared", input.to_vec())
            .map_err(|e| anyhow!("call: {}", format!("{e:?}").chars().take(70).collect::<String>()))?;
        let t2 = Instant::now();
        if first.is_none() {
            first = Some(ret.clone());
        } else if first.as_ref() != Some(&ret) {
            bail!("result changed between calls");
        }
        if i >= 50 {
            rs.push((t1 - t0).as_secs_f64() * 1e6);
            cs.push((t2 - t1).as_secs_f64() * 1e6);
        }
    }
    Ok((median(&mut rs), median(&mut cs), first.unwrap()))
}

fn main() -> Result<()> {
    let r = root();
    // (scratch, buffer size, pool pages per direction)
    let configs: Vec<(usize, usize, usize)> = vec![
        (12 * MIB, MIB, 768),      // what the benchmarks used
        (8 * MIB, MIB, 768),
        (7 * MIB, MIB, 768),
        (6 * MIB, 256 * KIB, 192), // 256 KiB buffers
        (5 * MIB, 256 * KIB, 192),
        (4 * MIB, 256 * KIB, 192),
        (4 * MIB, 64 * KIB, 48),   // 64 KiB buffers
        (3 * MIB, 64 * KIB, 48),
        (2 * MIB + 512 * KIB, 64 * KIB, 48),
        (2 * MIB, 64 * KIB, 48),
    ];
    for (case, example, file) in [("echo-small (14 B)", "echo", "echo-small"), ("cart-100 (8.3 KB)", "cart-checkout-validation-wasm-api", "cart-100"), ("echo-64k (64 KiB)", "echo", "echo-64k")] {
        let input = std::fs::read(r.join(format!("bench/inputs/{file}.mp")))?;
        println!("\n### {case}: pre-initialized, restored per call (medians of 1200, microseconds)");
        println!("| scratch | transfer buffer | pool pages | restore | call | total | result |");
        println!("|---:|---:|---:|---:|---:|---:|---|");
        let mut reference: Option<Vec<u8>> = None;
        for (scratch, buf, pages) in &configs {
            let label = |n: usize| if n >= MIB { format!("{} MiB", n as f64 / MIB as f64) } else { format!("{} KiB", n / KIB) };
            match run(example, &input, *scratch, *buf, *pages) {
                Ok((rs, cs, ret)) => {
                    let same = match &reference { None => { reference = Some(ret); true } Some(r0) => *r0 == ret };
                    println!("| {} | {} | {} | {:.0} | {:.0} | **{:.0}** | {} |", label(*scratch), label(*buf), pages, rs, cs, rs + cs, if same { "same" } else { "DIFFERENT" });
                }
                Err(e) => println!("| {} | {} | {} | | | | fails: {} |", label(*scratch), label(*buf), pages, e),
            }
        }
    }
    Ok(())
}
