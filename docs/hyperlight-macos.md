# Hyperlight on macOS: setup and measurements (task 8.1)

Verified on an Apple M5, macOS 26.6.2 (`kern.hv_support: 1`), 2026-12-15.
Everything below was run, not read from docs, unless marked "docs only". Paths are relative
to the repository root.

- `experiments/hello/`: the project `cargo hyperlight new` generates, fixed to build and run here.
- `experiments/probe/`: a guest and host that measure the things the design depends on.
- `hyperlight/function-guest/`, `hyperlight/runner/`, `hyperlight/build_function.sh`, `hyperlight/build_tests.sh`: the lifted Shopify
  Function running in a micro VM (tasks 8.2 to 8.4). See the last section.

## Versions that work together

| Piece | Version | Notes |
|---|---|---|
| hyperlight-host / hyperlight-guest-bin | 0.20.0 | latest published. 0.16 (the `cargo hyperlight new` template) has no `hvf` feature. |
| cargo-hyperlight | 0.1.16 | `cargo install --locked cargo-hyperlight` |
| Guest Rust toolchain | **1.94.1** | stable 1.100.1 fails: "could not find specification for target". |
| Host Rust toolchain | stable (1.100.1) | host crate needs 1.95+. |
| LLVM | 23.1.7 (`brew install llvm`) | keg-only: put `/opt/homebrew/opt/llvm/bin` on `PATH` and set `LIBCLANG_PATH=/opt/homebrew/opt/llvm/lib`. |
| Guest target | `aarch64-hyperlight-none` | the cargo-hyperlight README name. The `cargo hyperlight new` host template uses `aarch64-unknown-hyperlight`, which is the name for newer toolchains, and is wrong here. |

## Building and running

```sh
export PATH="/opt/homebrew/opt/llvm/bin:$PATH" LIBCLANG_PATH=/opt/homebrew/opt/llvm/lib
cd experiments/hello/guest && RUSTUP_TOOLCHAIN=1.94.1 cargo hyperlight build --release
cd ../host && cargo run --release        # the runner signs the binary, see below
```

Things that had to be fixed or worked around:

1. **Host features.** `hyperlight-host`'s default features include `kvm` and
   `mshv3`, which do not compile on macOS. Use
   `default-features = false, features = ["hvf"]`.
2. **Entitlement.** Without `com.apple.security.hypervisor` the host fails with
   `HvfError(0xfae94007)` (HV_DENIED). `experiments/hello/host/sign-and-run.sh` is a cargo runner
   (`.cargo/config.toml`) that ad-hoc signs the binary with
   `experiments/hello/host/hypervisor.entitlements` before running it. A production host needs
   this entitlement in its own signing.
3. **bindgen / syn 3.** A fresh dependency resolve picks `syn 3`, which breaks
   `bindgen 0.73.x` (its `prettyplease` feature is built on syn 2; bindgen
   allows `syn >=2,<4`). `vendor/bindgen` is a copy of bindgen 0.73.2
   with the requirement tightened to `syn = "2"`, wired in with `[patch.crates-io]`.
   This is a workaround for an upstream packaging problem and should be dropped
   when bindgen or hyperlight-libc fixes it.
4. **API drift.** 0.20 deprecates `UninitializedSandbox` and `MultiUseSandbox`:
   use `SandboxBuilder::from_file(path).host_function(name, f).build()?`, which
   returns a `Sandbox` with `call`, `snapshot` and `restore`.

## What the probe measured (`experiments/probe/`, release builds)

Guest functions: `Add`, `Len(Vec<u8>)`, `Echo`, `Make(n) -> Vec<u8>`,
`Alloc(kib)`, `Recurse(n)`, and `CAdd` (C compiled into the guest).

**Latency**

| Operation | Result |
|---|---|
| `SandboxBuilder::build()` of a 462 KB guest, default config | median 250 to 380 us |
| `call("Add", ...)` | median 3 to 5 us, max 46 us over 2000 calls |
| `snapshot()` | 47 us (1 MiB scratch) to 205 us (64 MiB) |

**Snapshot restore against scratch size** (HVF zeroes scratch in place;
`MemoryResetStrategy::Discard` is not supported on HVF):

| Scratch | Restore (median of 20) |
|---|---|
| default (400 KiB) | 3 us |
| 1 MiB | 6 us |
| 4 MiB | 22 us |
| 16 MiB | 98 us |
| 32 MiB | 231 us |
| 64 MiB | 573 us |

Restore cost is the same whether the guest dirtied memory or not, and grows
about linearly with scratch size. A fresh `build()` (about 0.3 ms) costs about
the same as restoring a 32 MiB scratch.

**Memory.** Scratch backs both the guest heap and the guest stack (default
`0x64000` = 400 KiB, set with `scratch_size`). Usable heap is most of it:

