//! Where does a reused (no reset) Hyperlight call spend its time, compared with a wasmtime
//! warm call? The guest image is built with FN_PROFILE=1, which adds a `RunProfile` guest
//! function that reads the ARM virtual counter around each phase of the call.
//!
//! Run: cargo run --release --bin profile
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{anyhow, Result};
use hyperlight_host::SandboxBuilder;
use wasmtime::{Config, Engine, Linker, Module, Store};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn median(v: &mut Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn load_cfg(elf: &PathBuf) -> HashMap<String, u64> {
    std::fs::read_to_string(format!("{}.cfg", elf.display()))
        .expect("cfg")
        .lines()
        .filter(|l| !l.starts_with('#') && l.contains('='))
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            Some((k.trim().to_string(), v.trim().parse().ok()?))
        })
        .collect()
}

const GUEST_PHASES: &[&str] = &[
    "guest: allocate the 33 MiB arena",
    "rt_run: reset + init",
    "rt_run: instantiate provider (clear 17 pages, init data)",
    "rt_run: copy input in",
    "rt_run: instantiate function (clear 17 pages, init data)",
    "rt_run: run the function (_start)",
    "rt_run: provider finalize",
    "rt_run: read result views",
    "guest: build the result vector",
    "guest: free the arena",
];

fn hyperlight(example: &str, input: &[u8], iters: usize, restore: bool) -> Result<(Vec<f64>, f64, f64, f64, f64)> {
    let dir = std::env::var("PROFILE_IMAGES").unwrap_or_else(|_| "out/hl-profile".into());
    let elf = root().join(format!("{dir}/{example}/guest.elf"));
    let cfg = load_cfg(&elf);
    let g = |k: &str| cfg[k] as usize;
    let mut sb = SandboxBuilder::from_file(&elf)
        .scratch_size(g("scratch_bytes"))
        .host_to_guest_buffer_size(g("io_buffer_bytes"))
        .host_to_guest_pool_pages(g("io_pool_pages"))
        .guest_to_host_buffer_size(g("io_buffer_bytes"))
        .guest_to_host_pool_pages(g("io_pool_pages"))
        .build()
        .map_err(|e| anyhow!("{e:?}"))?;

    // With `restore`, a snapshot of the clean sandbox is restored before every call.
    let snap = if restore { Some(sb.snapshot().map_err(|e| anyhow!("{e:?}"))?) } else { None };
    let mut phases: Vec<Vec<f64>> = vec![vec![]; GUEST_PHASES.len()];
    let (mut guest_total, mut host_total, mut overhead, mut clear) = (vec![], vec![], vec![], vec![]);
    let mut freq = 0u64;
    for i in 0..iters + 50 {
        if let Some(snap) = &snap {
            sb.restore(snap.clone()).map_err(|e| anyhow!("{e:?}"))?;
        }
        let t0 = Instant::now();
        let r: Vec<u8> = sb.call("RunProfile", input.to_vec()).map_err(|e| anyhow!("{e:?}"))?;
        let host_us = t0.elapsed().as_secs_f64() * 1e6;
        let u = |k: usize| u64::from_le_bytes(r[r.len() - 15 * 8 + k * 8..][..8].try_into().unwrap());
        // layout: freq, t_start, t_arena, t_run, t_result, t_end, marks[0..8]
        freq = u(0);
        let (ts, ta, tr, tres, te) = (u(1), u(2), u(3), u(4), u(5));
        let m: Vec<u64> = (0..8).map(|k| u(6 + k)).collect();
        let clear_ticks = u(14);
        let us = |a: u64, b: u64| (b.saturating_sub(a)) as f64 / freq as f64 * 1e6;
        if i < 50 {
            continue;
        }
        let vals = [
            us(ts, ta),
            us(m[0], m[1]),
            us(m[1], m[2]),
            us(m[2], m[3]),
            us(m[3], m[4]),
            us(m[4], m[5]),
            us(m[5], m[6]),
            us(m[6], m[7]),
            us(tr, tres),
            us(tres, te),
        ];
        for (p, v) in phases.iter_mut().zip(vals) {
            p.push(v);
        }
        let g_total = us(ts, te);
        guest_total.push(g_total);
        host_total.push(host_us);
        clear.push(clear_ticks as f64 / freq as f64 * 1e6);
        overhead.push(host_us - g_total);
    }
    let meds: Vec<f64> = phases.iter_mut().map(median).collect();
    Ok((meds, median(&mut guest_total), median(&mut host_total), median(&mut overhead).max(0.0), median(&mut clear)))
}

