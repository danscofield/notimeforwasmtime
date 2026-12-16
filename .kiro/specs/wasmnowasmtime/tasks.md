# Implementation plan: wasmnowasmtime

Paths are relative to the repository root. Build outputs go to `out/`. The
experiments behind each task are written up in `docs/notes.md`; benchmark
methods and raw results in `docs/benchmarks.md` and `bench/results/`.

- [x] 1. Feasibility check: lift and compile the examples
  - Lifted `echo`, `cart-checkout-validation-wasm-api`, `panic` and the
    provider with `wasm2c`, and compiled them with clang (artifacts kept in
    `out/feasibility/`).
  - Audited imports, exports and required wasm features.
  - Lifted `echo` after trampolining it, to confirm option B works.
  - _Requirements: 1, 2_

- [x] 2. Baseline measurements with wasmtime
  - [x] 2.1 `baseline/` is a Rust CLI (wasmtime 38.0.4, same version as the
    API repo) that mirrors `run_example()` and has the same command line as the
    lifted harness. `harness/run_tests.py [lifted|wasmtime|both]` runs the 31
    cases on either backend, or on both and compares them.
  - [x] 2.2 `harness/baseline_table.py` records merged-module size, fuel and
    guest time per example.
  - Result: output bytes, log bytes and trap class are identical between the
    lifted build and wasmtime on all 31 cases.
  - The baseline's fuel matches the API repo's harness exactly. Several of the
    repo's own fuel targets fail on this toolchain (rustc 1.100.1), so fuel is
    informational, not asserted. Fuel depends on input key order, so inputs
    are serialized with sorted keys, as `serde_json::json!` does.
  - _Requirements: 3.1, 7.1, 7.3_

- [x] 3. Native harness for the lifted build (no VM)
  - [x] 3.1 `harness/build.sh` lifts the trampolined modules
    (`shopify_function_trampoline`, then `wasm2c -n guest`) and the provider
    (`wasm2c -n shopify_function_v2`), and links one native program per
    example into `out/lifted/`.
  - [x] 3.2 Import wiring needs no glue: the provider's module name makes its
    symbols match the guest's imports. Types are checked by admission (task 4).
  - [x] 3.3 `echo` cases round-trip.
  - [x] 3.4 `log`, `log-len`, `log-past-capacity` and `panic` give the expected
    logs; `panic` traps and still returns its logs.
  - [x] 3.5 `cart-checkout-validation-wasm-api` runs on the 2-line and 100-line
    inputs, identical to wasmtime (task 2).
  - _Requirements: 3.1, 3.2, 3.3, 3.4_

- [x] 4. Admission validator
  - [x] 4.1 `admit/`: feature allowlist, import rules against the provider's
    real exports with matching types, export rules, memory and table rules,
    limits.
  - [x] 4.2 24 unit tests, one or more per rejection reason, mutation-checked.
  - [x] 4.3 Feature audit on the trampolined examples; all six accepted, the
    untrampolined examples and the provider rejected (4 tests in
    `admit/tests/fixtures.rs`).
  - Open: the limits are placeholders, and the allowlist depends on the
    trampoline's current output.
  - _Requirements: 1.1 to 1.6_

- [x] 5. Guest runtime (freestanding code)
  - [x] 5.1 Arena with bounds-checked `memory.grow` (`rt/wasm-rt-fs.c`).
  - [x] 5.2 Own assembly `setjmp`/`longjmp` for aarch64 and x86_64
    (`rt/setjmp-asm.c`).
  - [x] 5.3 Call-depth limit and stack-overflow trap, sized with
    `rt/stack_budget.sh` (real examples need about 18 frames).
  - [x] 5.4 Freestanding libc pieces (`rt/fs-libc.c`, `rt/include/`).
  - [x] 5.5 `rt/check_freestanding.sh`: no unresolved symbols for
    `aarch64-unknown-none-elf`, and for `x86_64-unknown-none-elf` with
    `-msse4.1`.
  - Tests: the 31 cases identical to wasmtime on the freestanding build
    (`rt/build.sh`, `LIFTED_DIR=out/fs run_tests.py both`), on aarch64 and on
    x86_64 under Rosetta. 30 behavior guests (`rt/tests/`), mutation-checked.
  - _Requirements: 2.2, 6.2, 6.3_

