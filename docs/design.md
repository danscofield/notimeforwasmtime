# wasmnowasmtime design: lifted Shopify Functions in a Hyperlight micro-VM

Status: working prototype on macOS (HVF), Apple M5. Spec:
[`.kiro/specs/wasmnowasmtime/`](../.kiro/specs/wasmnowasmtime/). Lab notebook with every
experiment in order: [`notes.md`](notes.md). Benchmark details: [`benchmarks.md`](benchmarks.md).
Hyperlight setup on macOS: [`hyperlight-macos.md`](hyperlight-macos.md).

## 1. Summary

Shopify Functions are wasm modules that call a provider through the `shopify_function_v2` API, and
today they run on wasmtime. This project runs them inside a Hyperlight micro-VM instead. The
function and the provider are lifted ahead of time to C with `wasm2c`, compiled into a Hyperlight
guest image together with a small freestanding runtime, and called through one guest function.

Each invocation is isolated by the hypervisor, and the reset between invocations is done entirely
by the host. A patched Hyperlight host (`vendor/hyperlight-host`) does it: a host copy of the
guest's writable memory, stage-2 write protection to find what changed, and an in-place vCPU reset.
No code inside the guest takes part in the reset.

Measured result (median microseconds per isolated invocation, reset included, same process and
same inputs, results checked against wasmtime before timing):

| case | wasmtime warm | upstream Hyperlight restore | this design |
|---|---:|---:|---:|
| echo-small (14 B) | 30 | 106 | **19** |
| cart-2 (176 B) | 27 | 101 | **17** |
| cart-100 (8.3 KB) | 29 | 109 | **21** |
| log | 24 | 98 | **16** |
| panic | 44 | 105 | **18** |
| echo-64k (64 KB) | 45 | 183 | **77** |

The design meets the performance requirement (equal to or better than wasmtime warm) for five of
the six cases. It misses it for the 64 KB input (section 8.4).

## 2. Goals and non-goals

Goals:

1. The same output bytes, log bytes and trap class as wasmtime, for every case in the API repo's
   integration tests.
2. A hypervisor boundary around every invocation. No data from one invocation is visible to the
   next.
3. The reset between invocations is enforced by the host. It must not depend on any code running
   inside the guest, including the lifted runtime.
4. Per-invocation latency equal to or better than wasmtime warm.
5. Bounded resources: memory cap, call depth, transfer sizes, wall-clock time.

Non-goals: changing the Function API or the provider; production scheduling and fleet management;
Spectre-class mitigations beyond what the hypervisor gives; exact parity with wasmtime's fuel
counts; matching the production stack limit in bytes.

## 3. Architecture

```
build side (trusted)
  fn.wasm ─► shopify_function_trampoline ─► merged.wasm ─► admit ─► wasm2c -n guest ──────┐
  provider.wasm ──────────────────────────────────────────────────► wasm2c -n shopify_function_v2
                                                                                          │
  rt/ (freestanding runtime) ──► hyperlight/function-guest (Rust, hyperlight-guest-bin) ◄─┘
                                   build.rs compiles all C with `cc`
                                   ─► out/hl*/<fn>/guest.elf + guest.elf.cfg

run side
  host process (vendor/hyperlight-host)          micro-VM (guest.elf)
  ─────────────────────────────────────          ─────────────────────────────────────
  once:  build sandbox ─────────────────────────► Init: protect code, allocate arena,
                                                  instantiate provider and function
         Prefault, PrefaultMemories ────────────► map heap, stack and memory growth room
         capture golden image (host copy)
         warm-up calls, write-protect, learn hot pages
  per call:
         restore golden image (host only)
         RunPrepared(input) ────────────────────► provider.initialize, copy input,
                                                  fn._start ◄─► provider calls (plain C calls)
         result ◄─────────────────────────────── provider.finalize, result header + output + logs
         validate lengths
```

