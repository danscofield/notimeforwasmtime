# wasmnowasmtime

Runs Shopify Functions inside a [Hyperlight](https://github.com/hyperlight-dev/hyperlight)
micro-VM instead of wasmtime, with a fresh, host-enforced reset for every invocation, at
wasmtime-warm latency or better.

The Function's wasm and the Shopify Function provider are lifted ahead of time to C with
`wasm2c`, compiled into one Hyperlight guest image with a small freestanding runtime, and run
behind a hypervisor boundary. A patched Hyperlight host resets the VM between invocations from
the host side only: it copies back the guest's writable memory from a host-held image, uses stage-2
write protection to know which pages changed, and resets the vCPU in place. No guest code takes
part in the reset.

Status: a working prototype on macOS (HVF), Apple silicon. Not production code.

## Results

Median microseconds per isolated invocation (reset included), Apple M5, one process, same inputs.
Every result is compared with wasmtime's before it is timed. Source: `bench/src/bin/minimal.rs`,
raw output in `bench/results/minimal-results.md`.

| case | wasmtime warm | upstream Hyperlight restore | **this project** |
|---|---:|---:|---:|
| echo-small (14 B) | 30 | 106 | **19** |
| cart-2 (176 B) | 27 | 101 | **17** |
| cart-100 (8.3 KB) | 29 | 109 | **21** |
| log | 24 | 98 | **16** |
| panic | 44 | 105 | **18** |
| echo-64k (64 KB) | 45 | 183 | **77** |

Five of the six cases meet the target of equal to or better than wasmtime warm. The 64 KB case
does not yet: the input and output are copied through about eight buffers, and each one has to be
reset. See [`docs/design.md`](docs/design.md), section 8.

Isolation is checked by tests that each have a negative control. Stateful functions that trap if
they see a previous call's memory or table stay clean over 300 restored calls each. A byte-for-byte
comparison of all guest-writable memory against the golden image passes after 1,600 restores. With
either half of the reset disabled, the comparison fails.

Unmodified Hyperlight 0.20 on HVF leaks FP/SIMD registers (FPCR, Q0 to Q31) across snapshot
restores. This was found during the work, and the fork fixes it
(`vendor/patches/hyperlight-host/0001-*`).

## Documentation

| document | contents |
|---|---|
| [`docs/design.md`](docs/design.md) | the design: architecture, the host-side reset, the isolation argument, performance, open work |
| [`.kiro/specs/wasmnowasmtime/`](.kiro/specs/wasmnowasmtime/) | requirements, spec design and task list, with the status of each task |
| [`docs/benchmarks.md`](docs/benchmarks.md) | every benchmark, its method and its raw results |
| [`docs/hyperlight-macos.md`](docs/hyperlight-macos.md) | getting Hyperlight running on macOS, and what was measured about it |
| [`docs/notes.md`](docs/notes.md) | the lab notebook: every experiment in order, including the ones that did not work |

## Layout

```
admit/                 admission validator for function modules (Rust, wasmparser)
baseline/              wasmtime CLI that mirrors the API repo's run_example()
harness/               native lifted harness (no VM), and run_tests.py for the 31 integration cases
rt/                    freestanding runtime for the lifted code (C), and its behaviour tests (rt/tests)
hyperlight/
  function-guest/      the Hyperlight guest image: lifted provider + function + rt
  runner/              command-line host runner (upstream Hyperlight, fresh sandbox per call)
  build_function.sh    builds a guest image for one Function
  build_tests.sh       builds guest images for the rt/tests guests
bench/                 in-process benchmarks and isolation checks (uses the fork)
  inputs/              msgpack inputs
  results/             saved benchmark output
experiments/
  hello/               the cargo-hyperlight template, fixed to run on macOS
  probe/               small guest and host programs that measure Hyperlight itself
vendor/
  hyperlight-host/     hyperlight-host 0.20.0 from crates.io with the fork's changes applied
  patches/             the fork's changes as patches against 0.20.0
  bindgen/             bindgen 0.73.2 with its syn requirement pinned to 2.x (build workaround)
docs/                  design and reports
out/                   all build output (not committed)
```

## Requirements

- macOS on Apple silicon (Hyperlight's HVF backend). Linux and x86_64 are not supported by the
  fork yet.
- Homebrew: `brew install wabt wasm-tools llvm`. The guest build needs LLVM on the path:
  `export PATH=/opt/homebrew/opt/llvm/bin:$PATH LIBCLANG_PATH=/opt/homebrew/opt/llvm/lib`.
- Rust: stable for the host crates, and `rustup toolchain install 1.94.1` for the guest (newer
  toolchains do not know the `aarch64-hyperlight-none` target). `cargo install --locked
  cargo-hyperlight --version 0.1.16`.
- Python 3 with `msgpack` for the test drivers: `python3 -m venv .venv && .venv/bin/pip install
  msgpack`.
- The [Shopify Function wasm API](https://github.com/Shopify/shopify-function-wasm-api) checked out
  next to this repo, as `../shopify-function-wasm-api`, and built:

  ```sh
  cd ../shopify-function-wasm-api
  cargo build --release --target wasm32-unknown-unknown -p shopify_function_provider
  cargo build --release --target wasm32-unknown-unknown -p shopify_function_wasm_api --examples
  cargo build --release -p shopify_function_trampoline
  ```

Host binaries that create VMs need the `com.apple.security.hypervisor` entitlement. The cargo
crates here sign themselves through a cargo runner (`sign-and-run.sh`), so `cargo run` works.
Without it, sandbox creation fails with `HvfError(0xfae94007)`.

## Quick start

```sh
# 1. Lift the examples and check them against wasmtime, natively (no VM)
harness/build.sh
(cd baseline && cargo build --release)
.venv/bin/python harness/run_tests.py both            # 31 cases, lifted vs wasmtime

# 2. Freestanding runtime and its behaviour tests
rt/build.sh && LIFTED_DIR=out/fs .venv/bin/python harness/run_tests.py both
rt/tests/build_guests.sh && .venv/bin/python rt/tests/run_rt_tests.py

# 3. In the micro-VM (upstream Hyperlight, fresh sandbox per call)
(cd hyperlight/runner && ./build.sh)
for f in echo cart-checkout-validation-wasm-api log log-len log-past-capacity panic; do
  hyperlight/build_function.sh $f
done
.venv/bin/python harness/run_tests.py hl-both         # 31 cases, VM vs wasmtime
hyperlight/build_tests.sh && RT_BACKEND=hl .venv/bin/python rt/tests/run_rt_tests.py

# 4. Host-isolated calls at wasmtime speed (the fork): images with a 12 MiB scratch
for f in echo cart-checkout-validation-wasm-api log panic; do
  HL_OUT=$PWD/out/hl-small HL_SCRATCH_MIB=12 hyperlight/build_function.sh $f
done
for f in leak-probe table-leak; do
  HL_OUT=$PWD/out/hl-small HL_SCRATCH_MIB=12 HL_LIFTED_DIR=$PWD/out/tests/$f hyperlight/build_function.sh $f
done
cd bench
cargo run --release --bin minimal    # isolation checks, then the results table above
cargo run --release --bin verify     # byte-exact restore invariant
HL_FORK_TEST_NO_HOST_DIRTY=1 cargo run --release --bin verify   # negative control: must fail
```

Other benchmarks and probes, and the images each one needs, are listed in
[`docs/benchmarks.md`](docs/benchmarks.md).

## What is not done

- Fuel metering for the lifted code (wasmtime ran with fuel on in every comparison).
- A reproducible build pipeline with admission wired in.
- A reusable host runner on the fork path, with input and output limits, msgpack validation and a
  wall-clock timeout. Today the fork path exists only in the benchmark programs.
- Differential fuzzing against wasmtime.
- Linux/KVM, x86_64, and more than one sandbox per process.

The task list in [`.kiro/specs/wasmnowasmtime/tasks.md`](.kiro/specs/wasmnowasmtime/tasks.md)
has the full status.

## Licenses

`vendor/hyperlight-host` is Hyperlight's `hyperlight-host` crate (Apache-2.0, declared in its
`Cargo.toml`; the published crate ships no license file) with local changes, each marked `FORK`
in the source and listed in `vendor/patches/`. `vendor/bindgen` is bindgen (BSD-3-Clause, see its
`LICENSE`). This repository has no license of its own yet.
