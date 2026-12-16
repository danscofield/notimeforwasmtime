use std::{env, fs, path::PathBuf};

fn main() {
    cc::Build::new().file("src/c_add.c").compile("c_add");
    println!("cargo:rerun-if-changed=src/c_add.c");

    // Size of the static arena in the guest image's .bss, for the base-memory experiment.
    println!("cargo:rerun-if-env-changed=ARENA_MIB");
    let mib: usize = env::var("ARENA_MIB").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::write(out.join("arena.rs"), format!("pub const ARENA_BYTES: usize = {};\n", mib * 1024 * 1024)).unwrap();
}
