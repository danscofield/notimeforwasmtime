//! FORK, measurement only: what does the guest-TLB flush cost per call on its own?
//! RunPrepared on a reused sandbox (NOT isolating), with and without a flush before each call.
use std::time::Instant;
use anyhow::{anyhow, Result};
use hyperlight_host::SandboxBuilder;

fn median(v: &mut Vec<f64>) -> f64 { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); v[v.len() / 2] }

fn main() -> Result<()> {
    unsafe { std::env::set_var("HL_FORK_VCPU_RESET", "inplace") };
    let r = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    println!("| case | RunPrepared reused | same + TLB flush before each call | flush cost |");
    println!("|---|---:|---:|---:|");
    for (case, example) in [("echo-small", "echo"), ("cart-2", "cart-checkout-validation-wasm-api"), ("echo-64k", "echo")] {
        let input = std::fs::read(r.join(format!("bench/inputs/{case}.mp")))?;
        let mut sb = SandboxBuilder::from_file(r.join(format!("out/hl-small/{example}/guest.elf"))).scratch_size(12 << 20)
            .host_to_guest_buffer_size(64 << 10).host_to_guest_pool_pages(48).guest_to_host_buffer_size(64 << 10).guest_to_host_pool_pages(48)
            .build().map_err(|e| anyhow!("{e:?}"))?;
        let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("{e:?}"))?;
        let (mut a, mut b) = (vec![], vec![]);
        for i in 0..3050 {
            let t = Instant::now(); let _: Vec<u8> = sb.call("RunPrepared", input.clone()).map_err(|e| anyhow!("{e:?}"))?; let x = t.elapsed().as_secs_f64() * 1e6;
            sb.fork_request_tlb_flush();
            let t = Instant::now(); let _: Vec<u8> = sb.call("RunPrepared", input.clone()).map_err(|e| anyhow!("{e:?}"))?; let y = t.elapsed().as_secs_f64() * 1e6;
            if i >= 50 { a.push(x); b.push(y); }
        }
        let (x, y) = (median(&mut a), median(&mut b));
        println!("| {case} | {x:.1} | {y:.1} | {:.1} |", y - x);
    }
    Ok(())
}
