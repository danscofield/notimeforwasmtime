//! Does register state leak across a restore? A guest writes 10 registers it can reach, then a
//! later call reads them. Compared with what a fresh sandbox reads.
use hyperlight_host::SandboxBuilder;

const NAMES: [&str; 10] = ["TPIDR_EL0", "TPIDRRO_EL0", "CONTEXTIDR_EL1", "AFSR0_EL1", "PAR_EL1", "CNTV_CVAL_EL0", "APIAKEYLO_EL1", "TPIDR2_EL0", "FPCR", "D31"];

fn read(sb: &mut hyperlight_host::Sandbox) -> Vec<u64> {
    let b: Vec<u8> = sb.call("ReadRegs", ()).unwrap();
    b.chunks(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect()
}

fn main() {
    let mk = || SandboxBuilder::from_file("/tmp/probe-wx.elf").scratch_size(4 << 20).build().unwrap();
    let fresh = read(&mut mk());
    let secret: u64 = 0x5ec2_e7ab_cdef_1234;

    // control: no restore, the values must still be there
    let mut sb = mk();
    let _: i32 = sb.call("DirtyRegs", secret).unwrap();
    let no_restore = read(&mut sb);

    // restore between the calls
    let mut sb = mk();
    let snap = sb.snapshot().unwrap();
    let _: i32 = sb.call("DirtyRegs", secret).unwrap();
    sb.restore(snap.clone()).unwrap();
    let after_restore = read(&mut sb);

    let mode = std::env::var("HL_FORK_VCPU_RESET").unwrap_or_else(|_| "recreate".into());
    println!("vCPU reset mode: {mode}");
    println!("{:<15} {:>20} {:>20} {:>20}  verdict", "register", "fresh sandbox", "no restore", "after restore");
    let mut leaks = 0;
    let mut sensitive = 0;
    for i in 0..NAMES.len() {
        let persisted = no_restore[i] != fresh[i];
        let leaked = after_restore[i] != fresh[i];
        if persisted { sensitive += 1; }
        if leaked { leaks += 1; }
        println!("{:<15} {:>#20x} {:>#20x} {:>#20x}  {}", NAMES[i], fresh[i], no_restore[i], after_restore[i],
            if leaked { "LEAKED" } else if persisted { "reset (test is sensitive)" } else { "not persisted even without restore" });
    }
    println!("\n{sensitive} of {} registers persist without a restore; {leaks} leak across a restore", NAMES.len());
    std::process::exit(if leaks > 0 { 1 } else { 0 });
}
