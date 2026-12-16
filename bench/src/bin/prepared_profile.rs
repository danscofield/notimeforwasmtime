//! Where does a PRE-INITIALIZED call spend its time? restore + RunPreparedProfile, with the
//! phases of the call timed by the ARM virtual counter inside the guest.
//! Needs images built with FN_PROFILE=1 in out/hl-profile-small (12 MiB scratch).
//! Run: cargo run --release --bin prepared_profile
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{anyhow, Result};
use hyperlight_host::SandboxBuilder;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}
fn median(v: &mut Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn main() -> Result<()> {
    let r = root();
    for (case, example, file) in [("echo-small", "echo", "echo-small"), ("cart-2", "cart-checkout-validation-wasm-api", "cart-2")] {
        let input = std::fs::read(r.join(format!("bench/inputs/{file}.mp")))?;
        let elf = r.join(format!("out/hl-profile-small/{example}/guest.elf"));
        let cfg: HashMap<String, usize> = std::fs::read_to_string(format!("{}.cfg", elf.display()))?
            .lines()
            .filter(|l| !l.starts_with('#') && l.contains('='))
            .filter_map(|l| {
                let (k, v) = l.split_once('=')?;
                Some((k.trim().to_string(), v.trim().parse().ok()?))
            })
            .collect();
        let mut sb = SandboxBuilder::from_file(&elf)
            .scratch_size(cfg["scratch_bytes"])
            .host_to_guest_buffer_size(cfg["io_buffer_bytes"])
            .host_to_guest_pool_pages(cfg["io_pool_pages"])
            .guest_to_host_buffer_size(cfg["io_buffer_bytes"])
            .guest_to_host_pool_pages(cfg["io_pool_pages"])
            .build()
            .map_err(|e| anyhow!("{e:?}"))?;
        let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("{e:?}"))?;
        let snap = sb.snapshot().map_err(|e| anyhow!("{e:?}"))?;

        let names = ["provider initialize", "copy input in", "run the function (_start)", "provider finalize", "result views"];
        let mut cols: Vec<Vec<f64>> = vec![vec![]; names.len()];
        let (mut restore, mut host_call, mut guest_in, mut encode, mut total) = (vec![], vec![], vec![], vec![], vec![]);
        for i in 0..3050 {
            let t0 = Instant::now();
            sb.restore(snap.clone()).map_err(|e| anyhow!("{e:?}"))?;
            let t1 = Instant::now();
            let ret: Vec<u8> = sb.call("RunPreparedProfile", input.clone()).map_err(|e| anyhow!("{e:?}"))?;
            let t2 = Instant::now();
            if i < 50 {
                continue;
            }
            let u = |k: usize| u64::from_le_bytes(ret[ret.len() - 12 * 8 + k * 8..][..8].try_into().unwrap());
            let freq = u(0) as f64;
            let us = |a: u64, b: u64| b.saturating_sub(a) as f64 / freq * 1e6;
            let m: Vec<u64> = (0..8).map(|k| u(4 + k)).collect();
            for (c, v) in cols.iter_mut().zip([us(m[0], m[1]), us(m[1], m[2]), us(m[2], m[3]), us(m[3], m[4]), us(m[4], m[5])]) {
                c.push(v);
            }
            guest_in.push(us(u(1), u(2)));
            encode.push(us(u(2), u(3)));
            restore.push((t1 - t0).as_secs_f64() * 1e6);
            host_call.push((t2 - t1).as_secs_f64() * 1e6);
            total.push((t2 - t0).as_secs_f64() * 1e6);
        }
        println!("\n### {case}: pre-initialized, restored, 12 MiB scratch. Medians of 3000, microseconds");
        println!("  {:<62} {:>7.1}", "restore (host side: reset 12 MiB scratch, remap snapshot)", median(&mut restore));
        let hc = median(&mut host_call);
        println!("  {:<62} {:>7.1}", "call, as the host sees it", hc);
        let mut inside = 0.0;
        for (n, c) in names.iter().zip(cols.iter_mut()) {
            let v = median(c);
            inside += v;
            println!("      in the guest: {:<46} {:>7.1}", n, v);
        }
        let enc = median(&mut encode);
        println!("      in the guest: {:<46} {:>7.1}", "build the result vector", enc);
        let gi = median(&mut guest_in);
        println!("      in the guest, all of the above (measured as one span) {:>13.1}", gi + enc);
        println!("  {:<62} {:>7.1}", "call minus time in the guest: VM entry/exit, argument and result transfer, first-touch faults", hc - gi - enc);
        println!("  {:<62} {:>7.1}", "total (restore + call)", median(&mut total));
        let _ = inside;
    }
    Ok(())
}
