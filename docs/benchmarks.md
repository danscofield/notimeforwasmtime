# Benchmarks: lifted Shopify Function in Hyperlight vs wasmtime

Paths are relative to the repository root. The sections follow the order the work was done in;
the current result is the last one, "Host-isolated calls at wasmtime speed: the Hyperlight fork".
Every program checks its results against wasmtime before it prints a timing.

One Rust program (`bench/src/main.rs`) runs the same input bytes through wasmtime and through the
lifted function inside a Hyperlight micro VM, in one process, on one machine. Full output:
`bench/results/results.md`. Run it with `cargo run --release` from `bench/` (the cargo runner signs the
binary for HVF). Inputs are in `bench/inputs/`. `ITERS=<x>` scales the iteration counts and
`CASES=a,b` limits the cases.

Before any case is timed, every backend's result is compared with wasmtime's (trap class, output
bytes, log bytes). Any difference aborts the run. Each timed iteration of the VM modes also
re-checks its result.

Machine: Apple M5, macOS 26.6, HVF. Release builds. `ITERS=3`: 900 cold wasmtime, 6000 warm
wasmtime, 900 cold VM and 1500 restored VM samples per row, after 20 warm-up iterations.

## Modes

| Mode | What one invocation does |
|---|---|
| wasmtime, cold | deserialize the two precompiled modules, new store, instantiate the provider and the guest, run, read the result |
| wasmtime, warm | modules already loaded, new store, instantiate both, run, read the result (the flow of the repo's `run_example`; fuel metering on) |
| hyperlight, cold | build a new sandbox from the guest ELF, call `Run`, drop it |
| hyperlight, restored | `restore(snapshot)` on a long-lived sandbox (snapshot taken before the first call), then call `Run` |
| hyperlight, reused, NO reset | call `Run` again on the same sandbox with no reset. **Not isolating**; shown only to separate the cost of running from the cost of resetting |

Hyperlight is measured with two images of the same function: the default scratch (57 MiB, which
backs the whole 256-page memory cap) and a small scratch (12 MiB, which works for these functions
but would abort a function that grows its memory beyond it; see `docs/hyperlight-macos.md`).

## Results (median microseconds per invocation)

| mode | echo-small (14 B) | echo-64k (65538 B) | cart-2 (176 B) | cart-100 (8301 B) | log (0 B) | panic (0 B) |
|---|---:|---:|---:|---:|---:|---:|
| wasmtime, cold | 233 | 281 | 206 | 218 | 179 | 211 |
| wasmtime, warm | 30 | 50 | 28 | 29 | 27 | 46 |
| hyperlight, cold (57 MiB scratch) | 699 | 844 | 669 | 684 | 669 | 668 |
| hyperlight, restored (57 MiB scratch) | 635 | 708 | 638 | 653 | 642 | 658 |
| hyperlight, cold (12 MiB scratch) | 622 | 737 | 590 | 608 | 565 | 588 |
| hyperlight, restored (12 MiB scratch) | 261 | 321 | 251 | 264 | 246 | 252 |
| hyperlight, reused, NO reset (57 MiB) | 50 | 94 | 48 | 52 | 47 | 48 |

Where the VM time goes (medians, `echo-small`):

| mode | create / restore | call |
|---|---:|---:|
| cold, 57 MiB | 330 | 343 |
| cold, 12 MiB | 272 | 341 |
| restored, 57 MiB | 446 | 188 |
| restored, 12 MiB | 74 | 186 |

Tails: p99 is usually 1.1 to 1.5 times the median, but some rows are worse (for example VM cold
`echo-64k` at 12 MiB: 2.4 ms against a 0.74 ms median; `log` cold at 57 MiB: 2.3 ms against 0.67
ms; wasmtime cold `log`: 1.3 ms against 0.18 ms). The machine was not idle. `bench/results/results.md` has p90,
p99 and min for every row.

## What the numbers say

1. **Executing the function is not the cost; clearing memory is.** A reused call takes about
   50 us. Of that, 46 us is inside the guest, and **41 us is `memset`-clearing the two new
   1.1 MiB memories** (the provider's and the function's, 17 pages each, about 54 GB/s). Running
   the function takes 1 to 2 us. VM entry/exit plus moving the argument and result is about 4 us.
   See "Where a reused call spends its time" below.
2. **Restoring is barely cheaper than creating when scratch is large, and much cheaper when
   it is small.** Restore time followed scratch size: 74 us at 12 MiB, 446 us at 57 MiB (about
   8 us per MiB; HVF zeroes scratch in place). Cold creation changed little with scratch (about
   270 us at 12 MiB, 330 us at 57 MiB). So at 57 MiB, restoring (635 us) is only about 10%
   faster than creating a new sandbox (699 us); at 12 MiB it is 2.4x faster (261 us vs 622 us).
3. **The call right after a reset is slower because the same clear now faults pages in.**
   After a restore the call costs about 180 us instead of 50 us. Measured: the clear takes
   138 to 144 us instead of 41 us (the reset leaves those pages unmapped, so clearing 2.2 MB
   has to map them), and the transfer takes 26 to 28 us instead of 4 us (it also touches fresh
   pages). That accounts for about 100 us and about 22 us of the 129 us difference.
4. **Input size matters little up to 64 KiB.** `echo-64k` costs the VM 45 to 145 us more than
   `echo-small` (45 us with no reset, 60 to 75 restored, 115 to 145 cold), and wasmtime 20 to 50
   us more. That includes copying the input and result and processing the msgpack, not just
   the transfer.
5. **Compared with wasmtime**, for an isolated invocation: a restored VM with a small scratch
   is 5 to 9x wasmtime warm (about 250 us vs 27 to 46 us) and about the same as wasmtime cold
   (250 to 320 us vs 180 to 280 us). A cold VM with a small scratch is 2.6 to 3.2x wasmtime
   cold. A restored VM with the full 57 MiB scratch is 14 to 24x wasmtime warm.

These two are not the same isolation. A wasmtime instance is isolated by the wasm sandbox
inside one process; a Hyperlight sandbox adds a hypervisor boundary. The security argument for
the VM does not show up in these numbers.

## Caveats

- **Fuel.** wasmtime ran with fuel metering on (as the repo's harness does), which costs it a
  little. The lifted function has no fuel yet (task 6). Adding per-block counters will make
  the VM numbers worse by an unmeasured amount. The two effects point in opposite directions.
- **macOS/HVF only.** HVF cannot use the cheaper discard reset that KVM supports, so restore
  here is probably a pessimistic number for Linux. Not measured.
- **Single thread, single sandbox at a time.** No contention, no many-sandbox memory pressure.
- **The machine was not idle** (other processes were running), which shows in some p99s.
- **Not optimized.** `rt_run` clears both initial memories on every run, even when the arena
  is already zero (fresh or restored scratch). That clear is 41 us when reused and about 140 us
  after a restore, which is most of the isolated-call cost, so removing it where it is redundant
  is the largest saving available. I have not made it or measured the result. The 12 MiB scratch
  images are not a tuned minimum.
- **Cases are the repo's example functions**, which are small. Real Functions run longer; the
  fixed costs here matter less for them and more for tiny ones.
- **wasmtime "warm" is not pre-instantiated** for the guest (it needs the provider instance of
  the same store), so it includes linking the guest each time.

## Where a reused call spends its time (`bench/src/bin/profile.rs`)

The guest image is built with `FN_PROFILE=1`, which adds a `RunProfile` guest function that reads
the ARM virtual counter (24 MHz, 0.04 us resolution) around each phase of the call, and times the
`memset` inside the memory allocation itself. Medians of 3000 calls, microseconds. Raw lines:
`bench/results/profile-results.txt`. Run with `cargo run --release --bin profile`.

| phase | Hyperlight, reused (echo-small) | Hyperlight, right after a restore | wasmtime warm |
|---|---:|---:|---:|
| instantiate provider | 22.5 | 74.4 | 4.5 |
| instantiate function | 21.1 | 68.8 | 7.5 (incl. linking) |
| of which: clearing the two new memories | **41.0** | **138.2** | none |
| run the function (`_start`) | 2.3 | 5.3 | 3.4 |
| VM entry/exit + argument and result transfer | 3.9 | 25.9 | (not applicable) |
| store/instance teardown | none | none | 12.0 |
| initialize + write input, finalize + read | about 0 | about 0 | 2.1 |
| **total per call** | **49.9** | **178.8** | **30.0** |

`cart-2` is the same within about 3 us (41 / 144 us clearing).

Why wasmtime does not pay this: a new instance gets lazily zeroed pages, so only pages the
function touches cost anything, and it pays 12 us tearing the store down instead. The lifted build
clears all 17 pages of each memory eagerly, because the arena may hold a previous run's data and
wasm requires memory to start zeroed. That clear is redundant in a fresh or restored sandbox
(the scratch is already zero) but is needed when a sandbox is reused without a reset, where
skipping it would leak the previous call's memory into the next one.

An experiment that skipped the clear to measure it directly produced invalid results (the
provider needs zeroed memory, so the run failed early) and was removed; the number above is the
`memset` timed in place.

## Can copy-on-write help? Pre-initialization with a snapshot (`bench/src/bin/prepared.rs`)

The 41 us (reused) to about 140 us (after a restore) spent clearing and instantiating two memories
on every call is the largest avoidable cost. A copy-on-write style fix is to instantiate once,
snapshot, and restore that state per call (what Wizer does for wasm, and what a wasmtime memory
image does lazily). `Init` instantiates the provider and the function and leaves the arena in
place; the host snapshots; each call is `restore` then `RunPrepared`, which only does the
provider's `initialize`, the input copy, `_start` and `finalize`.

Microseconds per invocation including the restore, medians of 1500. Every result was checked
against wasmtime's before it was timed. This is the saved run in `bench/results/prepared-results.md`.

| case | scratch | full `Run`, restored | **pre-initialized, restored** | split (restore + call) | wasmtime warm |
|---|---|---:|---:|---|---:|
| echo-small | 12 MiB | 259 | **121** | 80 + 41 | 31 |
| echo-small | 57 MiB | 685 | **533** | 486 + 45 | 31 |
| echo-64k | 12 MiB | 327 | **190** | 77 + 112 | 48 |
| echo-64k | 57 MiB | 738 | **603** | 486 + 116 | 48 |
| cart-2 | 12 MiB | 252 | **110** | 78 + 32 | 28 |
| cart-2 | 57 MiB | 657 | **492** | 455 + 36 | 28 |
| cart-100 | 12 MiB | 256 | **117** | 77 + 40 | 31 |
| cart-100 | 57 MiB | 645 | **486** | 441 + 44 | 31 |
| log | 12 MiB | 250 | **109** | 77 + 31 | 26 |
| log | 57 MiB | 640 | **502** | 465 + 36 | 26 |
| panic | 12 MiB | 259 | **115** | 78 + 36 | 47 |
| panic | 57 MiB | 633 | **495** | 453 + 40 | 47 |

- **At 12 MiB scratch a restored call is 2.1 to 2.3x faster** for the small inputs (109 to 121 us
  instead of 250 to 259 us), and 1.7x for the 64 KiB input (190 vs 327 us). That is under wasmtime
  cold (180 to 280 us). The call part drops from about 180 us to 31 to 41 us (112 us for 64 KiB):
  the clear is gone. What is left is the restore itself, which is the scratch zeroing.
- **At 57 MiB scratch it helps by only 1.2 to 1.3x** (for example 685 to 533 us), because the
  restore (441 to 486 us) dominates. Pre-initialization and a small scratch have to go together.
- It is still 2.4 to 4x wasmtime warm (26 to 48 us) at this scratch size. The next section shows where that
  goes, and what a smaller scratch does.
- Run-to-run variation is up to about 10% (the table above is the saved run; an earlier run gave
  284 / 119 us for echo-small at 12 MiB).

**Isolation, tested** (`leak-probe` is a function that traps if its own memory already holds what a
previous run stored):

| | result |
|---|---|
| full `Run` twice on one sandbox, no restore | both clean: it re-instantiates and clears, so it is safe even when reused |
| `RunPrepared` twice, **no restore** | **second run traps: state leaks from the first run into the second** |
| `RunPrepared`, restore before each of 200 calls | all 200 clean |
| alternating a 14 B and a 64 KiB input, 200 restored calls | each equal to wasmtime's |
| `log` (stateful provider), 200 restored calls | identical logs every time |

So the pre-initialized path moves isolation from "the runtime clears memory" to "the sandbox is
restored before every call". It is only safe if that restore is never skipped and is complete.
An earlier check with the `log` function showed no leak without a restore, but `log` keeps no
state of its own, so it was not evidence of anything; `leak-probe` is.

**What is and is not a copy-on-write primitive here** (checked in the Hyperlight 0.20 source and
by measurement):

- `map_file_cow` and `map_region` give the guest a **read-only** mapping (the host creates it
  read-only; writable mappings are not implemented). "CoW" there refers to snapshot behavior. They
  cannot back writable linear memory, so they do not help with this cost.
- **Snapshot restore behaves lazily.** With a static array in the guest image, restore time stayed
  at 44 to 54 us whether the snapshot held 64 KiB or 4 MiB of state, and the state came back every
  time. I did not determine the mechanism (lazy page restore vs something else), only that the
  cost does not grow with the amount of state.
- **Restore of the scratch is the remaining cost.** HVF can only zero it in place, so it grows
  with scratch size (about 8 us per MiB). The OS-level demand-zero primitive that would avoid
  that, `MemoryResetStrategy::Discard` (`MADV_DONTNEED`), exists on Linux/KVM only; not measured
  here. Hyperlight's third reset path, replacing the scratch allocation, is used internally when
  the scratch size changes but cannot be selected for an equal-size restore.
- Static arrays in the guest image are demand-backed from scratch like heap memory (a 2 MiB array
  aborted a default 400 KiB scratch when fully touched), and creation time grows with their size
  (0.33 ms at 1 MiB, 4.9 ms at 33 MiB). They survive snapshot/restore. This prototype keeps the
  arena on the heap instead; the heap is also restored.
- Not tried: a guest-side demand-zero scheme using page faults, and instrumenting stores to track
  dirty pages. Both are real engineering projects.

**Caveats.** A prototype: `rt_prepare` and `rt_run_prepared` duplicate about 40 lines of `rt_run`
to leave the verified path untouched. The prepared path reorders instantiation (the function is
instantiated before the provider's `initialize`), which is fine for these functions but would
break one whose instantiation calls into the provider. It is macOS/HVF only, one thread, and the
12 MiB scratch is the smallest I tried, not a tuned minimum.

## Why is it still slower than wasmtime, and how far does a smaller scratch go?

The instruction count is not the problem. Per phase (`bench/src/bin/prepared_profile.rs`, ARM counter inside the
guest, `bench/results/prepared-profile-results.txt`), a pre-initialized restored call with a 12 MiB scratch:

| `echo-small`, microseconds | |
|---|---:|
| restore (host side: reset 12 MiB of scratch, remap the snapshot) | **77** |
| call minus time in the guest (VM entry/exit, argument and result transfer, first-touch faults) | **22** |
| provider `initialize` | 6 |
| run the function (`_start`) | 7 |
| copy input, finalize, result views | about 0 |
| **total** | **113** |

Everything the guest executes (provider `initialize`, the function, finalize, building the result)
takes 8 to 13 us. Run on its own, with a warm cache, the function takes 1 to 2.3 us against wasmtime's
1.6 to 3.4 us, so the lifted code does execute faster than wasmtime's, as expected. The time goes to
the host resetting memory and to crossing the VM boundary.

**Restore is the biggest part, and it scales with scratch size at about 6.7 us per MiB** with almost
no fixed cost. 12 MiB was far more than this function touches. Sweeping the scratch and the
transfer-buffer size (`bench/src/bin/scratch_sweep.rs`, `bench/results/scratch-sweep-results.md`), microseconds per
restored call, results identical in every row that ran:

| scratch | transfer buffer | restore | call | **total** (`echo-small`) | **total** (`cart-100`) |
|---:|---:|---:|---:|---:|---:|
| 12 MiB | 1 MiB | 78 | 38 | 116 | 115 |
| 6 MiB | 256 KiB | 40 | 37 | 77 | 75 |
| 4 MiB | 64 KiB | 27 | 34 | 60 | 62 |
| **3 MiB** | 64 KiB | 20 | 34 | **54** | **53** |
| 2.5 MiB and below | 64 KiB | | | fails: out of physical memory | fails |

With a 3 MiB scratch the pre-initialized restored call is 53 to 54 us, about **1.9x wasmtime warm**
(28 to 31 us) and about a quarter of wasmtime cold (180 to 280 us). The 7 and 8 MiB rows with 1 MiB
buffers fail because the two transfer pools take 6 MiB and leave too little for the 2.2 MiB of
touched arena.

What stays: the call part (about 34 us) does not shrink with scratch. About 8 to 13 us of it is
guest execution (about 6 us of that is provider `initialize`, and `_start` takes 7 us here against
2.3 us when warm, which looks like cold caches and first use of restored pages). About 22 us is
entry/exit, transfer and page effects: the same measure was 3.9 us for a reused call that was never
restored, so roughly 18 us is specific to being right after a restore. I inferred that from the
difference and did not measure what it consists of.

**Costs and limits of the 3 MiB configuration**
- It only works while a function touches little memory. The two 17-page memories are already
  2.2 MiB; any function that grows its memory by more than a few hundred KiB aborts the guest
  ("Out of physical memory") instead of getting a clean `memory.grow` result. That is the scratch
  vs cap trade-off from before, now at its extreme.
- 64 KiB buffers with 48 pages per direction allow transfers up to about 128 KiB (the 64 KiB input
  worked). Larger inputs need bigger pools, which cost restore time at about 6.7 us per MiB per
  direction.
- All of this is for the pre-initialized path, so it carries the restore-before-every-call contract.
- It is still not a like-for-like comparison with wasmtime warm: there is no hypervisor boundary in
  that number.

## Getting the warm path to wasmtime's level: reset only what changed (`bench/src/bin/warm.rs`)

The warm path is a reused sandbox. Its 50 us was 41 us of clearing two 1.1 MiB memories plus
re-instantiation, and almost none of it was running the function. With no re-instantiation and no
clearing at all, a call takes **3 to 6 us** (the floor; unsafe, because state leaks). So about 25 us
of budget remained for a correct reset. A reset that copies back only the pages a call actually
changed fits easily.

**How it works** (`rt/rt-dirty.h`, `rt/patch_dirty.py`, `rt_prepare_warm` / `rt_run_warm`):
1. A build-time patch of the generated C marks the 4 KiB pages touched by every store and
   bulk-memory write: the body of `DEFINE_STORE` (all store variants go through it) plus
   `memory_fill`, `memory_copy` and `memory_init`. The patcher fails closed: any of those not
   matching exactly once, or atomic stores appearing, stops the build.
2. After instantiation, `InitWarm` saves a pristine copy of each memory, each table, and both
   instance structs (which hold the globals, memory sizes and data-segment flags).
3. Each `RunWarm` first copies back only the dirty pages, restores the tables and structs, clears
   the marks, and then runs. No host-side restore is involved.
4. Memory that grew is not copied back: its size is restored, and `memory.grow` zeroes new pages.

**Speed**, median microseconds per call on a reused sandbox, no host restore, all results
checked against wasmtime (`bench/results/warm-results.md`):

| case | full `Run`, reused | **`RunWarm`** | floor (no reset, unsafe) | wasmtime warm |
|---|---:|---:|---:|---:|
| echo-small | 50 | **10** | 4 | 31 |
| cart-2 | 50 | **8** | 5 | 28 |
| cart-100 | 52 | **11** | 6 | 29 |
| log | 47 | **6** | 3 | 24 |
| panic | 48 | **8** | 4 | 44 |
| echo-64k | 92 | **49** | 40 | 45 |

For the small cases the warm path is **2.8 to 5x faster than wasmtime warm** (6 to 11 us against 24 to
44 us), and about 5x faster than the full `Run` it replaces. For the 64 KiB input it is level with
wasmtime (49 vs 45 us): moving 64 KiB in and out costs about 40 us in the floor itself. The reset
costs roughly 3 to 6 us on top of the floor; that is inferred from the difference, not timed
separately.

**What was tested before any timing was reported** (the program refuses to print speeds if any
check fails):
- 400 calls per example on one sandbox, alternating inputs, every result equal to wasmtime's.
- `leak-probe` (traps if its memory still holds a previous run's data): 300 calls, all clean.
  **Negative control**: the same image with the dirty marking disabled fails on the second call
  (the provider breaks on stale state), so the test can fail.
- `table-leak` (a function that writes its table): with no reset the second call traps; with a
  reset that restored tables only when a page was marked dirty (my first version) it **still
  leaked**; with tables always restored, 300 calls are clean. I found that gap by reviewing my own
  design, since table writes are not memory stores, and fixed it before reporting.
- 13 growth, bulk-memory and trap guests run 40 times each on one sandbox: memory growth and
  re-growth zeroing, growth to the full cap, bulk-memory bounds, stack overflow, recursion,
  division by zero, indirect-call mismatch. Each behaves as it does in a fresh process.

**What this changes and what it costs**
- **The isolation model is weaker than a host restore.** The reset is software running inside the
  same VM. A bug in the lifted code, the patch or the reset can leak between calls, and a
  compromised guest can skip the reset. Use it only for repeated calls of the **same function for
  the same tenant**; never reuse a sandbox across tenants. The host restore (54 us with a small
  scratch) remains the strong option.
- **Its completeness is only as good as the write paths it hooks.** The tests show no leak for the
  cases above; they do not prove there is no other write path. A different wasm2c version could
  change the generated code, which is why the patcher refuses anything unexpected.
- **The store marking costs something on compute-heavy functions.** I did not measure it
  separately; the examples are small. It adds a few instructions to every store.
- **Scratch must back the touched memory and the pristine copies** (about 2.2 MiB more), and
  growing memory past what scratch backs still aborts the guest, as before. The warm image reserves
  a 65 MiB arena (virtual).
- **wasmtime warm here is the default configuration**: a new store and instances per call, no
  pooling allocator and no instance reuse. A tuned wasmtime could be faster, and I did not try.
  Both numbers give instance-level isolation between calls, which is the fair comparison.

## Code and data separation (code protection for the warm path)

The lifted wasm code is native code in the guest image, and linear memory holds only data, so code
and data are already separate. The question was whether the code is actually read-only in the VM,
since the warm reset only restores linear memory, tables and instance structs.

**Measured (probe guest, then the real image):** Hyperlight maps the whole guest image (code,
read-only data, data) as copy-on-write pages. A write to the guest's own code or to a non-`mut`
`static` does not fault: it silently gets a private writable copy. A host restore discards that copy,
but the warm path never restores, so tampering would persist into later calls. The heap was already
not executable: running an instruction written to the heap faulted.

**Fix:** `Init` and `InitWarm` now call `protect_image()` in the guest
(`hyperlight/function-guest/src/main.rs`). It uses the guest paging API
(`hyperlight_guest::paging::modify_mapping`) to rewrite the pages from the linker's
`__executable_start` to `etext` as plain read-only, executable pages, then invalidates the TLB.
It fails closed if it finds nothing to change.

**Tested** (`bench/src/bin/warm.rs`): writing to own code or to read-only data succeeds without
`Init` (the control) and aborts the guest after `InitWarm`. 100 `RunWarm` calls on a protected
image still match wasmtime. The protection also survived a snapshot and restore in the probe.
Writable data (`static mut`) still works.

**Limits:** aarch64 only so far (`protect_image` is a no-op on x86_64). The full `Run` path does not
call it, which is fine there because the host restore discards any tampering. Writable statics in
the guest image are not reset by the warm path; the lifted function and provider keep their state
in linear memory and the instance structs, which are reset, but any other writable static in the
runtime is outside the reset.

## Host-only isolation: where the floor is (`experiments/probe/host/src/bin/floor.rs`, `faults.rs`)

The host restore does not rely on the guest. Checked in the Hyperlight 0.20 source: snapshot memory is
mapped into the VM read and execute only at stage 2, so the guest cannot write it; all mutable state
lands in scratch, which the host zeroes on every restore. A write to the image or snapshot gets a
copy-on-write page in scratch, which the next restore wipes.

**Floor with no lifted code** (the probe guest's trivial `Add`), medians of 3000, microseconds:

| scratch | `Add` reused | restore | `Add` right after restore | restore + `Add` |
|---:|---:|---:|---:|---:|
| 400 KiB | 3.2 | 3.9 | 24.1 | 28.0 |
| 1 MiB | 3.1 | 7.6 | 22.0 | 29.6 |
| 4 MiB | 3.0 | 26.5 | 22.1 | 48.6 |
| 12 MiB | 3.0 | 76.9 | 22.8 | 99.7 |

**Cost per page written after a restore**: 0.67 us (slope over 0 to 256 pages written by a guest memset;
the same call with no restore costs about 0.07 us per page). The intercept, with no pages written by
the function, is 22.4 us.

So a host-isolated call on this stack costs at least about 26 us (restore of a minimal scratch plus
22 us) before any function code, roughly wasmtime warm (28 to 31 us). Two costs set that floor:
1. **Restore zeroes all of scratch** (about 6.7 to 7.6 us per MiB), regardless of what was touched.
2. **Every page written after a restore takes a fault** (0.67 us each). The fixed 22 us would match
   about 33 pages of Hyperlight's own call path faulting in; that count is inferred from the slope,
   not counted.

Neither is in our code. Beating wasmtime with a host-only reset needs a different restore:
- materialize the small writable working set eagerly, with the host copying the snapshot's
  non-zero pages into already-mapped scratch pages, instead of a guest fault per page (a 4 KiB copy
  should be well under 0.67 us; estimate, not measured); and
- zero only what was touched, which needs hypervisor dirty logging. KVM has it (dirty log or dirty
  ring; hardware-assisted on Intel with PML). I know of no HVF equivalent. Linux `Discard`
  (`MADV_DONTNEED`) is a partial step.
Both are changes to Hyperlight, not to the lifted runtime.

## Host-isolated calls at wasmtime speed: the Hyperlight fork (`bench/src/bin/minimal.rs`)

The design is in `docs/design.md`, sections 6 to 8. In short: the fork
(`vendor/hyperlight-host`) keeps a host copy of scratch taken after `Init` (the golden image),
write-protects scratch at stage 2 so it learns which pages each call writes, copies back only
those pages, and resets the vCPU in place. Nothing in the guest takes part.

Per call: `fork_restore_golden` then `RunPrepared(input)`, including moving the input in and the
whole result out. Before timing, `minimal` runs the `leak-probe` and `table-leak` isolation checks
(each with a no-reset control) and compares every case with wasmtime. 3,000 timed calls per case,
medians in microseconds. Raw output: `bench/results/minimal-results.md`.

| case | wasmtime warm | upstream restore (pre-initialized, 12 MiB) | **fork** | split (restore + call) | hot pages (16 KiB) |
|---|---:|---:|---:|---|---:|
| echo-small | 30 | 106 | **19** | 7.1 + 12.2 | 22 |
| cart-2 | 27 | 101 | **17** | 5.9 + 10.8 | 16 |
| cart-100 | 29 | 109 | **21** | 7.7 + 13.6 | 24 |
| log | 24 | 98 | **16** | 6.0 + 9.5 | 16 |
| panic | 44 | 105 | **18** | 7.0 + 11.0 | 22 |
| echo-64k | 45 | 183 | **77** | 15.5 + 60.4 | 56 |

Protection faults during the timed calls: 0 in every case (the hot set had already learned every
page these inputs write). Across runs echo-64k measured 73 to 77 us.

How it got there, echo-small:

| step | us | where |
|---|---:|---|
| upstream restore + full `Run`, 12 MiB | 261 | `bench/results/results.md` |
| pre-initialized (`Init` + snapshot + `RunPrepared`) | 121 | `bench/results/prepared-results.md` |
| same, 3 MiB scratch, 64 KiB buffers | 54 | `bench/results/scratch-sweep-results.md` |
| fork: in-place vCPU reset, golden image, stage-2 protection | 30 | first fork run |
| + host-write tracking, fault-learned hot set, automatic promotion | 26 | |
| + `PrefaultMemories(4)` before capture | 19 to 20 | `bench/results/minimal-results.md` |

Findings along the way (details in `docs/notes.md`):

- **vCPU destroy and recreate cost about 12 us** per upstream restore; the in-place reset costs
  about 2 us.
- **Unmodified Hyperlight 0.20 leaked FP/SIMD registers across restores** (FPCR and Q registers;
  found with `experiments/probe` `regleak`). Fixed in patch 0001.
- **The TLB flush is cheap** (0.5 to 1 us, `bench/src/bin/tlbcost.rs`), and skipping it would be
  unsafe.
- **Attribution** (`bench/src/bin/attrib.rs`): for echo-64k, a golden restore without the vCPU
  reset cost 93 us, and the same with no page copy at all cost 48 us. The page copy itself is
  about 15 us, so the copy-back made the guest's own work slower too. `phases.rs` (guest-side
  timers) showed the cause: after a restore the guest took page faults in its own page tables
  for every arena page a memory grew into. `PrefaultMemories` maps those pages before the capture.
- **Remaining echo-64k gap**: its 56 hot pages are mostly the 64 KB input and output passing
  through about eight buffers, each written on every call and copied back on every restore. The
  benchmark also moves the 64 KB output back to the host, which the wasmtime loop does not read.

### The byte-exact invariant (`bench/src/bin/verify.rs`)

With `HL_FORK_TEST_VERIFY=1` (set by the program), the fork compares all of scratch with the
golden image after every restore and counts differing pages. 400 restores each for echo, cart,
log and panic, alternating inputs:

| mode | result |
|---|---|
| normal | 0 of 1,600 restores differ |
| `HL_FORK_TEST_NO_HOST_DIRTY=1` (host writes not put back) | every restore differs: invariant broken |
| `HL_FORK_TEST_SKIP_FAULTED=1 HL_FORK_AUTOPROMOTE=0` (guest writes through the protection not put back) | invariant broken |

### Trivial guest call (`experiments/probe` `golden`)

Restore plus the probe guest's `Add`, medians of 3,000, microseconds, with `GOLDEN_PROTECT=1
HL_FORK_VCPU_RESET=inplace`:

| scratch | upstream restore + `Add` | golden restore | `Add` after it | **golden restore + `Add`** | `Add` reused, no reset |
|---:|---:|---:|---:|---:|---:|
| 400 KiB | 15.3 | 3.7 | 7.8 | **11.5** | 3.9 |
| 1 MiB | 19.0 | 3.6 | 7.8 | **11.4** | 3.9 |
| 4 MiB | 38.1 | 3.5 | 7.8 | **11.4** | 4.0 |

The golden restore does not grow with scratch size. Upstream restore here already uses the
in-place vCPU reset (the environment variable applies to both).

## Programs and the images they need

All run from `bench/` with `cargo run --release --bin <name>` (or `cargo run --release` for
`main.rs`). Images are built with `hyperlight/build_function.sh`; the variables below are its
environment. "Small" means `HL_SCRATCH_MIB=12`. `leak-probe` and `table-leak` also need
`HL_LIFTED_DIR=$PWD/out/tests/<name>` (after `rt/tests/build_guests.sh`).

| program | what it measures | images |
|---|---|---|
| `main.rs` | wasmtime cold and warm, VM cold, restored and reused | `out/hl` (default), `out/hl-small` |
| `profile` | phases of a reused and a restored full `Run` | `out/hl-profile` (`FN_PROFILE=1`) |
| `prepared` | pre-initialized path and its isolation tests | `out/hl-small` (with `leak-probe`), `out/hl` |
| `prepared_profile` | phases of a pre-initialized restored call | `out/hl-profile-small` (`FN_PROFILE=1`, small) |
| `scratch_sweep` | restore cost against scratch and buffer size | `out/hl-small` |
| `warm` | guest-side reset (`RunWarm`), its tests and controls | `out/hl-warm` (`HL_WARM=1`), `out/hl-warm-tests` (`HL_WARM=1`, test guests), `out/hl-warm-nodirty` (`HL_WARM=1 HL_NO_DIRTY=1`), `out/hl-warm-profile`, `out/hl-warm-tablectl`, `out/hl-small` |
| `warm_floor` | reused call with no reset | `out/hl-small` |
| `minimal` | **the fork: isolation checks and results** | `out/hl-small` (echo, cart, log, panic, leak-probe, table-leak) |
| `verify` | the fork: byte-exact restore and its controls | `out/hl-small` |
| `attrib`, `tlbcost` | the fork: what a restore costs, part by part | `out/hl-small` |
| `phases` | the fork: guest-side phases after a golden restore | `out/hl-profile-small` |

`out/hl-warm-tablectl` is the first, flawed version of the warm reset (tables restored only when a
page was dirty). The current source no longer builds it; it is kept only to reproduce that
finding.

The probe programs (`experiments/probe/host`, `cargo run --release --bin <name>`) use
`/tmp/probe-wx.elf`, which is the release build of `experiments/probe/guest`
(`RUSTUP_TOOLCHAIN=1.94.1 cargo hyperlight build --release`, then copy
`target/aarch64-hyperlight-none/release/probe-guest`). `basemem`, `mini` and `prefill` use
`/tmp/probe-arena-<MiB>.elf`, the same guest built with `ARENA_MIB=<MiB>`.
