//! FORK: host-isolated calls of the lifted functions at (close to) the minimum cost.
//! Per call: host restores a golden image (copying back only hot pages and pages the guest wrote
//! through stage-2 write protection), resets the vCPU in place, then RunPrepared. Nothing depends
//! on the guest. Every result is compared with wasmtime's first.
//! Run: cargo run --release --bin minimal
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{anyhow, bail, Result};
use hyperlight_host::{GoldenImage, Sandbox, SandboxBuilder};
use wasmtime::{Config, Engine, Linker, Module, Store};

fn root() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..") }
fn median(v: &mut Vec<f64>) -> f64 { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); v[v.len() / 2] }

#[derive(Clone, PartialEq, Debug)]
struct Outcome { trap: String, output: Vec<u8>, logs: Vec<u8> }

// Host-side sizes (not baked into the image): 12 MiB scratch (Init touches ~3 MiB), 64 KiB
// transfer buffers with 48 pages per direction (transfers up to about 128 KiB).
fn build(example: &str) -> Result<Sandbox> {
    SandboxBuilder::from_file(root().join(format!("out/hl-small/{example}/guest.elf")))
        .scratch_size(12 << 20)
        .host_to_guest_buffer_size(64 << 10).host_to_guest_pool_pages(48)
        .guest_to_host_buffer_size(64 << 10).guest_to_host_pool_pages(48)
        .build().map_err(|e| anyhow!("build {example}: {e:?}"))
}

fn decode(ret: &[u8]) -> Result<Outcome> {
    let i32_at = |o: usize| i32::from_le_bytes(ret[o..o + 4].try_into().unwrap());
    let u32_at = |o: usize| u32::from_le_bytes(ret[o..o + 4].try_into().unwrap()) as usize;
    if ret.len() < 20 { bail!("short result"); }
    let (trap, error) = (i32_at(0), i32_at(4));
    let (sl, ol, ll) = (u32_at(8), u32_at(12), u32_at(16));
    if 20usize.checked_add(sl).and_then(|n| n.checked_add(ol)).and_then(|n| n.checked_add(ll)) != Some(ret.len()) { bail!("bad lengths"); }
    let status = String::from_utf8_lossy(&ret[20..20 + sl]).into_owned();
    if error != 0 { bail!("runtime error: {status}"); }
    let class = if trap == 0 { "0".into() } else { status.split('\n').next().unwrap_or("?").to_string() };
    Ok(Outcome { trap: class, output: ret[20 + sl..20 + sl + ol].to_vec(), logs: ret[20 + sl + ol..].to_vec() })
}

fn run(sb: &mut Sandbox, input: &[u8]) -> Result<Outcome> {
    let r: Vec<u8> = sb.call("RunPrepared", input.to_vec()).map_err(|e| anyhow!("RunPrepared: {e:?}"))?;
    decode(&r)
}

/// Init, golden image of the post-Init state, hot set learned from `warmup`, protection on.
fn prepare(example: &str, warmup: &[u8]) -> Result<(Sandbox, GoldenImage)> {
    let mut sb = build(example)?;
    let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("Init: {e:?}"))?;
    // Map in the heap and stack later calls use, so the golden image already contains them.
    let (heap_kib, stack_kib) = prefault_sizes();
    let _: i32 = sb.call("Prefault", (heap_kib, stack_kib)).map_err(|e| anyhow!("Prefault: {e:?}"))?;
    // Map in arena pages the memories can grow into (read only; sizes and contents unchanged).
    let mem_pages = prefault_mem_pages();
    if mem_pages > 0 {
        let _: i32 = sb.call("PrefaultMemories", mem_pages).map_err(|e| anyhow!("PrefaultMemories: {e:?}"))?;
    }
    let mut g = sb.fork_capture_golden().map_err(|e| anyhow!("{e:?}"))?;
    sb.fork_restore_golden(&g).map_err(|e| anyhow!("{e:?}"))?;
    run(&mut sb, warmup)?;
    sb.fork_protect_golden(&mut g).map_err(|e| anyhow!("{e:?}"))?;
    for _ in 0..4 {
        sb.fork_restore_golden(&g).map_err(|e| anyhow!("{e:?}"))?;
        run(&mut sb, warmup)?;
        sb.fork_promote_faulted(&mut g).map_err(|e| anyhow!("{e:?}"))?;
    }
    Ok((sb, g))
}

