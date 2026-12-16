# Lab notebook: lifting Shopify Function wasm into a Hyperlight micro-VM

This is the chronological record of the experiments, kept as written at the time, including
measurements that later work superseded and mistakes that were corrected. For the current
design and results read `docs/design.md` and `README.md` first. Paths are relative to the
repository root (the directory layout was reorganized afterwards; the paths here are updated to
the current layout).

## Goal

Run Shopify Function wasm inside a Hyperlight-style micro VM without wasmtime
in the guest. The plan is to lift the `.wasm` to another IR (C via `wasm2c`,
or LLVM IR), compile it with existing back ends, and link it with the provider
and a thin runtime.

The first section below is the first step: confirm the modules lift and compile.

## Design decisions so far

- **Provider runs inside the VM.** The 19 `shopify_function_v2` imports are
  calls between the guest wasm and the provider, both inside the VM. Only
  these cross the VM boundary:
  - in: the msgpack input (and the program, loaded once and snapshotted)
  - out: the msgpack output, the logs and a trap status
- **Input is fully known before `_start`.** There is no streaming or host
  callback in the contract, so the host can write the input once, in place.
- **Host treats all output as hostile.** It caps sizes, reads only after the
  call returns, copies out, and validates the msgpack and the `finalize`
  offsets and lengths.
- **Keep the `.wasm` as the source of truth.** A wasmtime `.cwasm`/`.aot` is
  derived machine code and is not worth lifting.

## What was done

1. Installed `wabt` (`wasm2c` 1.0.42) and `wasm-tools` 1.264.0 with Homebrew.
2. Built the provider and examples from `../shopify-function-wasm-api`:
   `cargo build --release --target wasm32-unknown-unknown`
   (`-p shopify_function_provider`, and `-p shopify_function_wasm_api --examples`).
3. Copied `echo`, `cart-checkout-validation-wasm-api`, `panic` and
   `shopify_function_provider` into `out/feasibility/wasm/`.
4. Lifted each to C with `wasm2c out/feasibility/wasm/<m>.wasm -n <name> -o out/feasibility/c/<name>.c` (output in `out/feasibility/c/`).
5. Compiled each with
   `clang -O2 -c -DWASM_RT_USE_MMAP=0 -DWASM_RT_MEMCHECK_BOUNDS_CHECK=1 -I/opt/homebrew/include`
   (output in `out/feasibility/obj/`). This uses explicit bounds checks, because a no-OS guest
   has no `mmap` or signals.

## Findings

### Module shape

- Every example imports only from `shopify_function_v2`. Each has one memory
  and one table, and exports `memory`, `main` and `_start`.
- The provider has no imports. It exports `initialize`, `finalize`,
  `_shopify_function_*` (the API) and `_shopify_function_alloc`.

### Wasm features required (checked with `wasm-tools validate --features`)

| Module | Needs |
|---|---|
| `echo` | sign-extension, saturating-float-to-int, bulk-memory, reference-types |
| `cart-checkout-validation-wasm-api` | sign-extension, bulk-memory, reference-types |
| `panic` | sign-extension, bulk-memory, reference-types |
| provider | sign-extension, bulk-memory, reference-types |

Not needed by any module: multi-value, mutable-global, SIMD, threads,
multi-memory, GC, exceptions, tail calls, memory64. An admission validator can
reject all of these.

### Lifting and compile sizes (arm64, `-O2`, not stripped or linked)

| Module | `.wasm` | Native `__TEXT` |
|---|---|---|
| `echo` | 57.6 KB | 102 KB |
| `cart-checkout-validation-wasm-api` | 45.4 KB | 82 KB |
| `panic` | 26.1 KB | 54 KB |
| provider | 76.1 KB | 152 KB |

These are a rough baseline. `-Os`, LTO and stripping were not tried.

## Native harness results (task 3)

