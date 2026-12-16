//! Is the guest's code read-only and its heap non-executable? Each probe runs on a fresh sandbox.
use hyperlight_host::SandboxBuilder;

fn main() {
    let elf = "/tmp/probe-wx.elf";
    for (func, what) in [
        ("WriteData", "write to a `static mut` (data/bss)"),
        ("WriteRodata", "write to read-only data (a non-mut static)"),
        ("WriteText", "write to the guest's own code"),
        ("ExecHeap", "execute an instruction written to the heap"),
    ] {
        let mut sb = SandboxBuilder::from_file(elf).scratch_size(4 << 20).build().expect("sandbox");
        let r: hyperlight_host::Result<i32> = sb.call(func, ());
        let verdict = match r {
            Ok(_) => "SUCCEEDED (not protected)".to_string(),
            Err(e) => format!("blocked: {}", format!("{e:?}").chars().take(95).collect::<String>()),
        };
        println!("{what:<48} {verdict}");
    }
}