fn prefault_sizes() -> (i32, i32) {
    let get = |k: &str, d: i32| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    (get("PREFAULT_HEAP_KIB", 512), get("PREFAULT_STACK_KIB", 32))
}

fn prefault_mem_pages() -> i32 {
    std::env::var("PREFAULT_MEM_PAGES").ok().and_then(|v| v.parse().ok()).unwrap_or(4)
}

fn wasmtime_outcome(example: &str, input: &[u8]) -> Result<Outcome> {
    let r = root();
    let engine = Engine::new(Config::new().consume_fuel(true))?;
    let provider = Module::from_file(&engine, r.join("../shopify-function-wasm-api/target/wasm32-unknown-unknown/release/shopify_function_provider.wasm"))?;
    let guest = Module::from_file(&engine, r.join(format!("out/lifted/{example}/merged.wasm")))?;
    let mut store = Store::new(&engine, ()); store.set_fuel(u64::MAX)?;
    let mut linker = Linker::new(&engine);
    let pi = linker.instantiate(&mut store, &provider)?;
    let off = pi.get_typed_func::<i32, i32>(&mut store, "initialize")?.call(&mut store, input.len() as _)?;
    let mem = pi.get_memory(&mut store, "memory").unwrap();
    mem.write(&mut store, off as usize, input)?;
    linker.instance(&mut store, "shopify_function_v2", pi)?;
    let res = (|| -> Result<()> { let gi = linker.instantiate(&mut store, &guest)?; gi.get_typed_func::<(), ()>(&mut store, "_start")?.call(&mut store, ()) })();
    let ro = pi.get_typed_func::<(), u32>(&mut store, "finalize")?.call(&mut store, ())? as usize;
    let mut rec = [0u8; 24]; mem.read(&store, ro, &mut rec)?;
    let u = |i: usize| u32::from_le_bytes(rec[i..i + 4].try_into().unwrap()) as usize;
    let mut output = vec![0; u(4)]; mem.read(&store, u(0), &mut output)?;
    let mut logs = vec![0; u(12) + u(20)]; mem.read(&store, u(8), &mut logs[..u(12)])?; mem.read(&store, u(16), &mut logs[u(12)..])?;
    let trap = match res { Ok(()) => "0".to_string(), Err(e) => match e.downcast_ref::<wasmtime::Trap>() { Some(wasmtime::Trap::UnreachableCodeReached) => "unreachable".into(), o => format!("other:{o:?}") } };
    Ok(Outcome { trap, output, logs })
}

fn wasmtime_warm(example: &str, input: &[u8]) -> Result<f64> {
    let r = root();
    let engine = Engine::new(Config::new().consume_fuel(true))?;
    let provider = Module::from_file(&engine, r.join("../shopify-function-wasm-api/target/wasm32-unknown-unknown/release/shopify_function_provider.wasm"))?;
    let guest = Module::from_file(&engine, r.join(format!("out/lifted/{example}/merged.wasm")))?;
    let pre = Linker::<()>::new(&engine).instantiate_pre(&provider)?;
    let mut t = vec![];
    for i in 0..3050 {
        let s = Instant::now();
        { let mut store = Store::new(&engine, ()); store.set_fuel(u64::MAX)?; let mut linker = Linker::new(&engine);
          let pi = pre.instantiate(&mut store)?; let off = pi.get_typed_func::<i32, i32>(&mut store, "initialize")?.call(&mut store, input.len() as _)?;
          let mem = pi.get_memory(&mut store, "memory").unwrap(); mem.write(&mut store, off as usize, input)?;
          linker.instance(&mut store, "shopify_function_v2", pi)?; let gi = linker.instantiate(&mut store, &guest)?;
          let _ = gi.get_typed_func::<(), ()>(&mut store, "_start")?.call(&mut store, ());
          let ro = pi.get_typed_func::<(), u32>(&mut store, "finalize")?.call(&mut store, ())? as usize; let mut rec = [0u8; 24]; mem.read(&store, ro, &mut rec)?; }
        if i >= 50 { t.push(s.elapsed().as_secs_f64() * 1e6); }
    }
    Ok(median(&mut t))
}