| Scratch | Largest `Alloc` that worked |
|---|---|
| default 400 KiB | 128 KiB (256 KiB aborts: "Out of physical memory") |
| 4 MiB | 2 MiB |
| 64 MiB | at least 48 MiB (largest tried) |

The stack grows into the same scratch. With 528-byte frames, recursion worked
to about 100 frames (default scratch), 3200 (4 MiB) and 51200 (64 MiB), and
failed with a clean guest abort, not host corruption.

**Argument and return size.** Data moves through host-to-guest (H2G) and
guest-to-host (G2H) buffer pools. Limits come from buffer size, pool pages
(4 KiB each) and the virtqueue length together; a call needs (buffers + 1 spare)
x buffer size of pool.

| Config | Largest argument that worked | Largest return that worked |
|---|---|---|
| defaults (4 KiB buffers) | 16 KiB | 16 KiB (64 KiB aborts the guest) |
| 4 KiB buffers, 4400 pool pages | 64 KiB (256 KiB failed with the pool as the stated reason; the default queue length of 32 descriptors is the likely cause, not tested) | 64 KiB |
| 1 MiB buffers, 4400 pool pages | 4 MiB (16 MiB needs more pages) | 16 MiB (largest tried) |

With 1 MiB buffers: a 1 MiB argument took 0.41 ms, 4 MiB took 1.8 ms; a 16 MiB
return took 6.6 ms.

**C in the guest.** A C file compiled by `build.rs` with the `cc` crate links
into the guest and runs correctly in the VM (it called `memcpy`, `memset` and
used floating point). Hyperlight provides a libc (picolibc, `hyperlight-libc`);
the freestanding runtime from task 5 does not need it.

## Docs only (not run)

- `map_file_cow(path, guest_base)` and `map_region` map host memory or a file
  into the guest read-only (writable mappings are not implemented). Mapping
  clears the sandbox's stored snapshot, and `snapshot()` drops mapped regions.
  So per-invocation zero-copy input by mapping is awkward. Passing the input as
  a `Vec<u8>` argument costs 0.4 ms per MiB, which is likely acceptable.
- `SandboxBuilder::from_snapshot(Arc<Snapshot>)` creates a sandbox from a
  snapshot. Not measured.

## Not verified

- Linux (KVM) behavior. `Discard` reset is supported there and should make
  restore much cheaper for large scratch, but nothing here ran on Linux.
- x86_64 guests. Hyperlight's x86_64 target assumes only SSE2.
- Concurrency, many sandboxes at once, and memory use per sandbox.
- The guest ELF being shared read-only between sandboxes.

---

# The lifted function in a micro VM (tasks 8.2 to 8.4)

```sh
(cd hyperlight/runner && ./build.sh)          # builds and signs the host runner (once)
harness/build.sh                             # lifted C for the examples
hyperlight/build_function.sh echo            # -> out/hl/echo/guest.elf and guest.elf.cfg
hyperlight/runner/target/release/hl-runner out/hl/echo/guest.elf in.msgpack out.msgpack logs.txt
.venv/bin/python harness/run_tests.py hl-both   # all 31 cases, VM vs wasmtime
```

- `hyperlight/function-guest/` is a Rust guest crate. Its `build.rs` compiles the lifted provider,
  the lifted function, `rt/run.c`, `rt/wasm-rt-fs.c` and `rt/setjmp-asm.c` with `cc`,
  against the shim headers in `rt/include` (hyperlight's own libc supplies `memcpy` and
  friends). It exposes one guest function, `Run(input: Vec<u8>) -> Vec<u8>`.
- The result is a header (trap, error, status length, output length, log length, all
  little-endian) followed by the status text, the output and the logs. The host checks
  every length against the number of bytes returned before using any of them.
- `hyperlight/runner/` (`hl-runner`) has the same command line and status line as the other backends.
  Sizes come from `guest.elf.cfg`, written by `build_function.sh`.

## Parameters (`build_function.sh`, all environment variables)

| Variable | Default | Meaning |
|---|---|---|
| `RT_MAX_MEMORY_PAGES` | 256 | cap on each linear memory (64 KiB pages). Baked into the image. Must be at least 17 for the current provider and examples (`error=memory_limit` below that). |
| `RT_CALL_DEPTH` | 500 | call depth limit in the lifted code |
| `HL_MAX_IO_MIB` | 4 | largest input or output the host will transfer |
| `HL_IO_BUFFER_MIB` | 1 | transfer buffer size |
| `HL_SCRATCH_MARGIN_MIB` | 2 x max io + 4 | scratch beyond arena + pools: input copy, result copy, stack |
| `HL_SCRATCH_MIB` | derived | explicit scratch size (see the trade-off below) |
| `HL_OUT`, `HL_TARGET_DIR`, `HL_LIFTED_DIR` | | where images and cargo output go, and where the lifted C is |
| `HL_WARM=1` | 0 | warm path: patches a copy of the generated C so every memory write marks its page (`rt/patch_dirty.py`), builds with `RT_WARM`, and enables `InitWarm` / `RunWarm`. `HL_NO_DIRTY=1` additionally disables the marking, as a negative control for tests only |
| `FN_PROFILE=1` | 0 | adds a `RunProfile` guest function with per-phase cycle counts (used by `bench/src/bin/profile.rs`) |

