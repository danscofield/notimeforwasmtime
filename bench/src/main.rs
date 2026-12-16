//! Benchmark: the same Shopify Function inputs through
//!   - wasmtime (the production-style baseline), and
//!   - the lifted function inside a Hyperlight micro VM,
//! cold (fresh instance/sandbox per call) and warm/restored.
//!
//! Every backend runs in this one process, on the same input bytes. The first run of
//! each case is compared with wasmtime's (trap class, output bytes, log bytes); a mismatch
//! aborts the benchmark, so no timing is reported for a result that is wrong.
//!
//! Run: cargo run --release   (signs the binary for HVF; see .cargo/config.toml)
//! Env: ITERS=<n> scales iteration counts (default 1.0), CASES=a,b limits the cases.
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{anyhow, bail, Context, Result};
use hyperlight_host::{Sandbox, SandboxBuilder};
use wasmtime::{Config, Engine, InstancePre, Linker, Module, Store, Trap};

const PROVIDER_MODULE: &str = "shopify_function_v2";
const START_FUEL: u64 = u64::MAX;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// (case name, example, input file)
const CASES: &[(&str, &str, &str)] = &[
    ("echo-small", "echo", "echo-small"),
    ("echo-64k", "echo", "echo-64k"),
    ("cart-2", "cart-checkout-validation-wasm-api", "cart-2"),
    ("cart-100", "cart-checkout-validation-wasm-api", "cart-100"),
    ("log", "log", "log"),
    ("panic", "panic", "panic"),
];

/// What one invocation produced. Compared across backends.
#[derive(Clone, PartialEq, Debug)]
struct Outcome {
    trap: String, // "0" or the trap class
    output: Vec<u8>,
    logs: Vec<u8>,
}

// ---------------------------------------------------------------- statistics

#[derive(Default, Clone)]
struct Samples(Vec<f64>); // microseconds

impl Samples {
    fn push(&mut self, d: std::time::Duration) {
        self.0.push(d.as_secs_f64() * 1e6);
    }
    fn pct(&self, p: f64) -> f64 {
        let mut v = self.0.clone();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[((v.len() - 1) as f64 * p).round() as usize]
    }
}

struct Row {
    mode: String,
    total: Samples,
    /// (label, samples) for the parts of a Hyperlight invocation
    parts: Vec<(&'static str, Samples)>,
}

fn print_rows(case: &str, input_len: usize, rows: &[Row]) {
    println!("\n### {case} (input {input_len} B)");
    println!(
        "| {:<44} | {:>9} | {:>9} | {:>9} | {:>9} | {:<30} |",
        "mode", "median us", "p90 us", "p99 us", "min us", "median split"
    );
    println!("|{:-<46}|{:->11}|{:->11}|{:->11}|{:->11}|{:-<32}|", "", "", "", "", "", "");
    for r in rows {
        let split = r
            .parts
            .iter()
            .map(|(l, s)| format!("{l} {:.0}", s.pct(0.5)))
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "| {:<44} | {:>9.0} | {:>9.0} | {:>9.0} | {:>9.0} | {:<30} |",
            r.mode,
            r.total.pct(0.5),
            r.total.pct(0.9),
            r.total.pct(0.99),
            r.total.pct(0.0),
            split
        );
    }
}

// ------------------------------------------------------------------ wasmtime

fn trap_class(e: &anyhow::Error) -> String {
    match e.downcast_ref::<Trap>() {
        Some(Trap::UnreachableCodeReached) => "unreachable".into(),
        Some(Trap::MemoryOutOfBounds) => "oob".into(),
        Some(Trap::TableOutOfBounds) | Some(Trap::IndirectCallToNull) | Some(Trap::BadSignature) => "call_indirect".into(),
        Some(Trap::IntegerOverflow) => "int_overflow".into(),
        Some(Trap::IntegerDivisionByZero) => "div_by_zero".into(),
        Some(Trap::BadConversionToInteger) => "invalid_conversion".into(),
        Some(Trap::StackOverflow) => "exhaustion".into(),
        Some(other) => format!("other:{other}"),
        None => "other:non-trap".into(),
    }
}