fn main() -> Result<()> {
    // In-place vCPU reset (read once, before the first vCPU is created).
    unsafe { std::env::set_var("HL_FORK_VCPU_RESET", "inplace") };
    let r = root();
    let inp = |f: &str| std::fs::read(r.join(format!("bench/inputs/{f}.mp"))).unwrap();
    let mut fails = 0;

    println!("## Isolation on this path (golden restore + stage-2 protection before every call)");
    let empty: Vec<u8> = vec![];
    for g in ["leak-probe", "table-leak"] {
        // control: no reset between two calls must leak (second call traps)
        let (mut sb, gi0) = prepare(g, &empty)?;
        sb.fork_restore_golden(&gi0).map_err(|e| anyhow!("{e:?}"))?; // start clean, then no reset
        let a = run(&mut sb, &empty)?.trap; let b = run(&mut sb, &empty)?.trap;
        let (mut sb, gi) = prepare(g, &empty)?;
        let mut clean = true;
        for _ in 0..300 { sb.fork_restore_golden(&gi).map_err(|e| anyhow!("{e:?}"))?; clean &= run(&mut sb, &empty)?.trap == "0"; }
        let control_ok = a == "0" && b != "0";
        println!("- {g}: control without reset {a} then {b} (leak detected: {control_ok}); 300 restored calls all clean: {clean}");
        if !control_ok || !clean { fails += 1; }
    }
    if fails > 0 { println!("\n{fails} FAILURE(S): not timing an incorrect path"); std::process::exit(1); }

    println!("\n## Speed: median microseconds per isolated call (restore + call), 3000 calls");
    println!("| case | wasmtime warm | Hyperlight restore (pre-initialized, 12 MiB) | **golden + stage-2 (this fork)** | split (restore + call) | hot pages (16 KiB) | protection faults |");
    println!("|---|---:|---:|---:|---|---:|---:|");
    for (case, example, file) in [("echo-small", "echo", "echo-small"), ("cart-2", "cart-checkout-validation-wasm-api", "cart-2"), ("cart-100", "cart-checkout-validation-wasm-api", "cart-100"), ("log", "log", "log"), ("panic", "panic", "panic"), ("echo-64k", "echo", "echo-64k")] {
        let input = inp(file);
        let want = wasmtime_outcome(example, &input)?;
        let wt = wasmtime_warm(example, &input)?;

        // Hyperlight's own restore of a snapshot taken after Init (same image and sizes)
        let mut sb = build(example)?;
        let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("{e:?}"))?;
        let snap = sb.snapshot().map_err(|e| anyhow!("{e:?}"))?;
        let mut hl = vec![];
        for i in 0..3050 {
            let t = Instant::now(); sb.restore(snap.clone()).map_err(|e| anyhow!("{e:?}"))?; let o = run(&mut sb, &input)?;
            if o != want { bail!("{case}: Hyperlight restore result differs"); }
            if i >= 50 { hl.push(t.elapsed().as_secs_f64() * 1e6); }
        }
        drop(sb);

        let (mut sb, g) = prepare(example, &input)?;
        let _ = hyperlight_host::fork_stats::take_protect_faults();
        let (mut tot, mut rs, mut cs) = (vec![], vec![], vec![]);
        for i in 0..3050 {
            let t0 = Instant::now(); sb.fork_restore_golden(&g).map_err(|e| anyhow!("{e:?}"))?; let t1 = Instant::now();
            let o = run(&mut sb, &input)?; let t2 = Instant::now();
            if o != want { bail!("{case}: golden result differs from wasmtime (trap {} vs {})", o.trap, want.trap); }
            if i >= 50 { tot.push((t2 - t0).as_secs_f64() * 1e6); rs.push((t1 - t0).as_secs_f64() * 1e6); cs.push((t2 - t1).as_secs_f64() * 1e6); }
        }
        let pf = hyperlight_host::fork_stats::take_protect_faults();
        if std::env::var("BREAKDOWN").is_ok() {
            let _ = hyperlight_host::fork_stats::take();
            for _ in 0..3000 { sb.fork_restore_golden(&g).map_err(|e| anyhow!("{e:?}"))?; run(&mut sb, &input)?; }
            for (name, c, ns) in hyperlight_host::fork_stats::take() {
                if c > 0 { eprintln!("    {case}: {:<44} {:>5.2} per call {:>7.2} us", name, c as f64 / 3000.0, ns as f64 / 1e3 / 3000.0); }
            }
        }
        println!("| {case} | {wt:.0} | {:.0} | **{:.0}** | {:.1} + {:.1} | {} | {pf} |", median(&mut hl), median(&mut tot), median(&mut rs), median(&mut cs), g.hot_pages().unwrap_or(0));
    }
    Ok(())
}
