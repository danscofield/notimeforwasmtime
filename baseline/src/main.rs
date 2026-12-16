//! Wasmtime baseline for the lifted build (task 2).
//!
//! Mirrors `run_example()` in
//! shopify-function-wasm-api/integration_tests/tests/integration_test.rs and has the
//! same command line as `harness/harness.c`:
//!
//!   baseline <merged.wasm> <provider.wasm> <input.msgpack> <output.msgpack> <logs.txt>
//!
//! Prints one line: `trap=<class> <message> fuel=<n> time_us=<n>`.
//! `trap=0 ok` means success. Class names match harness.c.

use std::time::Instant;

use anyhow::{Context, Result};
use wasmtime::{Config, Engine, Linker, Module, Store, Trap};

const STARTING_FUEL: u64 = u64::MAX;
/// Same name the trampoline gives the provider module (`shopify_function_v<major>`).
const PROVIDER_MODULE_NAME: &str = "shopify_function_v2";

fn trap_class(e: &anyhow::Error) -> String {
    match e.downcast_ref::<Trap>() {
        Some(Trap::UnreachableCodeReached) => "unreachable".into(),
        Some(Trap::MemoryOutOfBounds) => "oob".into(),
        // wasm2c reports an out-of-range call_indirect index as call_indirect. Our
        // modules have no table ops besides call_indirect, so map them the same way.
        Some(Trap::TableOutOfBounds) => "call_indirect".into(),
        Some(Trap::IntegerOverflow) => "int_overflow".into(),
        Some(Trap::IntegerDivisionByZero) => "div_by_zero".into(),
        Some(Trap::BadConversionToInteger) => "invalid_conversion".into(),
        Some(Trap::IndirectCallToNull) | Some(Trap::BadSignature) => "call_indirect".into(),
        Some(Trap::StackOverflow) => "exhaustion".into(),
        Some(Trap::OutOfFuel) => "out_of_fuel".into(),
        Some(other) => format!("other:{other}"),
        None => "other:non-trap error".into(),
    }
}

fn le32(b: &[u8]) -> usize {
    u32::from_le_bytes(b.try_into().unwrap()) as usize
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 6 {
        eprintln!("usage: {} <merged.wasm> <provider.wasm> <input> <output> <logs>", args[0]);
        std::process::exit(2);
    }
    let input = std::fs::read(&args[3]).context("reading input")?;

    let engine = Engine::new(Config::new().consume_fuel(true))?;
    let module = Module::from_file(&engine, &args[1])?;
    let provider = Module::from_file(&engine, &args[2])?;

    let mut linker = Linker::new(&engine);
    let mut store = Store::new(&engine, ());

    // Provider: instantiate, allocate the input buffer, write the input.
    let provider_instance = linker.instantiate(&mut store, &provider)?;
    store.set_fuel(STARTING_FUEL)?;
    let init = provider_instance.get_typed_func::<i32, i32>(&mut store, "initialize")?;
    let input_offset = init.call(&mut store, input.len() as _)?;
    let memory = provider_instance.get_memory(&mut store, "memory").unwrap();
    memory.write(&mut store, input_offset as usize, &input)?;
    linker.instance(&mut store, PROVIDER_MODULE_NAME, provider_instance)?;

    // Guest: instantiate and run `_start`, as the Rust tests do. Fuel and time
    // cover instantiate + _start.
    store.set_fuel(STARTING_FUEL)?;
    let started = Instant::now();
    let result: Result<()> = (|| {
        let instance = linker.instantiate(&mut store, &module)?;
        let func = instance.get_typed_func::<(), ()>(&mut store, "_start")?;
        func.call(&mut store, ())?;
        Ok(())
    })();
    let elapsed_us = started.elapsed().as_micros();
    let fuel = STARTING_FUEL.saturating_sub(store.get_fuel().unwrap_or_default());

    // Finalize and read the output and logs, even after a trap.
    store.set_fuel(STARTING_FUEL)?;
    let finalize = provider_instance.get_typed_func::<(), u32>(&mut store, "finalize")?;
    let results_offset = finalize.call(&mut store, ())? as usize;
    let mut rec = [0u8; 24];
    memory.read(&store, results_offset, &mut rec)?;
    let (out_off, out_len) = (le32(&rec[0..4]), le32(&rec[4..8]));
    let (l1_off, l1_len) = (le32(&rec[8..12]), le32(&rec[12..16]));
    let (l2_off, l2_len) = (le32(&rec[16..20]), le32(&rec[20..24]));
    let mut output = vec![0; out_len];
    memory.read(&store, out_off, &mut output)?;
    let mut logs = vec![0; l1_len + l2_len];
    memory.read(&store, l1_off, &mut logs[..l1_len])?;
    memory.read(&store, l2_off, &mut logs[l1_len..])?;

    std::fs::write(&args[4], &output)?;
    std::fs::write(&args[5], &logs)?;

    match result {
        Ok(()) => println!("trap=0 ok fuel={fuel} time_us={elapsed_us}"),
        Err(e) => println!("trap={} {} fuel={fuel} time_us={elapsed_us}", trap_class(&e), e.root_cause()),
    }
    Ok(())
}