- [ ] 6. Fuel instrumentation
  - [ ] 6.1 Choose the insertion point (wasm-level rewrite or C post-process).
  - [ ] 6.2 Implement a per-basic-block counter and the fuel-exhausted trap.
  - [ ] 6.3 Report the ratio to wasmtime's counts for each example (information
    only) and record new regression targets for the lifted build.
  - [ ] 6.4 Test: a loop that exhausts fuel stops with the right status, and
    the same run twice consumes the same fuel.
  - [ ] 6.5 Choose the budget so no example exhausts it.
  - [ ] 6.6 Re-run `bench minimal` with fuel on, against Requirement 8.
  - _Requirements: 6.1, 6.4, 6.5, 6.6, 8.1_

- [ ] 7. Reproducible build pipeline
  - [ ] 7.1 Script: `.wasm` to admission to lift to compile to artifact with
    metadata (toolchain versions, source hash).
  - [ ] 7.2 Check determinism by building twice and comparing bytes.
  - [ ] 7.3 Fail with no artifact on any error.
  - _Requirements: 2.1, 2.3, 2.4, 2.5_

- [x] 8. Hyperlight guest port
  - [x] 8.1 Hyperlight running on macOS/HVF (hyperlight 0.20.0,
    cargo-hyperlight 0.1.16, guest Rust 1.94.1, LLVM 23), measured with
    `experiments/probe`. Workarounds: host features `["hvf"]` only,
    `vendor/bindgen` for the syn 3 break, the hypervisor entitlement.
    Details: `docs/hyperlight-macos.md`.
  - [x] 8.2 Guest image from the lifted code: `hyperlight/function-guest` via
    `hyperlight/build_function.sh <name>`, parameterized (memory cap, call
    depth, transfer sizes, scratch), with a sidecar `guest.elf.cfg`.
  - [x] 8.3 `Run(input) -> result` calls `rt_run`; the host runner
    (`hyperlight/runner`) checks every length before use.
  - [x] 8.4 All 31 cases identical to wasmtime in the VM
    (`run_tests.py hl-both`); 29 of the 33 behavior runs in the VM
    (`hyperlight/build_tests.sh`, `RT_BACKEND=hl run_rt_tests.py`); cap
    enforcement checked.
  - _Requirements: 4.1, 5.1, 6.7_

- [ ] 9. Host runner
  - [x] 9.1 Create sandbox, load image, capture the clean state. Done on the
    fork path in `bench/src/bin/minimal.rs` (`prepare`): `Init`, prefault,
    golden capture, warm-up, protection.
  - [x] 9.2 (partly) Per invocation: restore, call. Done in the benchmark
    programs; the input limit check is not.
  - [ ] 9.3 After return: copy out output and logs, validate offsets and
    lengths (done), validate msgpack, apply size limits.
  - [ ] 9.4 Wall-clock timeout.
  - [ ] 9.5 Tests for each error row in the design's error table.
  - [ ] 9.6 Move the fork path out of the benchmarks into a reusable runner
    (library and CLI), so `run_tests.py hl` can use it.
  - _Requirements: 4.2 to 4.6, 5.4_

- [ ] 10. Isolation and limits tests
  - [x] 10.1 Back-to-back invocations: no data from the first appears in the
    second. `leak-probe` and `table-leak` in `bench minimal`, byte-exact
    `bench verify`, registers in `experiments/probe` `golden`, each with a
    negative control (task 14.7).
  - [ ] 10.2 Test oversize input, oversize output, bad offsets and malformed
    msgpack.
  - [ ] 10.3 Test fuel exhaustion (stack overflow and `memory.grow` failure are
    covered by `rt/tests`).
  - _Requirements: 4, 5, 6_

- [ ] 11. Differential fuzzing
  - [ ] 11.1 Generate random and malformed msgpack inputs.
  - [ ] 11.2 Compare output, logs and trap class between wasmtime and the
    lifted build.
  - [ ] 11.3 Fix or document each divergence.
  - _Requirements: 3.1 to 3.3_

- [ ] 12. Final measurements and report
  - [x] 12.1 (partly) Latency for cold, restored, reused and host-isolated
    invocations, 6 cases, on macOS/HVF, gated on matching wasmtime
    (`bench/`, `docs/benchmarks.md`). Still to do: artifact sizes (guest ELF
    is 590 to 815 KB), Linux/KVM, concurrency, memory per sandbox, and a re-run
    with fuel (task 6).
  - [x] 12.2 (partly) Compared with wasmtime cold and warm in the same process.
    Not compared with hyperlight-wasm.
  - [ ] 12.3 Write up findings and a recommendation. The design and results so
    far are in `docs/design.md` and `README.md`.
  - _Requirements: 7.1, 7.2, 7.3_