The function module is the trampolined module, as in production. It imports the provider's memory
and the provider's `_shopify_function_*` exports. After lifting, those imports are ordinary C calls
and pointers inside the guest. Only the input and the result cross the VM boundary.

## 4. Components

### 4.1 Admission validator (`admit/`)

A Rust library and CLI on `wasmparser` that accepts or rejects a trampolined module, and returns
every violation with a rule name.

- Feature allowlist: wasm 1.0 plus sign-extension, saturating-float-to-int, bulk-memory and
  multi-memory. Measured on the trampolined examples; reference-types is not needed after the
  trampoline. A trampoline change requires a re-audit.
- Imports must be the provider's `memory` or a `_shopify_function_*` function the provider
  exports, with an identical type. The reference is read from `provider.wasm`, so it cannot drift.
- Exports are limited to `_start` (required, `() -> ()`), `main` and `memory` (the module's own).
- At most one defined memory and one funcref table; no imported tables, globals or tags; no
  64-bit or shared memories.
- Limits are placeholders: 2 MiB module, 256 pages, 10,000 functions and table elements.

Not wired into the build script yet (spec task 7).

### 4.2 Lifting (`harness/build.sh`)

The trampolined module is lifted with `wasm2c -n guest` and the provider with
`wasm2c -n shopify_function_v2`. The provider's module name makes its generated symbols match the
guest's imports, so no glue code is needed. The C is compiled with explicit bounds checks
(`WASM_RT_MEMCHECK_BOUNDS_CHECK=1`, no `mmap`, no guard pages). Output: `out/lifted/`.

### 4.3 Freestanding runtime (`rt/`)

Replaces wasm-rt's OS dependencies. The generated code and the original `wasm-rt.h` are unchanged.
Shim headers in `rt/include/` cover the few libc names they mention.

| wasm-rt needs | Replacement |
|---|---|
| traps with `setjmp`/`longjmp` | own assembly for aarch64 and x86_64 (`setjmp-asm.c`), because clang's `__builtin_setjmp` is not implemented on aarch64 |
| `mmap`/`calloc` for memories and tables | a bump arena (`rt_configure`); each memory reserves its cap up front and grows in place |
| zeroed memory | memories are cleared on allocation and new pages on growth |
| allocation failure (`abort`) | a runtime error code and a trap; never an abort |
| stack overflow detection | the call-depth counter (500 frames); sized against the stack with `rt/stack_budget.sh` |
| libc | the memcpy family only (`fs-libc.c`, weak symbols) |
| fuel | not done (spec task 6) |

Entry points (`rt/rt.h`):

- `rt_run(input, len, &result)`: instantiate both modules, run, finalize. Clears memory itself, so
  it is safe on a reused sandbox.
- `rt_prepare()` once, then `rt_run_prepared(input, len, &result)`: runs `initialize`, the input
  copy, `_start` and `finalize` on already-instantiated state. Single use: correct only if the
  whole guest memory is restored to the post-`rt_prepare` state before every call.
- `rt_prefault_memories(pages)`: reads one byte per 4 KiB in the first `pages` 64 KiB pages above
  each memory's current size. Contents and sizes do not change; only the guest's page mappings do
  (section 6.8).
- `rt_prepare_warm` / `rt_run_warm`: the guest-side reset prototype (section 5). Not part of the
  isolation design.

`finalize` always runs, so logs written before a trap are returned. Every offset the provider
returns is bounds-checked before use.

### 4.4 Guest image (`hyperlight/function-guest`)

A Rust guest crate on `hyperlight-guest-bin` 0.20. Its `build.rs` compiles the lifted provider,
the lifted function and the runtime with `cc`. One image per Function. Built by
`hyperlight/build_function.sh <fn>`, whose parameters (memory cap, call depth, transfer sizes,
scratch) are baked in and written to a sidecar `guest.elf.cfg`.

Guest functions:

| function | purpose |
|---|---|
| `Init()` | write-protect the image's code and read-only data in the guest page tables, allocate the arena from the heap, `rt_prepare` |
| `Prefault(heap_kib, stack_kib)` | allocate, write and free heap; touch stack. Leaves program state unchanged |
| `PrefaultMemories(pages)` | `rt_prefault_memories` |
| `RunPrepared(input)` | `rt_run_prepared`; the per-call function of this design |
| `Run(input)` | `rt_run`; full path, safe without a reset |
| `InitWarm()`, `RunWarm(input)` | guest-side reset prototype (images built with `HL_WARM=1`) |
| `RunProfile`, `RunPreparedProfile`, `TryWriteCode`, `TryWriteRodata` | measurement and test hooks (`FN_PROFILE=1`) |

The result is a header (trap, error, status length, output length, log length; little-endian)
followed by the status text, the output and the logs. The host checks every length against the
returned bytes before using any of them.

Memory sizing: the guest heap, the stack and both transfer pools live in Hyperlight's scratch
region. The arena reserves `2 x cap x 64 KiB + 1 MiB` of address space, but only touched pages use
scratch. A scratch smaller than the arena works until a function grows past it; then the guest
aborts instead of `memory.grow` returning -1. The default scratch backs the whole cap (57 MiB at
256 pages). The benchmarks use a 12 MiB scratch with 64 KiB transfer buffers, which is enough for
these functions.

### 4.5 Host: the Hyperlight fork (`vendor/hyperlight-host`)

`hyperlight-host` 0.20.0 as published on crates.io, plus three commits kept as patches in
`vendor/patches/hyperlight-host/` (967 lines added, 13 removed, in 10 files). Section 6 describes
them. Consumers use it through `[patch.crates-io]` (`bench/`, `experiments/probe/host`). The
command-line runner (`hyperlight/runner`) still uses upstream Hyperlight and creates a fresh
sandbox per call.

### 4.6 Test tools

- `baseline/`: a wasmtime 38 CLI that mirrors the API repo's `run_example()`, with the same command
  line as the lifted harness.
- `harness/`: the native (no VM) harness, and `run_tests.py`, which runs the 31 integration cases
  on any backend (`lifted`, `wasmtime`, `hl`) or on two and compares them.
- `rt/tests/`: 30 purpose-built guests for traps, bounds, growth, depth and arena exhaustion.
- `bench/`: in-process benchmarks and the isolation checks (section 7).
- `experiments/probe`: a small Hyperlight guest and host programs that measure Hyperlight itself.

## 5. Invocation modes

| mode | per call | isolating by | median, small cases | used |
|---|---|---|---:|---|
| fresh sandbox + `Run` | build sandbox, call | new VM | 565 to 700 us | runner |
| upstream restore + `Run` | restore snapshot, call | host | 250 to 260 us (12 MiB) | no |
| upstream restore + `RunPrepared` | restore snapshot taken after `Init`, call | host | 98 to 109 us (12 MiB) | baseline for the fork |
| **golden restore + `RunPrepared`** | fork restore, call | **host** | **16 to 21 us** | **this design** |
| `RunWarm` on a reused sandbox | guest resets dirty pages itself | guest code | 6 to 11 us | rejected |

`RunWarm` is the fastest but is a software reset inside the VM: the lifted code is patched so that
every store marks its page, and the guest copies marked pages back from a pristine copy. A bug in
the patch, the runtime or the lifted code, or a compromised guest, can skip or corrupt the reset.
It does not meet goal 3 and is kept only as a prototype (`docs/benchmarks.md`).

## 6. Host-side reset (the fork)

### 6.1 Where upstream's cost went

Measured on HVF with a trivial guest call and with the lifted functions:

- **Restore zeroes all of scratch**, 6.7 to 8 us per MiB, whatever the guest touched. HVF has no
  equivalent of KVM's `Discard` reset.
- **Restore destroys and recreates the vCPU**, about 12 us.
- **Every page written after a restore faults**, about 0.67 us per page, against 0.07 us for a
  page that is already mapped. The call path alone writes enough pages to cost about 22 us.

So a host-isolated call bottomed out near 26 us before any function code ran.

### 6.2 Golden image

`Sandbox::fork_capture_golden()` copies all of scratch to host memory, together with the vCPU
special registers, the stack top and the next entry action. It is taken at a quiescent point after
`Init` and the prefault calls, before any tenant input. `fork_restore_golden(&golden)` puts
scratch back with a host `memcpy` instead of zeroing it, so the working set stays mapped and the
next call takes no faults.

A golden image is tied to the sandbox's epoch. Every upstream `restore` or `snapshot` bumps the
epoch, and a stale golden image is refused.

### 6.3 Transport rings

Hyperlight's host-to-guest and guest-to-host rings live in scratch. After the copy, the host
rebuilds the rings from their bootstrap state, as upstream does after zeroing. The guest only
re-reads ring state when the transport generation in scratch changes, and the golden image holds
the generation the guest already cached. So the host publishes a different generation
(`generation ^ (1 << 62)`) on every restore.

### 6.4 Stage-2 write protection

Copying all of scratch is still O(scratch). With `fork_protect_golden`, every scratch page that is
not in the hot set is made read+execute only at stage 2 with `hv_vm_protect`. Pages are 16 KiB,
the host page size on Apple silicon.

When the guest writes a protected page, the CPU exits to the host. HVF reports that as a level 3
translation fault, not a permission fault, so the handler accepts both. Writes by the stage-1
table walker (`s1ptw`) are handled the same way. The handler acts only on pages it protected
itself: it makes the page writable, records it and retries the instruction.

Each restore then copies back exactly:

- the hot pages,
- every page the guest wrote through the protection since the last restore, and
- every page the host wrote into scratch through its own mapping (section 6.6).

All other pages are unchanged since the last restore, because nothing could write them without
being recorded.

### 6.5 Hot set and automatic promotion

The hot set starts as the bookkeeping page at the top of scratch and is learned from guest
faults. By default a faulted page is promoted: it stays writable and is copied back on every
restore from then on, so a page the function always writes costs one copy per call instead of a
fault plus a copy. `HL_FORK_AUTOPROMOTE=0` re-protects faulted pages instead. `HL_FORK_HOT=diff`
keeps the earlier learning rule (every page that differed after a warm-up call, plus the whole
transport area).

Promotion changes only the cost. Hot pages are copied back unconditionally, so a promoted page
cannot leak. A hostile function can grow the hot set up to the whole scratch and make restores
slower, never incomplete.

### 6.6 Host writes

Stage-2 protection only sees guest writes. During a call the host writes the input and ring
entries into scratch through its own mapping. `fork_host_dirty` records the pages written through
`HostMemOps` while protection is on, and the restore copies them back. This replaced copying the
whole transport area on every restore.

### 6.7 vCPU reset in place

With `HL_FORK_VCPU_RESET=inplace`, the fork captures every register HVF exposes right after the
vCPU is created: 120 system registers that can be read and written back, 37 general registers, 32
SIMD/FP registers, the virtual timer offset and mask, and the SME state (looked up with `dlsym`,
since older macOS lacks it). A reset writes them all back, clears pending IRQ and FIQ, and then
applies the golden image's special registers as upstream does. It costs about 2 us instead of
about 12 us for destroy and recreate. Every restore also flushes the guest TLB, because the next
entry starts at the guest's TLB-flush stub. Skipping the flush was rejected: a stale TLB entry
could let a write reach a page the host believes is protected. It costs 0.5 to 1 us.

### 6.8 Upstream bug found: FP/SIMD state leaked across restores

On aarch64, upstream `HvfVm` caches the vCPU's FP/SIMD state (FPCR, FPSR, Q0 to Q31) after every
run and re-applies it on the next one. A restore did not clear that cache, so a restored sandbox
got the previous call's FP/SIMD registers back. This is a cross-request leak in unmodified
Hyperlight 0.20 on HVF. The fork resets the cache on every vCPU reset (patch 0001). It should be
reported upstream.

### 6.9 Guest page tables and prefaulting

The Hyperlight guest maps heap and stack pages on first touch. A translation fault in the heap
range takes a fresh scratch frame (`hyperlight-guest-bin`, `arch/aarch64/exception/handle.rs`).
The golden image includes the guest page tables, so after every restore the guest is back to the
mappings it had at capture time. Anything first touched after capture faults again on every call.

So the host calls `Prefault(512, 32)` and `PrefaultMemories(4)` before capturing. They map the
heap, the stack, and the first four 64 KiB pages above each linear memory. They write no
wasm-visible state. `PrefaultMemories` saved about 6 us per call on the small cases and 21 us on
echo-64k. 16 pages was no faster than 4.

### 6.10 Rejected or ineffective

- Compare-and-copy (copy only the chunks of a page that differ, `HL_FORK_COPY_CHUNK`): slower than
  copying whole pages.
- Skipping the TLB flush: unsafe (section 6.7).
- Reusing the ring consumer state instead of rebuilding it: needs a `hyperlight-common` fork; not
  done.
- A byte-based stack limit instead of the call-depth counter: clang turned the test recursion into
  a loop and the check never fired. Reverted; matching the production stack limit is a non-goal.

## 7. Isolation

### 7.1 Threat model

The function is untrusted. Assume the worst case, where a bug in the translator or the runtime
lets the function run arbitrary native code at EL1 inside the guest. The host, HVF, the fork and
the build pipeline are trusted.

### 7.2 Claim

After `fork_restore_golden`:

1. every byte of guest-writable memory equals the golden image, and
2. every vCPU register HVF exposes equals a freshly created vCPU's, with the golden special
   registers applied.

### 7.3 Argument

- The guest can write only scratch. The guest image and snapshot are mapped read+execute at stage
  2 (upstream behaviour, checked in the 0.20 source). Writes to them land in copy-on-write pages in
  scratch.
- Every scratch page is in one of three classes at every moment. A hot page is copied back on every
  restore. A protected page can only be written through an exit to the host, which records it, and
  recorded pages are copied back. A page the host writes through its own mapping is recorded by
  `fork_host_dirty` and copied back. The restore therefore covers every page that can differ,
  whatever the guest did.
- The vCPU is reset from host-held copies, and the TLB is flushed.
- The guest affects only cost (how many pages are copied), not completeness.

### 7.4 What is trusted that is not the host

- **The golden image content.** It is produced by guest code: `Init`, `Prefault` and
  `PrefaultMemories` run inside the guest before capture, as upstream snapshots after `Init` do.
  `rt_prepare` instantiates the function module, so a wasm start function in it would run before
  capture. That code can shape the fixed starting state, but it cannot carry data from one
  invocation into the next.
- **In-guest hardening that is not part of the reset.** `Init` remaps code and read-only data
  read-only in the guest page tables (`protect_image`), which protects code within one call. The
  runtime zeroes memory on `memory.grow`, which gives wasm's semantics. Neither one is what stops
  one call from seeing the previous one.

### 7.5 Evidence

Every check has a negative control that shows the test can fail.

| check | what it shows | control |
|---|---|---|
| `bench minimal`: `leak-probe` (traps if its memory holds a previous run's data), 300 restored calls | memory does not leak | two calls with no reset: the second traps |
| `bench minimal`: `table-leak` (writes its table), 300 restored calls | tables do not leak | two calls with no reset: the second traps |
| `bench verify`: after each of 1,600 restores (4 functions x 400), all of scratch byte-compared with the golden image | the restore is byte-exact | `HL_FORK_TEST_NO_HOST_DIRTY=1` and `HL_FORK_TEST_SKIP_FAULTED=1 HL_FORK_AUTOPROMOTE=0` both break the invariant |
| `experiments/probe` `golden` (`GOLDEN_PROTECT=1`): fill memory, restore, checksum, 200 rounds | memory is clean after restore | no reset: the data is still there |
| `experiments/probe` `golden`: write 10 registers, restore, compare with a fresh sandbox | registers are reset | no reset: 9 of 10 survive |
| `experiments/probe` `golden`: restore with a golden image after an upstream restore | stale images are refused | |
| `experiments/probe` `regleak` | the FP/SIMD fix (6.8) | upstream 0.20 leaks FPCR and Q registers |

### 7.6 Known gaps

- Microarchitectural state (caches, branch predictors) and any register HVF does not expose are not
  reset. Upstream Hyperlight does not reset them either.
- The register check covers 10 registers. The in-place reset covers everything HVF exposes, but
  that coverage is by construction, not by a test of each register.
- HVF allows one VM per process, and the protection state is process-wide. One sandbox per
  process is supported.
- macOS/HVF and aarch64 only. The KVM equivalent would use dirty logging instead of protection
  faults; not built.

## 8. Performance

### 8.1 Requirement and method

Requirement: the median host-isolated invocation is no slower than wasmtime warm, per case.

`bench/src/bin/minimal.rs`, one process, one thread:

- **wasmtime warm**: modules already compiled; per call a new store, the provider instantiated from
  an `InstancePre`, the input written, the function instantiated and run, `finalize` called. Fuel
  metering on, default allocator, the repo's wasmtime version (38).
- **This design**: per call `fork_restore_golden` then `RunPrepared(input)`, including moving the
  input in and the whole result (output and logs) out.
- Every result is compared with wasmtime's before timing, and every timed call is compared again.
  The isolation checks of section 7.5 run first, and the program refuses to time if one fails.
- 3,000 timed calls per case after 50 warm-up calls. Medians.

### 8.2 Results

See the table in section 1. Raw output: `bench/results/minimal-results.md`. Split, for the small
cases: the restore takes 6 to 8 us and the call 10 to 14 us.

For a trivial guest call (`experiments/probe` `golden`), restore plus call takes 11.2 to 11.7 us
at every scratch size from 400 KiB to 4 MiB, against 15 to 39 us for upstream restore plus the
same call with the in-place vCPU reset, and 3 to 4 us for a reused sandbox with no reset at all.

### 8.3 How the cost came down

Median for echo-small, microseconds per isolated call:

| step | cost |
|---|---:|
| upstream restore + `Run`, 12 MiB scratch | 261 |
| pre-initialized state (`Init` once, snapshot, `RunPrepared`) | 121 |
| same with 3 MiB scratch and 64 KiB transfer buffers | 54 |
| fork: in-place vCPU reset + golden image + stage-2 protection | 30 |
| + host-write tracking, fault-learned hot set, automatic promotion | 26 |
| + `PrefaultMemories` | 19 to 20 |

### 8.4 The 64 KB case

echo-64k takes 73 to 77 us across runs, against 45 to 46 us for wasmtime warm. Its hot set is
56 pages of 16 KiB against 16 to 24 for the small cases. The 64 KB input and output pass through about eight buffers: the
transport pool, the guest's argument `Vec`, the provider's memory, the function's memory, and back
the same way. Each buffer's pages are written on every call and copied back on every restore. The
benchmark also moves the 64 KB output back to the host, which the wasmtime loop does not read.
Closing the gap needs fewer copies in the data path, for example the provider reading the input
straight from the transport buffer. Removing the `memory.grow` zeroing (redundant after a
byte-exact restore) would save only a few microseconds.

### 8.5 Caveats

- The lifted code has no fuel metering yet (spec task 6); wasmtime ran with fuel on.
- wasmtime is not tuned: no pooling allocator, no instance reuse.
- macOS/HVF only, one sandbox, one thread. The machine was not idle.
- The example functions are small, so fixed costs dominate.

## 9. Parameters

| parameter | where | default | notes |
|---|---|---|---|
| memory cap per linear memory | `RT_MAX_MEMORY_PAGES` (build) | 256 pages (16 MiB) | at least 17 for the current provider and examples |
| call depth | `RT_CALL_DEPTH` (build) | 500 frames | real examples need about 18 |
| largest transfer, buffer size | `HL_MAX_IO_MIB`, `HL_IO_BUFFER_MIB` (build) | 4 MiB, 1 MiB | the benchmarks override buffers to 64 KiB with 48 pool pages |
| scratch | `HL_SCRATCH_MIB` (build) or `scratch_size` (host) | backs the whole cap (57 MiB) | benchmarks: 12 MiB |
| prefault | `PREFAULT_HEAP_KIB`, `PREFAULT_STACK_KIB`, `PREFAULT_MEM_PAGES` (bench) | 512, 32, 4 | |
| vCPU reset | `HL_FORK_VCPU_RESET` (host env) | upstream recreate | `inplace` for this design |
| hot-set promotion | `HL_FORK_AUTOPROMOTE` (host env) | on | `0` to re-protect faulted pages |

Test-only switches (never isolating): `HL_FORK_TEST_SKIP_FAULTED`, `HL_FORK_TEST_NO_HOST_DIRTY`,
`HL_FORK_TEST_SKIP_VCPU_RESET`, `HL_FORK_TEST_SKIP_COPY`. `HL_FORK_TEST_VERIFY=1` enables the
byte-compare after each restore.

Production limits noted but not adopted: binary 256 KiB, linear memory 10 MiB, stack 512 KiB,
4 tables with 10,000 elements in total, logs 1 KiB truncated.

## 10. Error handling

| condition | result |
|---|---|
| admission rule violated | rejected with a rule name and reason (`admit`) |
| trap in the function (`unreachable`, out of bounds, divide by zero, bad indirect call) | trap class in the result header; logs still returned |
| call depth exceeded | `exhaustion` trap |
| `memory.grow` past the cap | returns -1, as the wasm spec allows |
| arena exhausted or initial memory over the cap | runtime error (`arena_exhausted`, `memory_limit`) |
| function grows past what scratch backs | guest abort ("Out of physical memory"); the sandbox is lost |
| bad offset or length from the provider | runtime error (`bad_input_offset`, `bad_result`) |
| bad lengths in the result header | the host rejects the result |
| fuel exhausted, wall-clock timeout, malformed msgpack output | not implemented (spec tasks 6 and 9) |

## 11. Alternatives considered

| option | outcome |
|---|---|
| wasmtime inside the guest (hyperlight-wasm) | not built; it puts a full engine in the guest |
| provider calls as host functions across the boundary | rejected: many VM exits per call, and host code exposed to guest-controlled arguments |
| lifting wasmtime's `.cwasm` | rejected: derived machine code with engine-specific metadata |
| dropping the trampoline and bridging memories natively | rejected: changes the production artifact and adds pointer-handling code to audit |
| a Rust-emitting translator (wasm2rs, rWasm) instead of wasm2c | noted, not tried |
| guest-side dirty-page reset (`RunWarm`) | built and tested; rejected as an isolation mechanism (section 5) |
| fresh sandbox per call | works, 0.6 to 0.7 ms |
| Linux/KVM `Discard` reset | not measured; estimated at roughly wasmtime parity, not better |

## 12. Open work

- Fuel metering (spec task 6).
- A reproducible build pipeline with admission wired in and artifact metadata (task 7).
- A reusable host runner on the fork path with input and output limits, msgpack validation and a
  wall-clock timeout (task 9).
- Differential fuzzing against wasmtime (task 11).
- Fewer copies in the data path, for large inputs (section 8.4).
- A KVM and x86_64 port of the golden restore, using dirty logging.
- Several sandboxes per process (the protection state is process-wide today).
- Reporting the FP/SIMD leak (section 6.8) upstream.
