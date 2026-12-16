//! Pre-initialization (Wizer-style) on Hyperlight snapshots: instantiate the provider and the
//! function once, snapshot, then per call restore + run only initialize/input/_start/finalize.
//! Compared with the full `Run` path restored the same way, and with wasmtime warm.
//!
//! Every result is checked against wasmtime's before it is timed.
//! Run: cargo run --release --bin prepared
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{anyhow, bail, Result};
use hyperlight_host::{Sandbox, SandboxBuilder};
use wasmtime::{Config, Engine, Linker, Module, Store};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

#[derive(Clone, PartialEq, Debug)]
struct Outcome {
    trap: String,
    output: Vec<u8>,
    logs: Vec<u8>,
}

fn median(v: &mut Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn build(dir: &str, example: &str) -> Result<Sandbox> {
    let elf = root().join(format!("{dir}/{example}/guest.elf"));
    let cfg: HashMap<String, usize> = std::fs::read_to_string(format!("{}.cfg", elf.display()))?
        .lines()
        .filter(|l| !l.starts_with('#') && l.contains('='))
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            Some((k.trim().to_string(), v.trim().parse().ok()?))
        })
        .collect();
    SandboxBuilder::from_file(&elf)
        .scratch_size(cfg["scratch_bytes"])
        .host_to_guest_buffer_size(cfg["io_buffer_bytes"])
        .host_to_guest_pool_pages(cfg["io_pool_pages"])
        .guest_to_host_buffer_size(cfg["io_buffer_bytes"])
        .guest_to_host_pool_pages(cfg["io_pool_pages"])
        .build()
        .map_err(|e| anyhow!("sandbox create: {e:?}"))
}

fn decode(ret: &[u8]) -> Result<Outcome> {
    if ret.len() < 20 {
        bail!("short result");
    }
    let i32_at = |o: usize| i32::from_le_bytes(ret[o..o + 4].try_into().unwrap());
    let u32_at = |o: usize| u32::from_le_bytes(ret[o..o + 4].try_into().unwrap()) as usize;
    let (trap, error) = (i32_at(0), i32_at(4));
    let (sl, ol, ll) = (u32_at(8), u32_at(12), u32_at(16));
    if 20usize.checked_add(sl).and_then(|n| n.checked_add(ol)).and_then(|n| n.checked_add(ll)) != Some(ret.len()) {
        bail!("bad lengths");
    }
    let status = String::from_utf8_lossy(&ret[20..20 + sl]).into_owned();
    if error != 0 {
        bail!("runtime error {status}");
    }
    let class = if trap == 0 { "0".into() } else { status.split('\n').next().unwrap_or("?").to_string() };
    Ok(Outcome { trap: class, output: ret[20 + sl..20 + sl + ol].to_vec(), logs: ret[20 + sl + ol..].to_vec() })
}

fn call(sb: &mut Sandbox, func: &str, input: &[u8]) -> Result<Outcome> {
    let ret: Vec<u8> = sb.call(func, input.to_vec()).map_err(|e| anyhow!("{func}: {e:?}"))?;
    decode(&ret)
}

fn wasmtime_outcome(example: &str, input: &[u8]) -> Result<Outcome> {
    let r = root();
    let engine = Engine::new(Config::new().consume_fuel(true))?;
    let provider = Module::from_file(&engine, r.join("../shopify-function-wasm-api/target/wasm32-unknown-unknown/release/shopify_function_provider.wasm"))?;
    let guest = Module::from_file(&engine, r.join(format!("out/lifted/{example}/merged.wasm")))?;
    let mut store = Store::new(&engine, ());
    store.set_fuel(u64::MAX)?;
    let mut linker = Linker::new(&engine);
    let pi = linker.instantiate(&mut store, &provider)?;
    let off = pi.get_typed_func::<i32, i32>(&mut store, "initialize")?.call(&mut store, input.len() as _)?;
    let mem = pi.get_memory(&mut store, "memory").unwrap();
    mem.write(&mut store, off as usize, input)?;
    linker.instance(&mut store, "shopify_function_v2", pi)?;
    let run = (|| -> Result<()> {
        let gi = linker.instantiate(&mut store, &guest)?;
        gi.get_typed_func::<(), ()>(&mut store, "_start")?.call(&mut store, ())
    })();
    let ro = pi.get_typed_func::<(), u32>(&mut store, "finalize")?.call(&mut store, ())? as usize;
    let mut rec = [0u8; 24];
    mem.read(&store, ro, &mut rec)?;
    let u = |i: usize| u32::from_le_bytes(rec[i..i + 4].try_into().unwrap()) as usize;
    let mut output = vec![0; u(4)];
    mem.read(&store, u(0), &mut output)?;
    let mut logs = vec![0; u(12) + u(20)];
    mem.read(&store, u(8), &mut logs[..u(12)])?;
    mem.read(&store, u(16), &mut logs[u(12)..])?;
    let trap = match run {
        Ok(()) => "0".to_string(),
        Err(e) => match e.downcast_ref::<wasmtime::Trap>() {
            Some(wasmtime::Trap::UnreachableCodeReached) => "unreachable".into(),
            other => format!("other:{other:?}"),
        },
    };
    Ok(Outcome { trap, output, logs })
}

