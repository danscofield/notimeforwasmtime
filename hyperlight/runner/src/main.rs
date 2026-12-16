//! Runs one invocation of a lifted Shopify Function inside a Hyperlight micro VM.
//!
//!   hl-runner <guest.elf> <input.msgpack> <output.msgpack> <logs.txt>
//!
//! Same command line and status line as harness/harness and the wasmtime baseline:
//!   trap=0 ok | trap=<class> <message> | error=<name>
//! Sizes (scratch, transfer buffers) come from <guest.elf>.cfg, written by
//! build_function.sh. Timings go to stderr: create_us and call_us.
//!
//! macOS: the binary needs the com.apple.security.hypervisor entitlement
//! (sign-and-run.sh does that when started through cargo run).
use std::collections::HashMap;
use std::time::Instant;

use hyperlight_host::SandboxBuilder;

/// The result header the guest returns, then status text, output and logs.
const HEADER_LEN: usize = 20;

fn read_cfg(path: &str) -> HashMap<String, u64> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| {
        eprintln!("{path}: {e} (run build_function.sh)");
        std::process::exit(2);
    });
    text.lines()
        .filter(|l| !l.starts_with('#') && l.contains('='))
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            Some((k.trim().to_string(), v.trim().parse().ok()?))
        })
        .collect()
}

fn u32_at(b: &[u8], off: usize) -> usize {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap()) as usize
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 5 {
        eprintln!("usage: {} <guest.elf> <input> <output> <logs>", args[0]);
        std::process::exit(2);
    }
    let cfg = read_cfg(&format!("{}.cfg", args[1]));
    let get = |k: &str| *cfg.get(k).unwrap_or_else(|| panic!("{k} missing from the .cfg file"));
    let input = std::fs::read(&args[2]).unwrap_or_else(|e| {
        eprintln!("{}: {e}", args[2]);
        std::process::exit(2);
    });

    let started = Instant::now();
    let built = SandboxBuilder::from_file(&args[1])
        .scratch_size(get("scratch_bytes") as usize)
        .host_to_guest_buffer_size(get("io_buffer_bytes") as usize)
        .host_to_guest_pool_pages(get("io_pool_pages") as usize)
        .guest_to_host_buffer_size(get("io_buffer_bytes") as usize)
        .guest_to_host_pool_pages(get("io_pool_pages") as usize)
        .build();
    let mut sandbox = match built {
        Ok(s) => s,
        Err(e) => {
            println!("error=sandbox_create {}", short(&e));
            std::process::exit(3);
        }
    };
    let create_us = started.elapsed().as_micros();

    let started = Instant::now();
    let result: hyperlight_host::Result<Vec<u8>> = sandbox.call("Run", input);
    let call_us = started.elapsed().as_micros();
    eprintln!("create_us={create_us} call_us={call_us}");

    let ret = match result {
        Ok(r) => r,
        Err(e) => {
            println!("error=guest_call {}", short(&e));
            std::process::exit(3);
        }
    };

    // The guest is untrusted: check every length before using it.
    if ret.len() < HEADER_LEN {
        println!("error=bad_result header too short ({} bytes)", ret.len());
        std::process::exit(3);
    }
    let trap = i32::from_le_bytes(ret[0..4].try_into().unwrap());
    let error = i32::from_le_bytes(ret[4..8].try_into().unwrap());
    let (status_len, out_len, logs_len) = (u32_at(&ret, 8), u32_at(&ret, 12), u32_at(&ret, 16));
    let total = HEADER_LEN
        .checked_add(status_len)
        .and_then(|n| n.checked_add(out_len))
        .and_then(|n| n.checked_add(logs_len));
    if total != Some(ret.len()) {
        println!("error=bad_result lengths do not match the {} bytes returned", ret.len());
        std::process::exit(3);
    }
    let status = String::from_utf8_lossy(&ret[HEADER_LEN..HEADER_LEN + status_len]).into_owned();
    let out_start = HEADER_LEN + status_len;
    let output = &ret[out_start..out_start + out_len];
    let logs = &ret[out_start + out_len..];

    if error != 0 {
        println!("error={status}");
        std::process::exit(3);
    }
    std::fs::write(&args[3], output).expect("write output");
    std::fs::write(&args[4], logs).expect("write logs");
    if trap != 0 {
        let (class, msg) = status.split_once('\n').unwrap_or((status.as_str(), ""));
        println!("trap={class} {msg}");
    } else {
        println!("trap=0 ok");
    }
}

fn short(e: &impl std::fmt::Debug) -> String {
    format!("{e:?}").chars().take(160).collect::<String>().replace('\n', " ")
}
