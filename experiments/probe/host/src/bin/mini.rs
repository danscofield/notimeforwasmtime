use hyperlight_host::SandboxBuilder;
fn main() {
    for mib in [2usize, 8, 33] {
        for scratch_kib in [400usize, 512, 1024, 2048, 4096, 8192, 16384, 32768, 65536] {
            let elf = format!("/tmp/probe-arena-{mib}.elf");
            let r = SandboxBuilder::from_file(&elf).scratch_size(scratch_kib * 1024).build();
            let ok = match r {
                Ok(mut sb) => match sb.call::<i32>("Fill", 64_i32) {
                    Ok(_) => "ok".to_string(),
                    Err(e) => format!("call failed: {}", format!("{e:?}").chars().take(60).collect::<String>()),
                },
                Err(e) => format!("build failed: {}", format!("{e:?}").chars().take(70).collect::<String>()),
            };
            println!("arena {mib:>2} MiB, scratch {scratch_kib:>6} KiB: {ok}");
            if ok == "ok" { break; }
        }
    }
}