`harness/build.sh` builds one native executable per example, linking the lifted
provider (`wasm2c -n shopify_function_v2`) with the lifted trampolined guest
(`wasm2c -n guest`) and wasm-rt. `.venv/bin/python harness/run_tests.py` runs
31 cases taken from `integration_tests/tests/integration_test.rs`. All pass.

- Lifting the provider under the name `shopify_function_v2` makes its generated
  function names match the guest's imports exactly, so no glue code is needed.
- `echo` round-trips bool, null, i32 extremes, f64 extremes, strings (including
  65535 bytes), objects and arrays.
- `log`, `log-past-capacity` and `panic` produce the exact log strings the Rust
  tests expect. `panic` traps with code 5 (unreachable) and still returns its
  logs.
- `cart-checkout-validation-wasm-api` runs. It returns `{'errors': []}` for the
  2-line cart and one error for the 100-line cart. Not compared with wasmtime.
- Provider imports in the trampolined guest differ from the 19 in the `.wat`.
  `_shopify_function_output_new_utf8_str`, `_intern_utf8_str` and
  `_log_new_utf8_str` take a single length and return an allocation (the
  guest then copies into provider memory). That is the trampoline's two-phase
  protocol. Nothing to do about it. It is what the lifted code calls.
- `wasm_rt_impl_try()` needs the wasm-rt exceptions runtime. The harness uses
  `WASM_RT_SETJMP(g_wasm_rt_jmp_buf)` directly, which is enough because
  `wasm_rt_trap` jumps there.
- wasm-rt has a call-depth counter (`WASM_RT_MAX_CALL_STACK_DEPTH`, default
  500). I have not tested stack overflow yet.

Not verified at the time of task 3 (see the baseline section for the wasmtime comparison): no fuel (task 6), no timing, and
no freestanding build. The harness uses libc, `setjmp` and `calloc`.

## Wasmtime baseline and differential results (task 2)

`baseline/` is a Rust CLI (wasmtime 38.0.4, the repo's version, `consume_fuel`
on) that follows `run_example()` and prints
`trap=<class> <msg> fuel=<n> time_us=<n>`. `harness/run_tests.py both` runs each
of the 31 cases on the lifted build and on wasmtime.

- **Differential:** trap class, output bytes and log bytes are identical on all
  31 cases, including both cart inputs and `panic` (`unreachable` on both).
- **Baseline fidelity:** the baseline's fuel equals the repo's own harness
  exactly: cart 2 lines 9756, cart 100 lines 9243, log 453, log-len 1 = 779,
  log-past-capacity 995.
- **Repo tests fail here:** `test_benchmark_with_input_early_exit`, `test_log`,
  `test_log_len` and `test_log_past_capacity` fail in the repo's own
  `cargo test -p integration_tests` on this machine (rustc 1.100.1), because
  the fuel targets were set with another toolchain. Not caused by this work.
  Fuel is reported but not asserted in `run_tests.py`.
- **Input key order matters:** the Rust tests build inputs with
  `serde_json::json!`, which sorts object keys. My first Python encoder kept
  insertion order and got 8477 fuel for the cart instead of 9756, because the
  provider's lookups cost depends on key order. The driver now sorts keys.
  Any fuel comparison must serialize inputs identically.

Baseline table (`harness/baseline_table.py`, median of 21 single-process runs,
time is guest instantiate + `_start` only, module compile excluded):

| Case | merged.wasm | Input | Fuel | Median us |
|---|---|---|---|---|
| echo | 56,126 B | 14 B | 12,731 | 44 |
| cart, 2 lines | 44,200 B | 176 B | 9,756 | 32 |
| cart, 100 lines | 44,200 B | 8,301 B | 9,243 | 40 |
| log | 25,339 B | 0 | 453 | 21 |
| log-len 5000 | 26,907 B | 3 B | 17,405 | 33 |
| log-past-capacity | 25,874 B | 0 | 995 | 27 |
| panic | 25,411 B | 0 | 2,510 | 61 |