- [x] 13. Reduce the per-call cost within upstream Hyperlight
  - [x] 13.1 Profiled a reused call: 41 of 50 us was clearing the two new
    memories (`bench/src/bin/profile.rs`).
  - [x] 13.2 Pre-initialized state: `Init` instantiates once (`rt_prepare`),
    the host snapshots, each call restores and runs `RunPrepared`
    (`rt_run_prepared`). 2.1 to 2.3x faster at 12 MiB scratch
    (`bench/src/bin/prepared.rs`). Isolation then rests on restoring before
    every call; tested with `leak-probe`.
  - [x] 13.3 Scratch sweep: upstream restore costs about 6.7 us per MiB of
    scratch; 3 MiB with 64 KiB buffers gives 54 us per call
    (`bench/src/bin/scratch_sweep.rs`).
  - [x] 13.4 Guest-side dirty-page reset (`RunWarm`, `HL_WARM=1`,
    `rt/patch_dirty.py`): 6 to 11 us per call; found and fixed a table-reset
    gap; negative control. Rejected as an isolation mechanism because it
    depends on guest code (Requirement 5.6). Kept as a prototype.
  - [x] 13.5 Code protection: Hyperlight maps the image copy-on-write, so the
    guest could patch its own code. `Init` remaps code and read-only data
    read-only (`protect_image`); tested with a control.
  - [x] 13.6 Host-only floor with upstream Hyperlight: about 26 us before any
    function code (restore zeroes all scratch; 0.67 us per page written after a
    restore), so beating wasmtime needed Hyperlight changes
    (`experiments/probe` `floor`, `faults`).
  - [x] 13.7 Byte-based stack limit: tried and reverted (clang turned the test
    recursion into a loop). The call-depth counter stays; the test drivers time
    out after 60 s.
  - _Requirements: 5.1, 8_

- [x] 14. Hyperlight fork: host-enforced reset at wasmtime speed
  (`vendor/hyperlight-host`, patches in `vendor/patches/hyperlight-host/`)
  - [x] 14.1 In-place vCPU reset (`HL_FORK_VCPU_RESET=inplace`): every
    register HVF exposes, captured at vCPU creation; about 2 us instead of 12 us.
  - [x] 14.2 Found and fixed an upstream leak: FP/SIMD state (FPCR, Q
    registers) survived restores on aarch64 HVF (patch 0001;
    `experiments/probe` `regleak`).
  - [x] 14.3 Golden image: host copy of scratch and registers, restored by
    `memcpy`, ring rebuild and a new transport generation; bound to the sandbox
    epoch.
  - [x] 14.4 Stage-2 write protection (`hv_vm_protect`, 16 KiB pages): restore
    copies back only hot and faulted pages. Handles HVF reporting protection
    faults as translation faults.
  - [x] 14.5 Host-write tracking (`fork_host_dirty`) instead of copying the
    whole transport area; the hot set learned from guest faults only.
  - [x] 14.6 Automatic promotion of faulted pages into the hot set.
  - [x] 14.7 Isolation proof with negative controls: `bench minimal`
    (`leak-probe`, `table-leak`), `bench verify` (byte-exact restore over 1,600
    restores; `HL_FORK_TEST_NO_HOST_DIRTY` and `HL_FORK_TEST_SKIP_FAULTED` with
    autopromotion off both break it), `experiments/probe` `golden`.
  - [x] 14.8 Prefaulting before capture: `Prefault` (heap, stack) and
    `PrefaultMemories` (`rt_prefault_memories`, growth room above each memory),
    so the guest takes no page faults after a restore. About 6 us per call saved.
  - [x] 14.9 Measured against Requirement 8 (`bench minimal`): 16 to 21 us
    against wasmtime warm's 24 to 44 us for five cases; echo-64k 77 against
    45 us. Attribution tools: `bench/src/bin/attrib.rs`, `phases.rs`,
    `tlbcost.rs`.
  - Tried and dropped: compare-and-copy restore (slower), skipping the TLB flush
    (unsafe).
  - _Requirements: 5.1, 5.2, 5.6, 5.7, 5.8, 8.1 to 8.6_

- [ ] 15. Meet Requirement 8 for large inputs
  - [ ] 15.1 Cut copies of the input and output in the guest (the 64 KB case
    writes about eight buffers per call), for example by letting the provider
    read the input from the transport buffer.
  - [ ] 15.2 Re-measure echo-64k against wasmtime warm.
  - _Requirements: 8.1, 8.6_
