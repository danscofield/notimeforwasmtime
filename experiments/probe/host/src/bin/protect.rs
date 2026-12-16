//! Can the guest make its own code read-only, and does that hold up?
use hyperlight_host::SandboxBuilder;

fn verdict<T>(r: hyperlight_host::Result<T>) -> String {
    match r {
        Ok(_) => "ok".to_string(),
        Err(e) => format!("BLOCKED: {}", format!("{e:?}").chars().take(100).collect::<String>().replace('\n', " ")),
    }
}

fn main() {
    let elf = "/tmp/probe-wx.elf";
    let mk = || SandboxBuilder::from_file(elf).scratch_size(4 << 20).build().expect("sandbox");

    // 1. Baseline: nothing protected.
    let mut sb = mk();
    println!("1. baseline, no protection:");
    println!("   write to own code            -> {}", verdict(sb.call::<i32>("WriteText", ())));

    // 2. Protect, then check the guest still works and writes are blocked.
    let mut sb = mk();
    let ext: Vec<u8> = sb.call("TextExtent", ()).unwrap();
    let (s, e) = (u64::from_le_bytes(ext[0..8].try_into().unwrap()), u64::from_le_bytes(ext[8..16].try_into().unwrap()));
    println!("2. after ProtectCode (text extent {:#x}..{:#x}, {} KiB):", s, e, (e - s) / 1024);
    println!("   ProtectCode                  -> {}", verdict(sb.call::<i32>("ProtectCode", ())));
    let add: hyperlight_host::Result<i32> = sb.call("Add", (2_i32, 3_i32));
    println!("   guest still runs: Add(2,3)   -> {}", match add { Ok(v) => format!("ok = {v}"), Err(e) => format!("FAILED {e:?}") });
    println!("   write to own code            -> {}", verdict(sb.call::<i32>("WriteText", ())));
    let mut sb = mk();
    let _: i32 = sb.call("ProtectCode", ()).unwrap();
    println!("   (fresh sandbox, protected) write to read-only data -> {}", verdict(sb.call::<i32>("WriteRodata", ())));
    let mut sb = mk();
    let _: i32 = sb.call("ProtectCode", ()).unwrap();
    println!("   (fresh sandbox, protected) write to a static mut   -> {}   (must still work)", verdict(sb.call::<i32>("WriteData", ())));

    // 3. Does the protection survive snapshot and restore?
    let mut sb = mk();
    let _: i32 = sb.call("ProtectCode", ()).unwrap();
    let snap = sb.snapshot().expect("snapshot");
    sb.restore(snap.clone()).expect("restore");
    let add: hyperlight_host::Result<i32> = sb.call("Add", (2_i32, 3_i32));
    println!("3. protect, snapshot, restore:");
    println!("   guest still runs: Add(2,3)   -> {}", match add { Ok(v) => format!("ok = {v}"), Err(e) => format!("FAILED {e:?}") });
    println!("   write to own code            -> {}", verdict(sb.call::<i32>("WriteText", ())));
}