`provider.wasm` is 76,052 B. The times are one-shot process timings, not
steady state, and are mostly instantiation. Do not compare them with the lifted
build until both are measured in-process (task 12).

## Admission validator results (task 4)

`admit/` is a Rust crate on `wasmparser` 0.239 (library, CLI
`admit <provider.wasm> <module.wasm>...`). Build and test with
`cd admit && cargo test` (24 unit tests, 4 tests on the real modules; the
latter need `harness/build.sh` and the repo's wasm build first).

- **Feature audit on the trampolined modules** (`wasm-tools validate`, one
  feature removed at a time): all six need sign-extension, bulk-memory and
  multi-memory. `echo` and `log-len` also need saturating-float-to-int. None
  needs reference-types, multi-value or mutable-global as a separate feature.
- **reference-types:** the untrampolined `echo.wasm` fails without it (func 24
  fails to validate) but the trampolined one does not. The trampoline's walrus
  re-encoding changes that function. So the allowlist is tied to the
  trampoline's output. A different toolchain or a trampoline change needs a
  re-audit.
- **Real modules:** all six trampolined examples are accepted. The untrampolined
  examples are rejected (their imports are not what the provider exports, and
  `echo` also fails validation). The provider as a function module is rejected
  (it exports many disallowed names).
- **Reference from the real provider:** allowed imports and their types come
  from `provider.wasm`'s exports, so the check cannot drift from the provider.
- **Tests checked for teeth:** with all features allowed, the proposal and
  memory-kind tests fail. With the import type comparison removed, the type
  test fails.
- **Limits are placeholders:** 2 MiB module, 256 pages initial and declared
  maximum memory, 10,000 functions and table elements. A module without a
  declared memory maximum is accepted (the examples have none).
- Not checked: wasm `start` sections, data segment sizes.

## Freestanding runtime results (task 5)

Code in `rt/`: `wasm-rt-fs.c` (memory, tables, traps), `setjmp-asm.c`,
`fs-libc.c`, `run.c` (`rt_run`, the guest entry point), `include/` (shim
headers), `rt.h`. Build with `rt/build.sh` (outputs `out/fs/`). Behavior
tests: `rt/tests/build_guests.sh` then `.venv/bin/python rt/tests/run_rt_tests.py`.
Real cases: `LIFTED_DIR=out/fs .venv/bin/python harness/run_tests.py both`.

- **Results:** the 31 cases from the Rust tests are identical to wasmtime on the
  freestanding build, on aarch64 (native) and x86_64 (Rosetta:
  `ARCH_FLAGS="-arch x86_64 -msse4.1" OUT=$PWD/out/fs-x86_64 rt/build.sh`).
  30 purpose-built guests pass on both architectures.
- **No libc:** the code compiles with `-ffreestanding -nostdlibinc`.
  `rt/check_freestanding.sh` finds no unresolved symbols for
  `aarch64-unknown-none-elf`, and for `x86_64-unknown-none-elf` with `-msse4.1`.
  Without SSE4.1 `echo` references libm `trunc`.
- **The libc surface** of the lifted code is `memcpy`, `memmove`, `memset`,
  `memcmp`, `bzero` and `assert`; the generated code needs no libm on aarch64.
  A shim header set lets the original `wasm-rt.h` compile unmodified.
- **setjmp:** `__builtin_setjmp`/`__builtin_longjmp` are not supported by clang
  on aarch64, so the runtime has its own assembly versions. They are the only
  architecture-specific code, and the x86_64 one has been executed (Rosetta)
  with traps unwinding across frames.
- **Memory:** a fixed arena, each memory reserving its cap up front. Cleared on
  allocation and growth (checked with an arena prefilled with 0xAA). Growth past
  the cap returns -1. Arena exhaustion and an oversize initial memory are clean
  runtime errors, not aborts.
- **Call depth:** the counter limits wasm frames, not bytes. Real examples pass
  with a limit of 18 and fail at 16. The largest native frame in the lifted code
  is 480 B (aarch64) and 440 B (x86_64). A guest with 704 B frames showed that
  a 500-frame limit overflows a 256 KB stack, while a 100-frame limit traps
  cleanly down to 96 KB. `rt/stack_budget.sh` derives a safe limit from the
  stack size.
- **A mistake I made and corrected:** I first ran a trivial recursion under a
  shrinking `ulimit -s` and concluded a 32 KB stack was too small for 500
  frames. Even a guest that does not recurse crashed at 32 KB, because the hosted
  test process itself needs more. That experiment measured the test process, not
  the depth limit, and I discarded the conclusion. The large-frame guest is the
  valid measurement.
- **Test modules need an explicit memory index:** a module that imports the
  provider memory has it as memory 0, so unqualified loads and `memory.grow`
  address the provider's memory, not the guest's own. My first test guests did
  this and failed identically on wasmtime, which is how I spotted it.
- **Intended differences from wasmtime:** the depth limit (wasmtime's is a stack
  size, ours a frame count), the memory cap (256 pages), and arena exhaustion.
  Everything else matches, including every trap class. wasmtime reports an
  out-of-range `call_indirect` index as a table error; the baseline maps it to
  `call_indirect` to match.

Not done: nothing has run without an OS. The tests run as an ordinary process
(the driver `main` uses libc). Only the runtime and lifted code are libc-free,
verified by the symbol check on bare-metal targets. The bare-metal x86_64
objects were compiled, not run.

## Hyperlight on macOS (task 8.1)

Full write-up, versions and measurements: `docs/hyperlight-macos.md`. Projects:
`experiments/hello/` (the generated example, fixed) and `experiments/probe/`
(measurements).

- **A Hyperlight guest runs on this Mac under HVF** (Apple M5): guest calls, a
  host callback, snapshot and restore all work, and so does C compiled into the
  guest with `cc`.
- **Versions:** hyperlight 0.20.0, cargo-hyperlight 0.1.16, guest toolchain Rust
  1.94.1 (stable 1.100.1 fails: it does not know the target), LLVM 23 from
  Homebrew. Host features must be `["hvf"]` only. The host binary needs the
  `com.apple.security.hypervisor` entitlement (ad-hoc signing is enough; without it
  `HvfError(0xfae94007)`). A `bindgen`/`syn 3` incompatibility needs a small local
  patch.
- **Latency:** sandbox creation 250 to 380 us, call 3 to 5 us, snapshot restore
  3 us (default scratch) to 231 us (32 MiB scratch). HVF cannot use the cheaper
  `Discard` reset, so restore cost grows with scratch size.
- **Memory:** the guest heap and stack share `scratch_size` (default 400 KiB,
  usable heap about 128 KiB). The design's roughly 32 MiB arena needs a scratch of
  at least that plus stack and overhead, taken from the heap, not a static array.
- **Data in and out:** call arguments and return values, through buffer pools.
  Defaults cap them near 16 KiB. With 1 MiB buffers and 4400 pool pages: 4 MiB in
  (1.8 ms) and 16 MiB out (6.6 ms). This replaced my earlier assumption of writing
  the input in place into a shared region, which Hyperlight does not offer.
- **Architecture change this implies:** the lifted code is part of the guest ELF,
  so each Function is its own guest image, not a module loaded into a shared
  runtime. Creating a sandbox for an image is cheap enough (about 0.3 ms) that a
  fresh sandbox per invocation is a real option next to snapshot restore.
- **Docs only, not run:** `map_file_cow`/`map_region` are read-only and clear the
  snapshot; not used.
- **Not verified:** Linux/KVM, x86_64 guests (the target assumes SSE2; our x86_64
  build needs SSE4.1), concurrent sandboxes, per-sandbox memory use, and sharing an
  image between sandboxes.

## Lifted function in a Hyperlight VM (tasks 8.2 to 8.4)

How to build and run it, the parameter table and the measurements are at the end of
`docs/hyperlight-macos.md`.

- **All 31 cases from the Rust tests run inside the micro VM and are identical to
  wasmtime** (output bytes, log bytes, trap class), including `panic`.
  `harness/run_tests.py hl-both`. 27 of the 31 behavior guests also pass in the VM; the
  4 skipped need process-level knobs.
- **Parameterized as asked:** `RT_MAX_MEMORY_PAGES` (default 256 pages = 16 MiB per memory,
  so a 33 MiB arena), plus call depth, transfer size and scratch, all in
  `hyperlight/build_function.sh`. The sizes the host needs go in a sidecar `.cfg`.
- **Scratch finding that changes how to size it:** Hyperlight needs
  `scratch >= 2 x pool + 96 KiB`, and arena pages are charged only when touched (a 33 MiB
  arena ran in 12 MiB). So a small scratch works until a function grows past it; then the
  guest aborts instead of `memory.grow` failing cleanly. The default scratch
  (arena + pools + margin = 57 MiB) backs the whole cap so the cap is a clean limit.
  Verified with a guest that grows to the cap: fine at 30 MiB and above, aborts at 20 MiB.
- **A 16-page cap is too small** for these modules (the guest and the provider start with
  17 pages) and fails cleanly with `error=memory_limit`.
- **Costs measured:** sandbox creation about 0.8 to 0.9 ms (27 to 89 MiB scratch), a call
  about 0.4 ms for `echo` (mostly first touch of fresh memory), growing a memory to the
  16 MiB cap about 3 ms.
- **Not measured:** reusing a sandbox across invocations or restoring a snapshot of this
  image (every `hl-runner` call creates a fresh sandbox), which is task 9.
- Bugs I introduced and fixed on the way: my edit of `run_tests.py` deleted the
  key-sorting helper (all cases failed with a NameError, caught at once), and the first
  cap table looked like it timed 16 pages when that run had simply failed.

## Benchmark: Hyperlight vs wasmtime, cold vs restored

Program, method, full table and caveats: `docs/benchmarks.md` (raw output `bench/results/results.md`).
One in-process Rust program, same input bytes for every backend, correctness-gated against
wasmtime before anything is timed. Apple M5, HVF, median microseconds per invocation:

| | echo-small | cart-2 | cart-100 | echo-64k |
|---|---:|---:|---:|---:|
| wasmtime, cold (load module + instantiate) | 233 | 206 | 218 | 281 |
| wasmtime, warm (module loaded) | 30 | 28 | 29 | 50 |
| hyperlight, cold, 57 MiB scratch | 699 | 669 | 684 | 844 |
| hyperlight, restored, 57 MiB scratch | 635 | 638 | 653 | 708 |
| hyperlight, cold, 12 MiB scratch | 622 | 590 | 608 | 737 |
| hyperlight, restored, 12 MiB scratch | 261 | 251 | 264 | 321 |
| hyperlight, reused with NO reset (not isolating) | 50 | 48 | 52 | 94 |

- **Running the function is cheap; resetting is what costs.** With no reset a VM call is about
  50 us against about 30 us for wasmtime warm.
- **Restore cost follows scratch size** (74 us at 12 MiB, 446 us at 57 MiB, about 8 us per
  MiB on HVF). At 57 MiB, restoring is only about 10% faster than creating a sandbox; at 12 MiB
  it is 2.4x faster. Cold creation barely depends on scratch (270 to 330 us).
- **Why the VM is slower than wasmtime even with no reset (measured, `bench/src/bin/profile.rs`):**
  a reused call is 50 us, of which **41 us is clearing the two new 1.1 MiB memories**; running
  the function is 1 to 2 us and VM entry/exit plus transfer about 4 us. wasmtime warm is 30 us
  (instantiate about 12, run 3, teardown 12) because new instances get lazily zeroed pages.
- **Why the first call after a reset is slow (measured):** the same clear costs 138 to 144 us
  after a restore (pages are unmapped and must be faulted in), and the transfer 26 to 28 us
  instead of 4 us; about 100 us and 22 us of the 129 us difference. My earlier "likely first use
  of unmapped pages" was a guess; it is now measured. My earlier claim that the no-reset gap to
  wasmtime was "the VM call and the copies" was wrong.
- **vs wasmtime, isolated invocation:** a restored small-scratch VM is 5 to 9x wasmtime warm and
  about equal to wasmtime cold; a cold VM is 2.6 to 3.2x wasmtime cold. These are different
  isolation levels (a hypervisor boundary vs the wasm sandbox).
- **Implication for the design:** with HVF the isolating options all cost 250 to 700 us, and
  the scratch size is the lever. A smaller scratch makes restore 2.4x cheaper but turns "grew
  past the cap" into a guest abort, so the cap/scratch policy (task 8.2) now has a measured
  price. Not yet tried: skipping the initial-memory clear where the arena is known zero (a fresh
  or restored sandbox), which is the largest saving available (the clear is 41 us reused and
  about 140 us after a restore, most of an isolated call), and Linux/KVM (discard reset), which
  should make large-scratch restore much cheaper.
- Caveats: wasmtime ran with fuel on and the lifted code has none yet; one thread; macOS only;
  the machine was not idle.

## Can copy-on-write help? (pre-initialization with a snapshot)

Details: `docs/benchmarks.md`, section "Can copy-on-write help?"; code in `rt/run.c`
(`rt_prepare`, `rt_run_prepared`), the guest functions `Init` and `RunPrepared`, and
`bench/src/bin/prepared.rs`.

- **Hyperlight's own CoW primitives do not help:** `map_file_cow` and `map_region` are read-only
  to the guest (checked in the source), so they cannot back writable memory.
- **A snapshot taken after instantiation does** (Wizer-style). Per call: restore, then only
  `initialize`, input copy, `_start`, `finalize`. At 12 MiB scratch a restored call went from
  250 to 259 us to **109 to 121 us** (2.1 to 2.3x; 1.7x for a 64 KiB input), under wasmtime cold.
  At 57 MiB scratch the gain is only 1.2 to 1.3x because the restore (about 440 to 490 us)
  dominates, so it needs a small scratch. Run-to-run variation is about 10%.
- **It changes the isolation argument.** The full `Run` path clears memory itself and is safe even
  without a restore. `RunPrepared` is only safe if the sandbox is restored before every call:
  tested with a stateful function (`leak-probe`), the second call without a restore sees the
  first call's memory, and 200 calls each preceded by a restore were all clean.
- **Why it is still slower than wasmtime, and the lever (measured):** per phase, a pre-initialized
  restored call at 12 MiB is 113 us = restore 77 + boundary/transfer/first-touch 22 + guest
  execution 13 (the function itself 7). Instruction count is not the issue; the lifted function
  runs faster than wasmtime's (1 to 2.3 us vs 1.6 to 3.4 us). Restore scales at about 6.7 us per
  MiB of scratch, so a **3 MiB scratch with 64 KiB transfer buffers** takes the call to **53 to
  54 us** (about 1.9x wasmtime warm), identical results, with limits: it fails at 2.5 MiB, any
  function growing memory past a few hundred KiB aborts, and transfers are capped near 128 KiB.
  About 18 us of the boundary cost is specific to being right after a restore; unexplained.
- **Restore cost did not grow with snapshot content** (44 to 54 us from 64 KiB to 4 MiB of state);
  mechanism not determined.
- A first misuse check using the `log` function showed no leak and I almost took that as
  evidence; `log` has no state of its own, so it proved nothing. `leak-probe` is the real test.
- Not tried: Linux `Discard` reset, guest-side demand-zero via page faults, dirty-page tracking.
- Status: prototype only, not the default path. Needs a decision on whether to adopt it (and the
  restore-before-every-call contract) before it goes into the runner.

## Warm path comparable to wasmtime warm: dirty-page reset

Details, tests and caveats: `docs/benchmarks.md`, section "Getting the warm path to wasmtime's level";
code in `rt/rt-dirty.h`, `rt/patch_dirty.py`, `rt/wasm-rt-fs.c` (regions, pristine copy, restore),
`rt/run.c` (`rt_prepare_warm`, `rt_run_warm`), guest functions `InitWarm` / `RunWarm`, build with
`HL_WARM=1`, test program `bench/src/bin/warm.rs`.

- **Result:** a reused sandbox, reset by the guest itself, takes **6 to 11 us per call** for the small
  cases (wasmtime warm 24 to 44 us, the old full `Run` 47 to 52 us). Parity at 64 KiB (49 vs 45 us).
  The floor with no reset at all is 3 to 6 us, which is why this was reachable: the 41 us was
  clearing, not computing.
- **Method:** the generated C is patched at build time so every store and bulk write marks its 4 KiB
  page; after instantiation a pristine copy is saved; each call first copies back only the dirty
  pages, restores tables and instance structs, then runs. A software copy-on-write.
- **Tested before timing:** results equal wasmtime's over 400 alternating calls per example; a
  stateful `leak-probe` clean for 300 calls and failing when the marking is disabled; a `table-leak`
  guest that exposed a gap in my first design (tables are not memory stores and were not reset),
  fixed by restoring tables unconditionally; 13 growth, bulk-memory and trap guests, 40 runs each.
- **Weaker isolation than a host restore:** the reset runs inside the same VM. Same function, same
  tenant only. Never reuse across tenants. The host restore (about 54 us at 3 MiB scratch) stays the
  strong option.
- **Not measured:** cost of the store marking on compute-heavy code, a tuned wasmtime (pooling
  allocator, instance reuse), Linux.

## Code and data separation, and the stack-limit experiment

- **Code is separate from data** (native code in the image, data in linear memory) but was **not
  read-only**: Hyperlight maps the image copy-on-write, so the guest could patch its own code, and
  the warm path would never undo it. `Init`/`InitWarm` now remap code and read-only data as plain
  read-only pages; writes then abort the guest (tested with a control). Details in
  `docs/benchmarks.md`, section "Code and data separation". aarch64 only.
- **Byte-based stack limit: tried and reverted.** I replaced the call-depth counter with a
  stack-pointer check to match production's 512 KiB stack. It hung the infinite-recursion test
  guests: with the counter gone, clang saw the recursion had no side effects and turned it into a
  loop re-reading an unchanged stack pointer, so the check never fired. Not pursued, since matching
  the production stack limit is not a goal. The call-depth counter (500 frames) stays, and the test
  drivers now time out after 60 s per run so a hang shows as a failure.
- **Production limits noted, not adopted:** binary 256 KiB, linear memory 10 MiB, stack 512 KiB,
  4 tables with 10,000 elements in total, logs 1 KiB truncated. The logs limit already matches the
  provider's ring buffer (1001 bytes). The others differ from this prototype's defaults (2 MiB
  binary, 256-page memory cap, one table).

## Host-only isolation floor

- The host restore does not rely on the guest: snapshot memory is read+execute only at stage 2,
  and all writes land in scratch, which the host zeroes on restore (checked in the source).
- Floor with a trivial guest call: restore + call = 28 us at 400 KiB scratch, 49 us at 4 MiB. The first
  call after a restore costs about 22 us against 3 us reused, at every scratch size, with none of our
  code involved.
- Each page written after a restore costs 0.67 us (about 10x a warm write). That plausibly explains
  the fixed 22 us as about 33 pages of Hyperlight's call path; inferred, not counted.
- So host-only isolation here bottoms out around wasmtime warm. Beating it needs Hyperlight changes:
  eager host-side materialization of the working set, and dirty-logged (touched-only) zeroing,
  available on KVM, not known on HVF. Details: `docs/benchmarks.md`.

## Not done yet

- No fuel. `wasm2c` has none; it needs per-basic-block instrumentation.
- No timing or size numbers for the linked harness.
- Sandbox reuse, snapshot restore of the function image, timeouts, and the limits and
  isolation tests in a VM (tasks 9 and 10). No fuel yet (task 6).
- The admission validator checks import names and types against the provider's
  exports, but it is not yet wired into `harness/build.sh`. Run
  `admit/target/debug/admit` by hand for now.

## Fork: guest page faults after a golden restore (prefaulting memory growth)

On aarch64 the Hyperlight guest maps heap and stack pages on first touch: a translation fault
in the heap range takes a fresh scratch page (`hyperlight-guest-bin`
`arch/aarch64/exception/handle.rs`). The arena is heap. A golden restore puts the guest page
tables back to the post-`Init` state, so every arena page a call grows a memory into faults
again, in the guest, on every call. `Prefault` (heap and stack) did not cover this.

`rt_prefault_memories(n)` (guest function `PrefaultMemories(n)`) reads one byte per 4 KiB in
the first `n` 64 KiB pages above each memory's current size. Contents and memory sizes are
unchanged; only the mappings exist, so they are in the golden image. It is called after `Init`
and `Prefault`, before the capture (`bench` `minimal` and `verify`, `PREFAULT_MEM_PAGES`,
default 4; 16 was no faster). Cost: up to n x 64 KiB of scratch per memory.

Median us per isolated call (`bench/results/minimal-results.md`):

| case | wasmtime warm | before | after |
|---|---:|---:|---:|
| echo-small | 32 | 26 | 20 |
| cart-2 | 27 | 20 | 17 |
| cart-100 | 30 | 28 | 21 |
| log | 26 | 19 | 16 |
| panic | 44 | 25 | 19 |
| echo-64k | 46 | 96 | 73 |

The byte-exact invariant (`verify`) still holds, and both negative controls still break it.
The rt suites pass (33 native, 29 in the VM).

echo-64k is still slower than wasmtime. Its 56 hot pages are mostly the 64 KiB input and
output passing through about eight buffers (transport pool, guest `Vec`, provider memory,
function memory, and back), and the restore copies each of those pages back. The `minimal`
call also moves the 64 KiB output back to the host, which the wasmtime loop does not read.
Closing the rest needs fewer copies in the data path. The `memory.grow` memset is redundant
after a byte-exact restore, but only saves a few us here.

## Next steps

1. Host runner as a reusable component: reuse a sandbox, restore a snapshot or create a
   fresh one per call, the wall-clock timeout, bounded output (task 9), then the
   isolation and limits tests (task 10).
2. Fuel instrumentation (task 6).

## Open questions

- Does hyperlight-wasm's runtime load two modules, or does the provider have to
  be linked natively? Not relevant if the lifted approach is used for both.
- Decided: the trampolined module is the pipeline input (option B). The
  trampoline stays, so the production artifact is unchanged and no memory
  bridge is needed. Checked on `echo`: the trampoline output imports the
  provider's memory and `_shopify_function_*` functions, and `wasm2c` lifts it
  (`out/feasibility/wasm/echo.merged.wasm` to `out/feasibility/c/echo_merged.c`). Not yet compiled or run.
- Decided: wasmtime's exact fuel counts need not be matched. The guest needs a
  deterministic out-of-fuel mechanism.
- The lifting translator (`wasm2c` or an LLVM-based tool) becomes
  security-critical, so it would need fuzzing against wasmtime's output.
