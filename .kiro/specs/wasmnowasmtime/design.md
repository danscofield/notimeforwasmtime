# Design: wasmnowasmtime, lifted Shopify Function execution in a Hyperlight micro VM

This is the spec view of the design: components, interfaces, decisions and how
they map to the requirements. The full design, with the reasoning, the isolation
argument and the measurements, is `docs/design.md`. Paths are relative to the
repository root.

## Overview

```
trusted build side                                            runtime
------------------                                            -------
fn.wasm ─► trampoline ─► merged.wasm ─► admit ─► wasm2c -n guest ──────┐
provider.wasm ─────────────────────────────────► wasm2c -n shopify_function_v2
                                                                       │
rt/ (freestanding runtime) ─► hyperlight/function-guest (Rust) ◄───────┘
                              ─► guest.elf + guest.elf.cfg (one image per Function)

host process (vendor/hyperlight-host, the fork)     micro VM (guest.elf)
-----------------------------------------------     --------------------
once:     build sandbox, Init, Prefault,        ─►  instantiate provider and function,
          PrefaultMemories                          map memory the calls will use
          capture golden image (host copy of scratch + registers)
          warm-up calls, stage-2 write-protect, learn hot pages
per call: restore golden image (host only)
          RunPrepared(input)                    ─►  initialize, copy input, _start, finalize
          result ◄──────────────────────────────    header + status + output + logs
          validate lengths
```

The function module is the trampolined module, as in production. It imports the
provider's memory and the provider's `_shopify_function_*` exports. After
lifting, those are plain C calls and pointers inside the guest. They never cross
the VM boundary.

## Components

### 1. Admission validator: `admit/` (Requirement 1)

Rust, `wasmparser` 0.239; library and CLI `admit <provider.wasm> <module.wasm>...`.

- Feature allowlist: wasm 1.0 plus `sign-extension`, `saturating-float-to-int`,
  `bulk-memory`, `multi-memory`. Measured on the trampolined examples. The
  trampoline's re-encoding removes the need for `reference-types`, so a
  trampoline change requires a re-audit.
- Imports: the provider's `memory`, or a `_shopify_function_*` function the
  provider exports, with an identical type. The reference is read from
  `provider.wasm`.
