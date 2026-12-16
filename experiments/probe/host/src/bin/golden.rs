//! FORK: golden-image restore (host memcpy of scratch + in-place vCPU reset).
//! 1. correctness and isolation (memory and registers), each with a control that must leak;
//! 2. speed against Hyperlight's restore, at several scratch sizes.
use std::time::Instant;
use hyperlight_host::{GoldenImage, Sandbox, SandboxBuilder};

const ELF: &str = "/tmp/probe-wx.elf";

fn median(v: &mut Vec<f64>) -> f64 { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); v[v.len() / 2] }

/// Fresh sandbox, snapshot, restore, one host-chosen warm-up call, golden image.
fn setup(scratch: usize) -> (Sandbox, std::sync::Arc<hyperlight_host::sandbox::snapshot::Snapshot>, GoldenImage) {
    let mut sb = SandboxBuilder::from_file(ELF).scratch_size(scratch).build().unwrap();
    let snap = sb.snapshot().unwrap();
    sb.restore(snap.clone()).unwrap();
    let _: i32 = sb.call("Add", (1_i32, 1_i32)).unwrap(); // warm-up: faults in the call path
    let mut g = sb.fork_capture_golden().unwrap();
    if protected() {
        // Learn the hot set from a second host-chosen call, then write-protect the rest.
        sb.fork_restore_golden(&g).unwrap();
        let _: i32 = sb.call("Add", (2_i32, 2_i32)).unwrap();
        sb.fork_protect_golden(&mut g).unwrap();
        // A few more host-chosen calls; promote any page they still had to fault in.
        for k in 0..4 {
            sb.fork_restore_golden(&g).unwrap();
            let _: i32 = sb.call("Add", (k, k)).unwrap();
            let added = sb.fork_promote_faulted(&mut g).unwrap();
            if added > 0 && std::env::var("VERBOSE").is_ok() { println!("  promoted {added} page(s) into the hot set"); }
        }
    }
    (sb, snap, g)
}

fn protected() -> bool {
    std::env::var("GOLDEN_PROTECT").as_deref() == Ok("1")
}

