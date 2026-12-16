//! FORK: invariant check for the selective golden restore. After every restore, all of scratch must
//! equal the golden image (HL_FORK_TEST_VERIFY=1 makes the fork compare it). Runs real calls with
//! varying inputs, then repeats with each negative control, which must break the invariant.
use anyhow::{anyhow, Result};
use hyperlight_host::{GoldenImage, Sandbox, SandboxBuilder};

fn build(r: &std::path::Path, example: &str) -> Result<Sandbox> {
    SandboxBuilder::from_file(r.join(format!("out/hl-small/{example}/guest.elf"))).scratch_size(12 << 20)
        .host_to_guest_buffer_size(64 << 10).host_to_guest_pool_pages(48).guest_to_host_buffer_size(64 << 10).guest_to_host_pool_pages(48)
        .build().map_err(|e| anyhow!("{e:?}"))
}
fn call(sb: &mut Sandbox, input: &[u8]) -> Result<()> { let _: Vec<u8> = sb.call("RunPrepared", input.to_vec()).map_err(|e| anyhow!("{e:?}"))?; Ok(()) }

fn prepare(r: &std::path::Path, example: &str, warm: &[u8]) -> Result<(Sandbox, GoldenImage)> {
    let mut sb = build(r, example)?;
    let _: i32 = sb.call("Init", ()).map_err(|e| anyhow!("{e:?}"))?;
    let _: i32 = sb.call("Prefault", (512_i32, 32_i32)).map_err(|e| anyhow!("{e:?}"))?;
    let _: i32 = sb.call("PrefaultMemories", 4_i32).map_err(|e| anyhow!("{e:?}"))?;
    let mut g = sb.fork_capture_golden().map_err(|e| anyhow!("{e:?}"))?;
    sb.fork_restore_golden(&g).map_err(|e| anyhow!("{e:?}"))?; call(&mut sb, warm)?;
    sb.fork_protect_golden(&mut g).map_err(|e| anyhow!("{e:?}"))?;
    for _ in 0..4 { sb.fork_restore_golden(&g).map_err(|e| anyhow!("{e:?}"))?; call(&mut sb, warm)?; sb.fork_promote_faulted(&mut g).map_err(|e| anyhow!("{e:?}"))?; }
    Ok((sb, g))
}

fn main() -> Result<()> {
    unsafe { std::env::set_var("HL_FORK_VCPU_RESET", "inplace"); std::env::set_var("HL_FORK_TEST_VERIFY", "1") };
    let r = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let inp = |f: &str| std::fs::read(r.join(format!("bench/inputs/{f}.mp"))).unwrap();
    let mode = if std::env::var("HL_FORK_TEST_NO_HOST_DIRTY").is_ok() { "NEGATIVE CONTROL: host writes not tracked" }
        else if std::env::var("HL_FORK_TEST_SKIP_FAULTED").is_ok() { "NEGATIVE CONTROL: guest writes through the protection not put back" }
        else { "normal" };
    println!("mode: {mode}");
    let mut bad_total = 0;
    for (example, inputs) in [("echo", vec!["echo-small", "echo-64k"]), ("cart-checkout-validation-wasm-api", vec!["cart-2", "cart-100"]), ("log", vec!["log"]), ("panic", vec!["panic"])] {
        // Learn on the first input; then alternate all inputs, including ones the hot set was not
        // learned from, so writes outside it go through the protection.
        let (mut sb, g) = prepare(&r, example, &inp(inputs[0]))?;
        let _ = hyperlight_host::fork_stats::take_verify();
        let _ = hyperlight_host::fork_stats::take_protect_faults();
        for k in 0..400 { call(&mut sb, &inp(inputs[k % inputs.len()]))?; sb.fork_restore_golden(&g).map_err(|e| anyhow!("{e:?}"))?; }
        let (n, bad, pages) = hyperlight_host::fork_stats::take_verify();
        let pf = hyperlight_host::fork_stats::take_protect_faults();
        println!("- {example:<36} {n} restores checked, {bad} left scratch different from the golden image ({pages} pages); protection faults {pf}");
        bad_total += bad;
    }
    println!("\nresult: {}", if bad_total == 0 { "every restore reproduced the golden image exactly" } else { "INVARIANT BROKEN" });
    std::process::exit(if bad_total == 0 { 0 } else { 1 });
}