fn wasmtime_warm_median(example: &str, input: &[u8]) -> Result<f64> {
    let r = root();
    let engine = Engine::new(Config::new().consume_fuel(true))?;
    let provider = Module::from_file(&engine, r.join("../shopify-function-wasm-api/target/wasm32-unknown-unknown/release/shopify_function_provider.wasm"))?;
    let guest = Module::from_file(&engine, r.join(format!("out/lifted/{example}/merged.wasm")))?;
    let pre = Linker::<()>::new(&engine).instantiate_pre(&provider)?;
    let mut t = vec![];
    for i in 0..2050 {
        let s = Instant::now();
        {
            let mut store = Store::new(&engine, ());
            store.set_fuel(u64::MAX)?;
            let mut linker = Linker::new(&engine);
            let pi = pre.instantiate(&mut store)?;
            let off = pi.get_typed_func::<i32, i32>(&mut store, "initialize")?.call(&mut store, input.len() as _)?;
            let mem = pi.get_memory(&mut store, "memory").unwrap();
            mem.write(&mut store, off as usize, input)?;
            linker.instance(&mut store, "shopify_function_v2", pi)?;
            let gi = linker.instantiate(&mut store, &guest)?;
            let _ = gi.get_typed_func::<(), ()>(&mut store, "_start")?.call(&mut store, ());
            let ro = pi.get_typed_func::<(), u32>(&mut store, "finalize")?.call(&mut store, ())? as usize;
            let mut rec = [0u8; 24];
            mem.read(&store, ro, &mut rec)?;
        }
        if i >= 50 {
            t.push(s.elapsed().as_secs_f64() * 1e6);
        }
    }
    Ok(median(&mut t))
}

