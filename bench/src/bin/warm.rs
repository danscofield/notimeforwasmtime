//! Warm path: a reused sandbox, reset between calls by the guest itself (dirty-page tracking and
//! restore from a pristine copy), with NO host-side restore. Correctness and isolation first,
//! speed after.
//!
//! Run: cargo run --release --bin warm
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

fn build(dir: &str, name: &str) -> Result<Sandbox> {
    let elf = root().join(format!("{dir}/{name}/guest.elf"));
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
        .map_err(|e| anyhow!("sandbox create {dir}/{name}: {e:?}"))
}

/// Decodes the guest's result. A runtime error (not a trap in the function) is returned as Err.
fn decode(ret: &[u8]) -> Result<Outcome> {
    let i32_at = |o: usize| i32::from_le_bytes(ret[o..o + 4].try_into().unwrap());
    let u32_at = |o: usize| u32::from_le_bytes(ret[o..o + 4].try_into().unwrap()) as usize;
    if ret.len() < 20 {
        bail!("short result");
    }
    let (trap, error) = (i32_at(0), i32_at(4));
    let (sl, ol, ll) = (u32_at(8), u32_at(12), u32_at(16));
    if 20usize.checked_add(sl).and_then(|n| n.checked_add(ol)).and_then(|n| n.checked_add(ll)) != Some(ret.len()) {
        bail!("bad lengths");
    }
    let status = String::from_utf8_lossy(&ret[20..20 + sl]).into_owned();
    if error != 0 {
        bail!("runtime error: {status}");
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

fn main() -> Result<()> {
    let r = root();
    let inp = |f: &str| std::fs::read(r.join(format!("bench/inputs/{f}.mp"))).unwrap();
    let mut failures = 0;

    // ---------------------------------------------------------------- 1. correctness
    println!("## 1. Correctness: RunWarm repeated on ONE sandbox, no host restore, results vs wasmtime");
    let groups: Vec<(&str, Vec<&str>)> = vec![
        ("echo", vec!["echo-small", "echo-64k"]),
        ("cart-checkout-validation-wasm-api", vec!["cart-2", "cart-100"]),
        ("log", vec!["log"]),
        ("panic", vec!["panic"]),
    ];
    for (example, files) in &groups {
        let wants: Vec<(Vec<u8>, Outcome)> = files.iter().map(|f| { let i = inp(f); let o = wasmtime_outcome(example, &i).unwrap(); (i, o) }).collect();
        let mut sb = build("out/hl-warm", example)?;
        let _: i32 = sb.call("InitWarm", ()).map_err(|e| anyhow!("InitWarm: {e:?}"))?;
        let mut bad = 0;
        for n in 0..400 {
            let (input, want) = &wants[n % wants.len()];
            match call(&mut sb, "RunWarm", input) {
                Ok(got) if &got == want => {}
                Ok(got) => { bad += 1; if bad < 3 { println!("   call {n}: DIFFERENT (trap {} vs {}, output {} vs {} bytes)", got.trap, want.trap, got.output.len(), want.output.len()); } }
                Err(e) => { bad += 1; if bad < 3 { println!("   call {n}: ERROR {e}"); } }
            }
        }
        println!("- {example}: 400 calls alternating {} input(s), {} wrong", files.len(), bad);
        failures += bad;
    }

    // ---------------------------------------------------------------- 2. isolation
    println!("\n## 2. Isolation: `leak-probe` traps if its memory still holds what a previous run stored");
    let empty: Vec<u8> = vec![];
    let run_n = |dir: &str, n: usize| -> Result<Vec<String>> {
        let mut sb = build(dir, "leak-probe")?;
        let _: i32 = sb.call("InitWarm", ()).map_err(|e| anyhow!("{e:?}"))?;
        // A runtime error (for example the provider failing on stale state) is an outcome, not a
        // reason to stop: record it as text.
        Ok((0..n).map(|_| call(&mut sb, "RunWarm", &empty).map(|o| o.trap).unwrap_or_else(|e| format!("ERR {e}"))).collect())
    };
    let clean = run_n("out/hl-warm-tests", 300)?;
    let all_clean = clean.iter().all(|t| t == "0");
    println!("- dirty-page reset ON,  300 RunWarm calls, no host restore: all clean = {all_clean}");
    if !all_clean { failures += 1; }
    let ctrl = run_n("out/hl-warm-nodirty", 3)?;
    // With the marking off the reset misses every write: the first call is fine, and a later one
    // must NOT be clean (the function sees its old memory, or the provider breaks on stale state).
    let teeth = ctrl[0] == "0" && ctrl[1..].iter().any(|t| t != "0");
    println!("- NEGATIVE CONTROL, dirty marking OFF, calls 1-3 = {:?} (the test can fail: {})", ctrl, if teeth { "yes" } else { "NO, the test is not sensitive" });
    if !teeth { failures += 1; }

    // Tables: table writes are not memory stores, so they are restored unconditionally. `table-leak`
    // traps if its table still holds what a previous run stored.
    {
        let outs = |dir: &str, init: &str, func: &str, n: usize| -> Result<Vec<String>> {
            let mut sb = build(dir, "table-leak")?;
            let _: i32 = sb.call(init, ()).map_err(|e| anyhow!("{e:?}"))?;
            Ok((0..n).map(|_| call(&mut sb, func, &empty).map(|o| o.trap).unwrap_or_else(|e| format!("ERR {e}"))).collect())
        };
        let no_reset = outs("out/hl-small", "Init", "RunPrepared", 3)?;
        let old_reset = outs("out/hl-warm-tablectl", "InitWarm", "RunWarm", 3)?;
        let fixed = outs("out/hl-warm-tests", "InitWarm", "RunWarm", 300)?;
        println!("- table-leak, NO reset (RunPrepared x3): {:?}  <- the leak is real", no_reset);
        println!("- table-leak, reset that restores tables only when a page is marked dirty (old behavior), x3: {:?}  <- still leaks", old_reset);
        let ok = fixed.iter().all(|t| t == "0");
        println!("- table-leak, reset that always restores tables, 300 RunWarm calls: all clean = {ok}");
        if !(no_reset[0] == "0" && no_reset[1] != "0") || !(old_reset[0] == "0" && old_reset[1..].iter().any(|t| t != "0")) || !ok { failures += 1; }
    }

    // Code protection. The host maps the image as copy-on-write pages, so a write to code or to
    // read-only data silently gets a private copy that a warm reset would never undo. Init makes
    // those pages read-only; a write then faults and aborts the guest. Control: no Init, no
    // protection, the same write succeeds.
    {
        let try_write = |init: Option<&str>, func: &str| -> String {
            let mut sb = build("out/hl-warm-profile", "echo").unwrap();
            if let Some(i) = init {
                let _: i32 = sb.call(i, ()).unwrap();
            }
            match sb.call::<i32>(func, ()) {
                Ok(_) => "write succeeded".into(),
                Err(e) => format!("BLOCKED ({})", format!("{e:?}").chars().take(28).collect::<String>()),
            }
        };
        for (func, what) in [("TryWriteCode", "own code"), ("TryWriteRodata", "read-only data")] {
            let control = try_write(None, func);
            let protected = try_write(Some("InitWarm"), func);
            println!("- write to {what:<15} without Init (control): {control:<20}  after InitWarm: {protected}");
            if !control.starts_with("write succeeded") || !protected.starts_with("BLOCKED") { failures += 1; }
        }
        // And the warm path still works end to end on a protected image (section 1 uses it too).
        let mut sb = build("out/hl-warm-profile", "echo")?;
        let _: i32 = sb.call("InitWarm", ()).map_err(|e| anyhow!("{e:?}"))?;
        let want = wasmtime_outcome("echo", &inp("echo-small"))?;
        let ok = (0..100).all(|_| call(&mut sb, "RunWarm", &inp("echo-small")).map(|o| o == want).unwrap_or(false));
        println!("- protected image, 100 RunWarm calls still equal to wasmtime's: {ok}");
        if !ok { failures += 1; }
    }

    // ---------------------------------------------------------------- 3. memory growth and traps
    println!("\n## 3. Memory growth, bulk memory and traps: each guest run 40 times on one sandbox, no host restore");
    let manifest: serde_like::Manifest = serde_like::load(&r.join("out/tests/manifest.json"))?;
    for g in ["grow-zero", "grow-ok", "grow-to-cap", "initial-zero", "unreachable", "stack-overflow", "fat-overflow", "oob-bulk-fill", "oob-bulk-copy", "div-zero", "call-indirect-bad-sig", "recurse-400", "grow-then-oob"] {
        let mut want = manifest.lifted(g).unwrap_or_else(|| "0".into());
        // The manifest marks depth-dependent guests with the sentinel "depth": the answer is "0"
        // when the recursion is well under the 500-frame limit (recurse-400), else "exhaustion".
        if want == "depth" {
            want = if g == "recurse-400" { "0".into() } else { bail!("{g}: depth-dependent expectation not handled") };
        }
        let mut sb = build("out/hl-warm-tests", g)?;
        let _: i32 = sb.call("InitWarm", ()).map_err(|e| anyhow!("InitWarm {g}: {e:?}"))?;
        let outs: Vec<String> = (0..40).map(|_| call(&mut sb, "RunWarm", &empty).map(|o| o.trap).unwrap_or_else(|e| format!("ERR {e}"))).collect();
        let ok = outs.iter().all(|t| *t == want);
        println!("- {g:<22} expected {want:<12} -> {}", if ok { "40/40 as expected".to_string() } else { format!("MISMATCH {:?}", &outs[..outs.len().min(4)]) });
        if !ok { failures += 1; }
    }

    if failures > 0 {
        println!("\n{failures} FAILURE(S): not reporting timings for a path that is not correct.");
        std::process::exit(1);
    }

    // ---------------------------------------------------------------- 4. speed
    println!("\n## 4. Speed: median microseconds per call, reused sandbox (no host restore)");
    println!("| case | full `Run` reused (clears + instantiates) | **`RunWarm` (dirty-page reset)** | `RunPrepared` no reset (floor, unsafe) | wasmtime warm |");
    println!("|---|---:|---:|---:|---:|");
    for (case, example, file) in [("echo-small", "echo", "echo-small"), ("cart-2", "cart-checkout-validation-wasm-api", "cart-2"), ("cart-100", "cart-checkout-validation-wasm-api", "cart-100"), ("log", "log", "log"), ("panic", "panic", "panic"), ("echo-64k", "echo", "echo-64k")] {
        let input = inp(file);
        let time = |dir: &str, init: Option<&str>, func: &str| -> Result<f64> {
            let mut sb = build(dir, example)?;
            if let Some(i) = init { let _: i32 = sb.call(i, ()).map_err(|e| anyhow!("{e:?}"))?; }
            let mut v = vec![];
            for i in 0..2050 {
                let t = Instant::now();
                let _: Vec<u8> = sb.call(func, input.clone()).map_err(|e| anyhow!("{e:?}"))?;
                if i >= 50 { v.push(t.elapsed().as_secs_f64() * 1e6); }
            }
            Ok(median(&mut v))
        };
        let full = time("out/hl-small", None, "Run")?;
        let warm = time("out/hl-warm", Some("InitWarm"), "RunWarm")?;
        let floor = time("out/hl-small", Some("Init"), "RunPrepared")?;
        let wt = wasmtime_warm(example, &input)?;
        println!("| {case} | {full:.0} | **{warm:.0}** | {floor:.0} | {wt:.0} |");
    }
    Ok(())
}

fn wasmtime_warm(example: &str, input: &[u8]) -> Result<f64> {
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
        if i >= 50 { t.push(s.elapsed().as_secs_f64() * 1e6); }
    }
    Ok(median(&mut t))
}

/// Just enough JSON reading for the test manifest (no extra dependency): name -> "lifted" value.
mod serde_like {
    use std::collections::HashMap;
    use std::path::Path;
    pub struct Manifest(HashMap<String, String>);
    impl Manifest {
        pub fn lifted(&self, name: &str) -> Option<String> { self.0.get(name).cloned() }
    }
    pub fn load(path: &Path) -> anyhow::Result<Manifest> {
        let text = std::fs::read_to_string(path)?;
        let mut map = HashMap::new();
        let mut current: Option<String> = None;
        for line in text.lines() {
            let t = line.trim();
            if t.ends_with(": {") && t.starts_with('"') {
                current = Some(t.trim_end_matches(": {").trim_matches('"').to_string());
            } else if let (Some(name), true) = (&current, t.starts_with("\"lifted\"")) {
                let v = t.split_once(':').unwrap().1.trim().trim_end_matches(',').trim_matches('"').to_string();
                map.insert(name.clone(), v);
            }
        }
        Ok(Manifest(map))
    }
}