fn wasmtime(example: &str, input: &[u8], iters: usize) -> Result<(Vec<(&'static str, f64)>, f64)> {
    let r = root();
    let engine = Engine::new(Config::new().consume_fuel(true))?;
    let provider = Module::from_file(&engine, r.join("../shopify-function-wasm-api/target/wasm32-unknown-unknown/release/shopify_function_provider.wasm"))?;
    let guest = Module::from_file(&engine, r.join(format!("out/lifted/{example}/merged.wasm")))?;
    let provider_pre = Linker::<()>::new(&engine).instantiate_pre(&provider)?;

    let names = [
        "new store",
        "instantiate provider",
        "initialize + write input",
        "link provider, instantiate function",
        "run the function (_start)",
        "finalize + read result",
        "drop the store (teardown)",
    ];
    let mut cols: Vec<Vec<f64>> = vec![vec![]; names.len()];
    let mut total = vec![];
    for i in 0..iters + 50 {
        let mut mark = Instant::now();
        let mut lap = || {
            let d = mark.elapsed().as_secs_f64() * 1e6;
            mark = Instant::now();
            d
        };
        let t_all = Instant::now();
        let mut store = Store::new(&engine, ());
        store.set_fuel(u64::MAX)?;
        let mut linker = Linker::new(&engine);
        let c0 = lap();
        let pi = provider_pre.instantiate(&mut store)?;
        let c1 = lap();
        let init = pi.get_typed_func::<i32, i32>(&mut store, "initialize")?;
        let off = init.call(&mut store, input.len() as _)?;
        let mem = pi.get_memory(&mut store, "memory").unwrap();
        mem.write(&mut store, off as usize, input)?;
        let c2 = lap();
        linker.instance(&mut store, "shopify_function_v2", pi)?;
        let gi = linker.instantiate(&mut store, &guest)?;
        let c3 = lap();
        let _ = gi.get_typed_func::<(), ()>(&mut store, "_start")?.call(&mut store, ());
        let c4 = lap();
        let fin = pi.get_typed_func::<(), u32>(&mut store, "finalize")?;
        let ro = fin.call(&mut store, ())? as usize;
        let mut rec = [0u8; 24];
        mem.read(&store, ro, &mut rec)?;
        let n = u32::from_le_bytes(rec[4..8].try_into().unwrap()) as usize;
        let o = u32::from_le_bytes(rec[0..4].try_into().unwrap()) as usize;
        let mut out = vec![0; n];
        mem.read(&store, o, &mut out)?;
        let c5 = lap();
        drop(gi);
        drop(linker);
        drop(store);
        let c6 = lap();
        let t = t_all.elapsed().as_secs_f64() * 1e6;
        if i >= 50 {
            for (col, v) in cols.iter_mut().zip([c0, c1, c2, c3, c4, c5, c6]) {
                col.push(v);
            }
            total.push(t);
        }
    }
    let rows = names.iter().zip(cols.iter_mut()).map(|(n, c)| (*n, median(c))).collect();
    Ok((rows, median(&mut total)))
}

fn show_hl(title: &str, example: &str, input: &[u8], restore: bool) -> Result<()> {
    let (phases, guest_total, host_total, overhead, clear) = hyperlight(example, input, 3000, restore)?;
    println!("\n### {title}, medians of 3000 (microseconds)");
    let mut sum = 0.0;
    for (name, v) in GUEST_PHASES.iter().zip(&phases) {
        println!("  {:<62} {:>7.1}", name, v);
        sum += v;
    }
    println!("  {:<62} {:>7.1}  (sum of the phase medians {:.1})", "total inside the guest", guest_total, sum);
    println!("  {:<62} {:>7.1}", "  of the total: clearing the two new memories (memset)", clear);
    println!("  {:<62} {:>7.1}", "VM entry/exit + argument and result transfer (host - guest)", overhead);
    println!("  {:<62} {:>7.1}", "host-measured total for the call (restore not included)", host_total);
    Ok(())
}

fn main() -> Result<()> {
    let r = root();
    for (case, example, file) in [("echo-small", "echo", "echo-small"), ("cart-2", "cart-checkout-validation-wasm-api", "cart-2")] {
        let input = std::fs::read(r.join(format!("bench/inputs/{file}.mp")))?;
        show_hl(&format!("{case}: Hyperlight REUSED call (no reset)"), example, &input, false)?;
        show_hl(&format!("{case}: Hyperlight call right AFTER A RESTORE"), example, &input, true)?;

        let (rows, total) = wasmtime(example, &input, 3000)?;
        println!("\n### {case}: wasmtime warm call, medians of 3000 (microseconds)");
        let mut sum = 0.0;
        for (n, v) in &rows {
            println!("  {:<62} {:>7.1}", n, v);
            sum += v;
        }
        println!("  {:<62} {:>7.1}  (sum of the phase medians {:.1})", "total", total, sum);
    }
    Ok(())
}