fn main() -> Result<()> {
    let r = root();
    println!("# Pre-initialized (snapshot after instantiate) vs full Run, both restored per call");
    println!("Apple M5, HVF, microseconds per invocation (restore + call), medians of 1500; one process.\n");
    println!("| case | scratch | full Run, restored | PRE-INITIALIZED, restored | split (restore + call) | wasmtime warm |");
    println!("|---|---|---:|---:|---|---:|");

    for (case, example, file) in [
        ("echo-small", "echo", "echo-small"),
        ("echo-64k", "echo", "echo-64k"),
        ("cart-2", "cart-checkout-validation-wasm-api", "cart-2"),
        ("cart-100", "cart-checkout-validation-wasm-api", "cart-100"),
        ("log", "log", "log"),
        ("panic", "panic", "panic"),
    ] {
        let input = std::fs::read(r.join(format!("bench/inputs/{file}.mp")))?;
        let expected = wasmtime_outcome(example, &input)?;
        let warm = wasmtime_warm_median(example, &input)?;
        for (dir, label) in [("out/hl-small", "12 MiB"), ("out/hl", "57 MiB")] {
            // full Run, restored
            let mut sb = build(dir, example)?;
            let snap = sb.snapshot().map_err(|e| anyhow!("{e:?}"))?;
            let mut full = vec![];
            for i in 0..1550 {
                let t = Instant::now();
                sb.restore(snap.clone()).map_err(|e| anyhow!("{e:?}"))?;
                let out = call(&mut sb, "Run", &input)?;
                let d = t.elapsed().as_secs_f64() * 1e6;
                if out != expected {
                    bail!("{case}: full Run differs from wasmtime");
                }
                if i >= 50 {
                    full.push(d);
                }
            }
            // pre-initialized: Init once, snapshot, then restore + RunPrepared
            let mut sb = build(dir, example)?;
            let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("Init: {e:?}"))?;
            let snap = sb.snapshot().map_err(|e| anyhow!("{e:?}"))?;
            let (mut total, mut restore, mut callv) = (vec![], vec![], vec![]);
            for i in 0..1550 {
                let t0 = Instant::now();
                sb.restore(snap.clone()).map_err(|e| anyhow!("{e:?}"))?;
                let t1 = Instant::now();
                let out = call(&mut sb, "RunPrepared", &input)?;
                let t2 = Instant::now();
                if out != expected {
                    bail!("{case}: RunPrepared differs from wasmtime (got trap {}, {} output bytes)", out.trap, out.output.len());
                }
                if i >= 50 {
                    total.push((t2 - t0).as_secs_f64() * 1e6);
                    restore.push((t1 - t0).as_secs_f64() * 1e6);
                    callv.push((t2 - t1).as_secs_f64() * 1e6);
                }
            }
            println!(
                "| {case} | {label} | {:.0} | **{:.0}** | {:.0} + {:.0} | {:.0} |",
                median(&mut full),
                median(&mut total),
                median(&mut restore),
                median(&mut callv),
                warm
            );
        }
    }

    // ---- isolation checks for the pre-initialized path
    println!("\n## Isolation checks (pre-initialized path, 12 MiB image)");
    {
        // 1. Alternating different inputs, restoring each time: every result must equal wasmtime's
        //    for that input, so nothing from one call is visible in the next.
        let inputs: Vec<(String, Vec<u8>, Outcome)> = ["echo-small", "echo-64k"]
            .iter()
            .map(|f| {
                let i = std::fs::read(r.join(format!("bench/inputs/{f}.mp"))).unwrap();
                let o = wasmtime_outcome("echo", &i).unwrap();
                (f.to_string(), i, o)
            })
            .collect();
        let mut sb = build("out/hl-small", "echo")?;
        let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("{e:?}"))?;
        let snap = sb.snapshot().map_err(|e| anyhow!("{e:?}"))?;
        let mut ok = true;
        for round in 0..200 {
            let (name, input, want) = &inputs[round % 2];
            sb.restore(snap.clone()).map_err(|e| anyhow!("{e:?}"))?;
            let got = call(&mut sb, "RunPrepared", input)?;
            if &got != want {
                ok = false;
                println!("  MISMATCH on round {round} ({name})");
            }
        }
        println!("- alternating a 14 B and a 64 KiB input for 200 restored calls, each equal to wasmtime's: {}", if ok { "yes" } else { "NO" });

        // 2. The logging example accumulates logs inside the provider. Restored each time, the
        //    logs must be identical on every call.
        let log_in = std::fs::read(r.join("bench/inputs/log.mp"))?;
        let want = wasmtime_outcome("log", &log_in)?;
        let mut sb = build("out/hl-small", "log")?;
        let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("{e:?}"))?;
        let snap = sb.snapshot().map_err(|e| anyhow!("{e:?}"))?;
        let mut same = true;
        for _ in 0..200 {
            sb.restore(snap.clone()).map_err(|e| anyhow!("{e:?}"))?;
            same &= call(&mut sb, "RunPrepared", &log_in)? == want;
        }
        println!("- `log` function (stateful logs in the provider), 200 restored calls, logs identical to wasmtime's every time: {}", if same { "yes" } else { "NO" });

        // 3. Misuse: no restore between calls. A prepared state is single use.
        let mut sb = build("out/hl-small", "log")?;
        let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("{e:?}"))?;
        let first = call(&mut sb, "RunPrepared", &log_in);
        let second = call(&mut sb, "RunPrepared", &log_in);
        println!(
            "- `log` with two RunPrepared calls and NO restore between them: first {}, second {} (this function keeps no state, so it proves nothing about safety; see leak-probe below)",
            match &first { Ok(o) if *o == want => "correct".to_string(), Ok(o) => format!("differs (trap {})", o.trap), Err(e) => format!("error: {e}") },
            match &second { Ok(o) if *o == want => "correct".to_string(), Ok(o) => format!("DIFFERS (trap {}, {} log bytes vs {})", o.trap, o.logs.len(), want.logs.len()), Err(e) => format!("error: {e}") },
        );

        // 4. A function that carries state in its own memory: `leak-probe` traps (unreachable) if
        //    address 1000 of its memory is already non-zero, then writes there.
        let empty: Vec<u8> = vec![];
        let t = |o: &Result<Outcome>| match o { Ok(o) => o.trap.clone(), Err(e) => format!("error {e}") };
        let mut sb = build("out/hl-small", "leak-probe")?;
        let a = call(&mut sb, "Run", &empty);
        let b = call(&mut sb, "Run", &empty);
        println!("- leak-probe, FULL Run twice on one sandbox with NO restore: first trap={}, second trap={} (the full path re-instantiates and clears, so it is safe even without a reset)", t(&a), t(&b));

        let mut sb = build("out/hl-small", "leak-probe")?;
        let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("{e:?}"))?;
        let a = call(&mut sb, "RunPrepared", &empty);
        let b = call(&mut sb, "RunPrepared", &empty);
        println!("- leak-probe, RunPrepared twice with NO restore: first trap={}, second trap={} (state from the first run is visible to the second: it is NOT safe without a restore)", t(&a), t(&b));

        let mut sb = build("out/hl-small", "leak-probe")?;
        let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("{e:?}"))?;
        let snap = sb.snapshot().map_err(|e| anyhow!("{e:?}"))?;
        let mut all_ok = true;
        for _ in 0..200 {
            sb.restore(snap.clone()).map_err(|e| anyhow!("{e:?}"))?;
            all_ok &= matches!(call(&mut sb, "RunPrepared", &empty), Ok(o) if o.trap == "0");
        }
        println!("- leak-probe, RunPrepared with a restore before each of 200 calls: all ran clean (no leaked state): {}", if all_ok { "yes" } else { "NO" });
    }
    Ok(())
}