The arena is `2 x cap x 64 KiB + 1 MiB` (the guest's memory and the provider's memory
each reserve their cap). The default scratch is `arena + 2 x pool + margin`.

| Cap | Arena | Scratch (derived) | `create_us` (typ.) | `call_us` for echo |
|---|---|---|---|---|
| 16 pages | 3 MiB | 27 MiB | 800 | fails: `error=memory_limit` (initial memory is 17 pages) |
| 64 pages | 9 MiB | 33 MiB | 850 | about 400 |
| **256 pages (default)** | 33 MiB | 57 MiB | 880 | about 400 |
| 512 pages | 65 MiB | 89 MiB | 890 | about 400 |

Creation time is flat across these sizes (the first sandbox in a process is slower,
1 to 3.5 ms). The ~400 us call is mostly first-touch of the guest's and provider's
17-page memories in a fresh sandbox, not the cap.

## Scratch: what is charged and when (measured)

- **Minimum:** Hyperlight refuses to create a sandbox unless
  `scratch >= 2 x pool bytes + 96 KiB` (`MemoryRequestTooSmall`). Both transfer pools
  count. A pool must also hold (largest transfer in buffers) + 1 spare buffer.
- **Arena pages are charged when touched.** A 33 MiB arena was allocated and `echo` ran
  in a 12 MiB scratch. The guest heap is reserved address space.
- **So a smaller scratch works until a function grows its memory beyond what scratch can
  back.** Then the guest aborts with `Out of physical memory` instead of `memory.grow`
  failing cleanly. Measured with a guest that grows to the full 256-page cap
  (`grow-to-cap`): it runs with scratch of 57, 40 and 30 MiB and aborts at 20 and 14 MiB.
  Growing 16 MiB took about 3 ms.
- **The derived default backs the whole cap**, so the cap is a clean limit. Override with
  `HL_SCRATCH_MIB` for a smaller sandbox if you accept that a function that grows past it
  aborts (the sandbox is lost, nothing else is affected).

## Results

- All 31 cases from the Rust integration tests run in the VM and are identical to
  wasmtime in output bytes, log bytes and trap class (`run_tests.py hl-both`). That includes
  `panic`, whose trap unwinds inside the guest and whose logs are still returned.
- 27 of the 31 behavior guests in `rt/tests` pass in the VM
  (`RT_BACKEND=hl run_rt_tests.py`, after `hyperlight/build_tests.sh`): every trap class,
  bulk-memory bounds, memory growth including to the cap, recursion depth and a
  large-frame stack overflow. The 4 skipped need process-level knobs (repeat runs, a
  smaller arena, a dirty arena), which a VM does not expose.
- The 4 policy differences from wasmtime are unchanged (call depth, the memory cap,
  initial memory over the cap).

## Not verified (additions)

- Reusing one sandbox across invocations in the runner. Every `hl-runner` call creates a
  fresh sandbox, so state reuse, snapshot/restore of this image and the real cost of a
  warm invocation are not measured yet (task 9).
- That nothing leaks between invocations when a sandbox is reused (task 10).
- Timing under load, and Linux/KVM, as before.

## Pre-initialized path (prototype)

Every image also exports `Init()` and `RunPrepared(input)` next to `Run(input)`. `Init` allocates
the arena and instantiates the provider and the function once; take a snapshot after it, then per
call `restore` and `RunPrepared`. **`RunPrepared` is only correct if the sandbox is restored
before every call** (a function's memory otherwise persists into the next call; see `leak-probe`).
Results and the isolation tests are in `docs/benchmarks.md`. `Run` is unchanged and safe to call
repeatedly without a reset.

## Warm path (prototype)

Images built with `HL_WARM=1` support `InitWarm()` once, then any number of `RunWarm(input)` calls on
the same sandbox with no host restore: each call first resets, in the guest, whatever the previous
call changed (dirty 4 KiB pages copied back from a pristine copy, plus tables and instance structs).
It makes a reused sandbox 6 to 11 us per call. It is a software reset inside the VM, so use it for
repeated calls of one function for one tenant only. Details and tests: `docs/benchmarks.md`.
