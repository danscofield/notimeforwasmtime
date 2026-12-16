//! Usage: admit <provider.wasm> <module.wasm>...
//!
//! Checks each module against the admission rules, using the provider module as
//! the trusted reference for the allowed imports. Prints ACCEPT or REJECT with
//! every reason. Exit code 1 if any module is rejected, 2 on usage or I/O error.

use admit::{admit, Limits, Provider};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: admit <provider.wasm> <module.wasm>...");
        std::process::exit(2);
    }
    let provider_bytes = std::fs::read(&args[0]).unwrap_or_else(|e| {
        eprintln!("{}: {e}", args[0]);
        std::process::exit(2);
    });
    let provider = Provider::from_wasm(&provider_bytes).unwrap_or_else(|e| {
        eprintln!("provider: {e}");
        std::process::exit(2);
    });
    let limits = Limits::default();

    let mut any_rejected = false;
    for path in &args[1..] {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("{path}: {e}");
                std::process::exit(2);
            }
        };
        match admit(&bytes, &provider, &limits) {
            Ok(()) => println!("ACCEPT {path}"),
            Err(violations) => {
                any_rejected = true;
                println!("REJECT {path}");
                for v in violations {
                    println!("  - {v}");
                }
            }
        }
    }
    std::process::exit(if any_rejected { 1 } else { 0 });
}