- Exports: `_start` (required, `() -> ()`), `main`, `memory` (the module's own).
- At most one defined memory and one funcref table. No imported table, global or
  tag, no 64-bit or shared memory or table.
- Limits (placeholders): 2 MiB module, 256 pages initial and declared maximum,
  10,000 functions, 10,000 table elements. Oversized modules are rejected before
  parsing.
- Returns every violation, each with a rule name and a reason.
- Not checked: wasm `start` sections, data segment sizes.

### 2. Lifter and compiler: `harness/build.sh`, `hyperlight/build_function.sh` (Requirement 2)

- `wasm2c` 1.0.42 (wabt) to C, then clang for the guest target (through `cc` in
  the guest crate's `build.rs`).
- Flags: `-DWASM_RT_USE_MMAP=0 -DWASM_RT_MEMCHECK_BOUNDS_CHECK=1` (explicit bounds
  checks, no guard pages). Call depth `-DWASM_RT_MAX_CALL_STACK_DEPTH`.
- The provider is lifted as `shopify_function_v2`, which makes its symbols match
  the guest's imports. It has no imports, so it can be built once per provider
  version.
- Planned (task 7): one script from `.wasm` through admission to the artifact,
  with toolchain versions and the source hash recorded, built twice to check
  determinism.

### 3. Freestanding runtime: `rt/` (Requirements 2.2, 6.2, 6.3)

| `wasm-rt` need | Replacement |
|---|---|
| traps via `setjmp`/`longjmp` | own assembly `rt_setjmp`/`rt_longjmp` for aarch64 and x86_64 (`setjmp-asm.c`); clang's `__builtin_setjmp` is not implemented on aarch64 |
| `mmap`/`calloc` | a bump arena (`rt_configure`); each memory reserves its cap (`rt_limits.max_memory_pages`, default 256 pages) and grows in place |
| zeroed memory | cleared on allocation and on growth |
| allocation failure | runtime error code and a trap, never `abort` |
| stack overflow | call-depth counter (500 frames), sized with `rt/stack_budget.sh` |
| thread-local storage | removed (`-D_Thread_local=`), single-threaded |
| libc | memcpy family only (`fs-libc.c`, weak), shim headers in `rt/include` |
| fuel | open (task 6) |

Platform requirement: x86_64 needs SSE4.1, or clang calls libm `trunc`.

Entry points (`rt/rt.h`):

```
rt_run(input, len, &result) -> error            instantiate, run, finalize (safe when reused)
rt_prepare() -> error                           instantiate once
rt_run_prepared(input, len, &result) -> error   run on prepared state (single use: restore first)
rt_prefault_memories(pages)                     map growth room above each memory, contents unchanged
result = { trap, error, output ptr/len, logs[2] ptr/len }
```

`finalize` always runs, so logs from before a trap are returned. Every offset
from the provider is bounds-checked before use.

### 4. Linking the function to the provider (Requirement 4.1)

No native memory bridge (decided). The trampoline has already emitted the
cross-memory copies as wasm `memory.copy` between the function's memory and the
imported provider memory, and `wasm2c` lifts that to bounds-checked C. The
runtime instantiates the provider, then instantiates the function with the
provider's memory and functions as its imports. A missing import fails the link;
a wrong type is caught by admission. A provider major version change requires a
rebuild.

### 5. Guest image: `hyperlight/function-guest` (Requirements 4, 6.7)

A Rust crate on `hyperlight-guest-bin` 0.20, one image per Function.

| guest function | role |
|---|---|
| `Init()` | write-protect code and read-only data in the guest page tables, allocate the arena from the heap, `rt_prepare` |
| `Prefault(heap_kib, stack_kib)` | map heap and stack; leaves program state unchanged |
| `PrefaultMemories(pages)` | `rt_prefault_memories` |
| `RunPrepared(input) -> result` | the per-invocation call |
| `Run(input) -> result` | full path, safe without a reset (used by the runner) |
| `InitWarm`, `RunWarm` | guest-side reset prototype, `HL_WARM=1` images only; not isolating |
| `RunProfile`, `RunPreparedProfile`, `TryWriteCode`, `TryWriteRodata` | measurement and test hooks, `FN_PROFILE=1` |

Result encoding: little-endian header (trap, error, status length, output length,
log length), then status text, output, logs. The host checks every length against
the bytes returned.

Build parameters (`hyperlight/build_function.sh`): `RT_MAX_MEMORY_PAGES` (256),
`RT_CALL_DEPTH` (500), `HL_MAX_IO_MIB` (4), `HL_IO_BUFFER_MIB` (1),
`HL_SCRATCH_MIB` (derived: arena + 2 pools + margin, 57 MiB at the default cap).
The sizes the host needs go to `guest.elf.cfg`.

Scratch: the guest heap, stack and transfer pools share Hyperlight's scratch.
Arena pages use scratch only when touched. A scratch smaller than the cap works
until a function grows past it, then the guest aborts. The benchmarks use 12 MiB
with 64 KiB buffers and 48 pool pages per direction (transfers up to about
128 KiB).

### 6. Host-side reset: `vendor/hyperlight-host` (Requirements 5, 8)

`hyperlight-host` 0.20.0 plus three patches (`vendor/patches/hyperlight-host/`),
used through `[patch.crates-io]`. API added to `Sandbox`:

```
fork_capture_golden() -> GoldenImage           host copy of scratch, special registers, stack top, entry action
fork_restore_golden(&GoldenImage)              copy back; rebuild rings; publish new transport generation;
                                               reset vCPU; flush TLB on next entry
fork_protect_golden(&mut GoldenImage)          stage-2 write-protect everything but the hot set
fork_promote_faulted(&mut GoldenImage) -> n    move faulted pages into the hot set
GoldenImage::{scratch_len, hot_pages}
```

- **Golden image.** Captured after `Init` and the prefault calls, before any
  tenant input. A restore with a `memcpy` keeps the working set mapped, so the
  next call takes no page faults. Bound to the sandbox epoch: any upstream
  `restore` or `snapshot` makes it stale, and a stale image is refused.
- **Stage-2 protection.** `hv_vm_protect` on 16 KiB pages. A guest write to a
  protected page exits to the host (HVF reports it as a translation fault). The
  handler unprotects and records the page, then retries the instruction. A
  restore copies back the hot pages, the recorded pages, and the pages the host
  wrote through `HostMemOps` (`fork_host_dirty`).
- **Hot set.** Learned from guest faults. Faulted pages are promoted
  automatically (`HL_FORK_AUTOPROMOTE=0` disables), so a page written on every
  call is copied, not faulted, on every call.
- **vCPU reset in place** (`HL_FORK_VCPU_RESET=inplace`): every register HVF
  exposes is captured when the vCPU is created and written back on reset
  (120 system, 37 general, 32 SIMD/FP, timer, SME), about 2 us instead of 12 us.
- **Bug fix.** Upstream re-applied the cached FP/SIMD state after a restore, a
  cross-restore leak. Patch 0001 resets the cache.
- **Constraints.** HVF allows one VM per process, so the protection state is
  process-wide. macOS/aarch64 only.

### 7. Host runner (Requirement 4)

- `hyperlight/runner` (`hl-runner`): command-line runner with the same interface
  as the other backends, on upstream Hyperlight, a fresh sandbox per call. Used by
  `run_tests.py hl` and `rt/tests` in the VM.
- The fork path (`bench/src/bin/minimal.rs`) does the per-invocation sequence of
  the overview, but only in the benchmark programs.
- Planned (task 9): a reusable runner on the fork path, with the input limit, the
  output limits and policy, msgpack validation and a wall-clock timeout.

### 8. Test and measurement tools (Requirements 3, 7)

- `baseline/`: wasmtime 38 CLI that mirrors `run_example()`.
- `harness/run_tests.py [lifted|wasmtime|both|hl|hl-both]`: 31 integration cases.
- `rt/tests/`: 30 behavior guests (traps, bounds, growth, depth, arena).
- `bench/`: in-process benchmarks; each checks every result against wasmtime
  first (`docs/benchmarks.md`).
- `experiments/probe`: Hyperlight-only measurements and the register and
  golden-image checks.

## Data flow for one invocation

1. (Planned, task 9) The host checks the input length against the limit.
2. The host calls `fork_restore_golden`: copy back hot, faulted and host-written
   pages; rebuild the rings; publish a new transport generation; reset the vCPU.
3. The host calls `RunPrepared(input)`. The input is copied into the guest
   through the host-to-guest buffers.
4. The guest calls the provider's `initialize`, copies the input into provider
   memory and runs the function's `_start`. The function calls the provider's
   exports directly.
5. On return or trap, the guest calls `finalize` and returns a header plus the
   output and logs.
6. The host validates every length in the header, copies out the output and logs,
   and (planned) validates the msgpack and applies size limits.

## Error handling

| Condition | Result | Status |
|---|---|---|
| Admission rule violated | rejected with a rule name and reason, no artifact | done |
| Input over limit | rejected before the call | open (task 9) |
| Trap in guest (`unreachable`, out of bounds, divide by zero, bad indirect call) | trap class in the header, logs still returned | done |
| Call depth exceeded | `exhaustion` trap | done |
| `memory.grow` past the cap | returns -1 | done |
| Arena exhausted, initial memory over the cap | runtime error | done |
| Function grows past what scratch backs | guest abort, sandbox lost | by design, documented |
| Bad offset or length from the provider | runtime error | done |
| Bad lengths in the result header | host rejects the result | done |
| Fuel exhausted | fuel-exhausted status | open (task 6) |
| Wall-clock timeout | host stops the VM, timeout status | open (task 9) |
| Malformed msgpack output | invocation fails | open (task 9) |

## Security notes

- The VM is the boundary. Assume a translator or runtime bug lets a function run
  arbitrary native code in the guest. It can then corrupt only its own VM, and
  the host reset removes everything it wrote.
- The reset does not depend on guest code. Guest writable memory is only scratch
  (snapshot memory is read-only at stage 2), and every scratch page is either
  copied back on each restore or write-protected so that writing it exits to the
  host and gets recorded. See `docs/design.md`, section 7.
- The golden image content is produced by guest code (`Init`, prefault) before
  any tenant input, and is fixed afterwards.
- Not reset: microarchitectural state, and any register HVF does not expose.
- The guest can read the ARM virtual counter.
- Never share writable memory between VMs. Native artifacts come only from the
  trusted build step. The translator is security-critical, so it needs
  differential fuzzing (task 11).

## Testing strategy

| Area | Tests | Where |
|---|---|---|
| Behavior parity | 31 cases, lifted vs wasmtime, natively, freestanding and in the VM | `harness/run_tests.py` |
| Runtime behavior | 30 guests, natively (33 runs) and in the VM (29) | `rt/tests/run_rt_tests.py` |
| Admission | 24 rule tests and 4 tests on the real modules, mutation-checked | `admit/` |
| Isolation, memory and tables | stateful `leak-probe` and `table-leak`, 300 restored calls each, with a no-reset control | `bench minimal` |
| Isolation, byte-exact | all of scratch compared with the golden image after 1,600 restores, with two negative controls | `bench verify` |
| Isolation, registers | 10 written registers compared with a fresh sandbox, with a no-reset control; FP/SIMD leak regression | `experiments/probe` `golden`, `regleak` |
| Performance | host-isolated call vs wasmtime warm, 6 cases | `bench minimal` |
| Planned | fuel, input/output limits, timeouts, malformed msgpack, differential fuzzing | tasks 6, 9, 10, 11 |

## Alternatives considered

| Option | Decision |
|---|---|
| wasmtime in the guest (hyperlight-wasm) | not built; puts a full engine in the guest |
| API calls as host functions across the boundary | rejected: many VM exits, host code exposed to guest-controlled arguments |
| Lifting wasmtime's `.cwasm` | rejected: derived machine code with engine metadata |
| Dropping the trampoline, bridging memories natively | rejected: changes the production artifact, new pointer code to audit |
| Rust-emitting translators (wasm2rs, rWasm) | noted, not tried |
| Fresh sandbox per invocation | works (0.6 to 0.7 ms); kept in the runner |
| Upstream snapshot restore | works; 98 to 109 us at 12 MiB scratch, cost grows with scratch |
| Guest-side dirty-page reset (`RunWarm`, 6 to 11 us) | rejected as isolation: depends on guest code (Requirement 5.6) |
| Byte-based stack limit | reverted: clang turned the test recursion into a loop, so the check never fired |
| Compare-and-copy restore, skipping the TLB flush | rejected: slower, and unsafe respectively |
| Linux/KVM `Discard` reset | not measured |

## Open questions

- Fuel cost model and insertion point (task 6).
- How to cut copies in the data path for large inputs (task 15), for example
  letting the provider read the input from the transport buffer.
- KVM and x86_64 versions of the golden restore (dirty logging instead of
  protection faults).
- Several sandboxes per process: the protection state is process-wide today.
- Trapping or offsetting the guest's virtual counter (Requirement 5.5).
- Scratch policy: back the whole cap (clean `memory.grow` failures) or a smaller
  scratch (cheaper, but growth past it aborts). The benchmarks use 12 MiB.
- Production limits (binary 256 KiB, memory 10 MiB, stack 512 KiB, 4 tables and
  10,000 elements, logs 1 KiB) are noted and not adopted.
- `wasm2c` or an LLVM-based lifter long term.
- Reporting the FP/SIMD leak upstream.