struct Wasmtime {
    engine: Engine,
    provider: Module,
    provider_pre: InstancePre<()>,
    guest: Module,
    // Precompiled artifacts, for the "load the module on every call" mode.
    provider_bytes: Vec<u8>,
    guest_bytes: Vec<u8>,
}

impl Wasmtime {
    fn new(provider_wasm: &PathBuf, guest_wasm: &PathBuf) -> Result<Self> {
        let engine = Engine::new(Config::new().consume_fuel(true))?;
        let provider = Module::from_file(&engine, provider_wasm)?;
        let guest = Module::from_file(&engine, guest_wasm)?;
        let provider_pre = Linker::<()>::new(&engine).instantiate_pre(&provider)?;
        Ok(Wasmtime {
            provider_bytes: engine.precompile_module(&std::fs::read(provider_wasm)?)?,
            guest_bytes: engine.precompile_module(&std::fs::read(guest_wasm)?)?,
            engine,
            provider,
            provider_pre,
            guest,
        })
    }

    /// One invocation with the given (already loaded) modules: new store, instantiate the
    /// provider and the guest, run `_start`, read the result. Same flow as the repo's
    /// run_example() in integration_tests.
    fn invoke(&self, provider: &Module, guest: &Module, pre: Option<&InstancePre<()>>, input: &[u8]) -> Result<Outcome> {
        let mut store = Store::new(&self.engine, ());
        store.set_fuel(START_FUEL)?;
        let mut linker = Linker::new(&self.engine);
        let provider_instance = match pre {
            Some(p) => p.instantiate(&mut store)?,
            None => linker.instantiate(&mut store, provider)?,
        };
        let init = provider_instance.get_typed_func::<i32, i32>(&mut store, "initialize")?;
        let off = init.call(&mut store, input.len() as _)?;
        let memory = provider_instance.get_memory(&mut store, "memory").unwrap();
        memory.write(&mut store, off as usize, input)?;
        linker.instance(&mut store, PROVIDER_MODULE, provider_instance)?;

        let run = (|| -> Result<()> {
            let instance = linker.instantiate(&mut store, guest)?;
            instance.get_typed_func::<(), ()>(&mut store, "_start")?.call(&mut store, ())
        })();

        let fin = provider_instance.get_typed_func::<(), u32>(&mut store, "finalize")?;
        let rec_off = fin.call(&mut store, ())? as usize;
        let mut rec = [0u8; 24];
        memory.read(&store, rec_off, &mut rec)?;
        let u = |i: usize| u32::from_le_bytes(rec[i..i + 4].try_into().unwrap()) as usize;
        let mut output = vec![0; u(4)];
        memory.read(&store, u(0), &mut output)?;
        let mut logs = vec![0; u(12) + u(20)];
        memory.read(&store, u(8), &mut logs[..u(12)])?;
        memory.read(&store, u(16), &mut logs[u(12)..])?;
        Ok(Outcome {
            trap: match &run {
                Ok(()) => "0".into(),
                Err(e) => trap_class(e),
            },
            output,
            logs,
        })
    }

    /// Modules already loaded; new store and instances each call.
    fn warm(&self, input: &[u8]) -> Result<Outcome> {
        self.invoke(&self.provider, &self.guest, Some(&self.provider_pre), input)
    }

    /// Also deserialize both precompiled modules on every call.
    fn cold(&self, input: &[u8]) -> Result<Outcome> {
        let provider = unsafe { Module::deserialize(&self.engine, &self.provider_bytes)? };
        let guest = unsafe { Module::deserialize(&self.engine, &self.guest_bytes)? };
        self.invoke(&provider, &guest, None, input)
    }
}

// ----------------------------------------------------------------- hyperlight

struct HlImage {
    elf: PathBuf,
    cfg: HashMap<String, u64>,
}

impl HlImage {
    fn load(dir: &PathBuf, example: &str) -> Result<Self> {
        let elf = dir.join(example).join("guest.elf");
        let text = std::fs::read_to_string(format!("{}.cfg", elf.display()))
            .with_context(|| format!("{}: run hyperlight/build_function.sh {example}", elf.display()))?;
        let cfg = text
            .lines()
            .filter(|l| !l.starts_with('#') && l.contains('='))
            .filter_map(|l| {
                let (k, v) = l.split_once('=')?;
                Some((k.trim().to_string(), v.trim().parse().ok()?))
            })
            .collect();
        Ok(HlImage { elf, cfg })
    }