fn regs(sb: &mut Sandbox) -> Vec<u64> {
    let b: Vec<u8> = sb.call("ReadRegs", ()).unwrap();
    b.chunks(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect()
}

fn main() {
    let mode = std::env::var("HL_FORK_VCPU_RESET").unwrap_or_else(|_| "recreate".into());
    println!("vCPU reset mode: {mode}; golden restore: {}", if protected() { "SELECTIVE (stage-2 protected)" } else { "full copy" });
    if std::env::var("HL_FORK_TEST_SKIP_FAULTED").as_deref() == Ok("1") { println!("NEGATIVE CONTROL: pages written through the protection are NOT copied back"); }
    println!("\n## 1. Correctness and isolation (golden restore before every call)");
    let mut fails = 0;
    let mut check = |name: &str, ok: bool| { println!("- {name}: {}", if ok { "ok" } else { "FAIL" }); if !ok { fails += 1; } };

    // correctness over many calls
    let (mut sb, _s, g) = setup(1 << 20);
    let mut ok = true;
    for i in 0..2000i32 {
        sb.fork_restore_golden(&g).unwrap();
        let r: i32 = sb.call("Add", (i, 7_i32)).unwrap();
        ok &= r == i + 7;
    }
    check("2000 calls of Add(i, 7) after a golden restore, all correct", ok);

    // memory isolation: Fill writes a pattern into a static array in the guest image (copy-on-write
    // into scratch); Check sums it. A fresh guest sums to 0.
    let mut fresh = SandboxBuilder::from_file(ELF).scratch_size(1 << 20).build().unwrap();
    let zero: i32 = fresh.call("Check", 64_i32).unwrap();
    let (mut sb, _s, g) = setup(1 << 20);
    let _ = hyperlight_host::fork_stats::take_protect_faults();
    let wrote: i32 = sb.call("Fill", 64_i32).unwrap();
    let faults = hyperlight_host::fork_stats::take_protect_faults();
    if protected() { println!("  (Fill wrote 64 KiB outside the hot set: {faults} stage-2 write faults, hot set {} pages of 16 KiB)", g.hot_pages().unwrap_or(0)); }
    let control: i32 = sb.call("Check", 64_i32).unwrap(); // no reset: must still see it
    sb.fork_restore_golden(&g).unwrap();
    let after: i32 = sb.call("Check", 64_i32).unwrap();
    check(&format!("memory: control without reset sees the data (checksum {control} == {wrote})"), control == wrote && wrote != zero);
    check(&format!("memory: after golden restore the data is gone (checksum {after}, fresh {zero})"), after == zero);
    let mut all = true;
    for _ in 0..200 { let _: i32 = sb.call("Fill", 64_i32).unwrap(); sb.fork_restore_golden(&g).unwrap(); all &= sb.call::<i32>("Check", 64_i32).unwrap() == zero; }
    check("memory: 200 rounds of fill, golden restore, check: always clean", all);

    // register isolation
    let fresh_regs = regs(&mut SandboxBuilder::from_file(ELF).scratch_size(1 << 20).build().unwrap());
    let (mut sb, _s, g) = setup(1 << 20);
    let _: i32 = sb.call("DirtyRegs", 0x5ec2_e7ab_cdef_1234_u64).unwrap();
    let control = regs(&mut sb);
    sb.fork_restore_golden(&g).unwrap();
    let after = regs(&mut sb);
    let persisted = control.iter().zip(&fresh_regs).filter(|(a, b)| a != b).count();
    let leaked = after.iter().zip(&fresh_regs).filter(|(a, b)| a != b).count();
    check(&format!("registers: control without reset keeps {persisted} of 10 written registers"), persisted >= 9);
    check(&format!("registers: after golden restore {leaked} of 10 differ from a fresh sandbox"), leaked == 0);

    // a stale golden image is refused
    let (mut sb, s, g) = setup(1 << 20);
    sb.restore(s.clone()).unwrap();
    check("a golden image is refused after another restore", sb.fork_restore_golden(&g).is_err());

    if fails > 0 { println!("\n{fails} FAILURE(S): not timing an incorrect path"); std::process::exit(1); }

    println!("\n## 2. Speed: restore + Add, medians of 3000 (microseconds)");
    println!("| scratch | Hyperlight restore + Add | golden restore | Add after golden restore | **golden restore + Add** | Add reused (no reset) |");
    println!("|---:|---:|---:|---:|---:|---:|");
    for kib in [400usize, 1024, 4096] {
        let (mut sb, snap, g) = setup(kib * 1024);
        let mut hl = vec![];
        for i in 0..3050 { let t = Instant::now(); sb.restore(snap.clone()).unwrap(); let _: i32 = sb.call("Add", (1, 2)).unwrap(); if i >= 50 { hl.push(t.elapsed().as_secs_f64() * 1e6); } }
        let (mut sb, _snap, g2) = setup(kib * 1024);
        let _ = hyperlight_host::fork_stats::take_protect_faults();
        let _ = g;
        let (mut rs, mut cs, mut tot) = (vec![], vec![], vec![]);
        for i in 0..3050 {
            let t0 = Instant::now(); sb.fork_restore_golden(&g2).unwrap(); let t1 = Instant::now();
            let _: i32 = sb.call("Add", (1, 2)).unwrap(); let t2 = Instant::now();
            if i >= 50 { rs.push((t1 - t0).as_secs_f64() * 1e6); cs.push((t2 - t1).as_secs_f64() * 1e6); tot.push((t2 - t0).as_secs_f64() * 1e6); }
        }
        let mut reused = vec![];
        for i in 0..3050 { let t = Instant::now(); let _: i32 = sb.call("Add", (1, 2)).unwrap(); if i >= 50 { reused.push(t.elapsed().as_secs_f64() * 1e6); } }
        let pf = hyperlight_host::fork_stats::take_protect_faults();
        println!("| {kib} KiB | {:.1} | {:.1} | {:.1} | **{:.1}** | {:.1} |  hot pages {:?}, protection faults over 3000 calls: {pf}", median(&mut hl), median(&mut rs), median(&mut cs), median(&mut tot), median(&mut reused), g2.hot_pages());
    }
}