    fn builder(&self) -> SandboxBuilder {
        let g = |k: &str| self.cfg[k] as usize;
        SandboxBuilder::from_file(&self.elf)
            .scratch_size(g("scratch_bytes"))
            .host_to_guest_buffer_size(g("io_buffer_bytes"))
            .host_to_guest_pool_pages(g("io_pool_pages"))
            .guest_to_host_buffer_size(g("io_buffer_bytes"))
            .guest_to_host_pool_pages(g("io_pool_pages"))
    }

    fn build(&self) -> Result<Sandbox> {
        self.builder().build().map_err(|e| anyhow!("sandbox create: {e:?}"))
    }

    fn scratch_mib(&self) -> u64 {
        self.cfg["scratch_bytes"] / 1048576
    }
}

/// Calls `Run` and decodes the guest's result, checking every length first.
fn hl_call(sb: &mut Sandbox, input: &[u8]) -> Result<Outcome> {
    let ret: Vec<u8> = sb.call("Run", input.to_vec()).map_err(|e| anyhow!("guest call: {e:?}"))?;
    if ret.len() < 20 {
        bail!("result header too short");
    }
    let i32_at = |o: usize| i32::from_le_bytes(ret[o..o + 4].try_into().unwrap());
    let u32_at = |o: usize| u32::from_le_bytes(ret[o..o + 4].try_into().unwrap()) as usize;
    let (trap, error) = (i32_at(0), i32_at(4));
    let (sl, ol, ll) = (u32_at(8), u32_at(12), u32_at(16));
    if 20usize.checked_add(sl).and_then(|n| n.checked_add(ol)).and_then(|n| n.checked_add(ll)) != Some(ret.len()) {
        bail!("result lengths do not match the {} bytes returned", ret.len());
    }
    if error != 0 {
        bail!("runtime error {}", String::from_utf8_lossy(&ret[20..20 + sl]));
    }
    let status = String::from_utf8_lossy(&ret[20..20 + sl]).into_owned();
    let class = if trap == 0 { "0".to_string() } else { status.split('\n').next().unwrap_or("?").to_string() };
    Ok(Outcome { trap: class, output: ret[20 + sl..20 + sl + ol].to_vec(), logs: ret[20 + sl + ol..].to_vec() })
}

// ----------------------------------------------------------------- driver

fn scaled(n: usize, scale: f64) -> usize {
    ((n as f64 * scale) as usize).max(10)
}

fn main() -> Result<()> {
    let scale: f64 = std::env::var("ITERS").ok().and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let only: Option<Vec<String>> = std::env::var("CASES").ok().map(|s| s.split(',').map(String::from).collect());
    let r = root();
    let provider_wasm = r.join("../shopify-function-wasm-api/target/wasm32-unknown-unknown/release/shopify_function_provider.wasm");
    let hl_default = r.join("out/hl");
    let hl_small = r.join("out/hl-small");

    println!("# Benchmark: lifted function in Hyperlight vs wasmtime");
    println!("host: Apple M5, macOS (HVF). Release build. One process, same input bytes for every backend.");
    println!("iteration counts x{scale}. Times are per invocation, microseconds.");

    for (case, example, input_name) in CASES {
        if let Some(o) = &only {
            if !o.iter().any(|c| c == case) {
                continue;
            }
        }
        let input = std::fs::read(r.join(format!("bench/inputs/{input_name}.mp")))?;
        let wt = Wasmtime::new(&provider_wasm, &r.join(format!("out/lifted/{example}/merged.wasm")))?;
        let expected = wt.warm(&input)?;

        let big = HlImage::load(&hl_default, example)?;
        let small = HlImage::load(&hl_small, example).ok();

        // Correctness gate: every backend must agree with wasmtime before it is timed.
        let check = |what: &str, got: Outcome| -> Result<()> {
            if got != expected {
                bail!("{case}: {what} differs from wasmtime: trap {} vs {}, output {} vs {} bytes", got.trap, expected.trap, got.output.len(), expected.output.len());
            }
            Ok(())
        };
        check("wasmtime cold", wt.cold(&input)?)?;
        check("hyperlight", hl_call(&mut big.build()?, &input)?)?;
        if let Some(s) = &small {
            check("hyperlight (small scratch)", hl_call(&mut s.build()?, &input)?)?;
        }

        let mut rows: Vec<Row> = Vec::new();

        // --- wasmtime
        for (mode, cold, n) in [
            ("wasmtime, cold (load module + instantiate)", true, 300),
            ("wasmtime, warm (module loaded)", false, 2000),
        ] {
            let n = scaled(n, scale);
            let mut total = Samples::default();
            for i in 0..n + 20 {
                let t = Instant::now();
                let _ = if cold { wt.cold(&input)? } else { wt.warm(&input)? };
                if i >= 20 {
                    total.push(t.elapsed());
                }
            }
            rows.push(Row { mode: mode.into(), total, parts: vec![] });
        }

        // --- hyperlight, for each image size
        let mut images: Vec<(&HlImage, String)> = vec![(&big, format!("{} MiB scratch", big.scratch_mib()))];
        if let Some(s) = &small {
            images.push((s, format!("{} MiB scratch", s.scratch_mib())));
        }
        for (img, label) in images {
            // cold: fresh sandbox, one call
            {
                let n = scaled(300, scale);
                let (mut total, mut create, mut call) = (Samples::default(), Samples::default(), Samples::default());
                for i in 0..n + 20 {
                    let t0 = Instant::now();
                    let mut sb = img.build()?;
                    let t1 = Instant::now();
                    let out = hl_call(&mut sb, &input)?;
                    let t2 = Instant::now();
                    drop(sb);
                    let t3 = Instant::now();
                    if out != expected {
                        bail!("{case}: hyperlight cold result changed");
                    }
                    if i >= 20 {
                        total.push(t3 - t0);
                        create.push(t1 - t0);
                        call.push(t2 - t1);
                    }
                }
                rows.push(Row {
                    mode: format!("hyperlight, cold ({label})"),
                    total,
                    parts: vec![("create", create), ("call", call)],
                });
            }
            // restored: one sandbox, snapshot taken before the first call, restore before each call
            {
                let n = scaled(500, scale);
                let mut sb = img.build()?;
                let snap = sb.snapshot().map_err(|e| anyhow!("snapshot: {e:?}"))?;
                let (mut total, mut restore, mut call) = (Samples::default(), Samples::default(), Samples::default());
                for i in 0..n + 20 {
                    let t0 = Instant::now();
                    sb.restore(snap.clone()).map_err(|e| anyhow!("restore: {e:?}"))?;
                    let t1 = Instant::now();
                    let out = hl_call(&mut sb, &input);
                    let t2 = Instant::now();
                    // A trap in the function is a normal result; a guest abort would poison the
                    // sandbox, and restore() recovers from that, so errors here are real failures.
                    let out = out?;
                    if out != expected {
                        bail!("{case}: hyperlight restored result changed");
                    }
                    if i >= 20 {
                        total.push(t2 - t0);
                        restore.push(t1 - t0);
                        call.push(t2 - t1);
                    }
                }
                rows.push(Row {
                    mode: format!("hyperlight, restored ({label})"),
                    total,
                    parts: vec![("restore", restore), ("call", call)],
                });
            }
        }
        // reused: no reset between calls. Not isolating; for reference only.
        {
            let n = scaled(1000, scale);
            let mut sb = big.build()?;
            let mut total = Samples::default();
            for i in 0..n + 20 {
                let t = Instant::now();
                let out = hl_call(&mut sb, &input)?;
                if out != expected {
                    bail!("{case}: hyperlight reused result changed");
                }
                if i >= 20 {
                    total.push(t.elapsed());
                }
            }
            rows.push(Row { mode: format!("hyperlight, reused, NO reset ({} MiB)", big.scratch_mib()), total, parts: vec![] });
        }

        print_rows(case, input.len(), &rows);
    }
    Ok(())
}
