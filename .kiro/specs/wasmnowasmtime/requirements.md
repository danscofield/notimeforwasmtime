# Requirements: wasmnowasmtime, lifted Shopify Function execution in a Hyperlight micro VM

## Introduction

Shopify Functions are wasm modules that talk to a provider through the
`shopify_function_v2` API (19 imports, see
`../shopify-function-wasm-api/api/src/shopify_function.wat`). Today they run on
wasmtime. This feature runs them inside a Hyperlight micro VM with hypervisor
isolation. Instead of embedding wasmtime in the guest, the function wasm and the
provider are lifted ahead of time to native code (via `wasm2c` to C) and linked
with a thin freestanding runtime.

The design is in `design.md` (spec view) and `docs/design.md` (full design,
rationale and measurements). The experiments behind every decision are in
`docs/notes.md`. Paths in this spec are relative to the repository root.

### Assumptions

- The VM is the isolation boundary. The wasm sandbox is not relied on once the
  code is lifted.
- The provider runs inside the VM. Only the input and the result cross the
  boundary.
- The input to the pipeline is the trampolined module, as used in production
  today (decided). The trampoline and the production artifact shape are
  unchanged. The `.wasm` is the source of truth. Native artifacts are derived
  and are produced only by a trusted build step.
- A lifted artifact is never accepted from a tenant.
- The reset between invocations is the host's job. Code inside the guest,
  including the lifted runtime, is treated as untrusted for that purpose
  (decided).
- Exact parity with wasmtime's fuel counts is NOT required. The guest needs a
  deterministic out-of-fuel mechanism with a similar effect (see Requirement 6).
- Matching the production stack limit in bytes is NOT required (decided). A
  call-depth limit is enough.

## Requirements

### Requirement 1: Admission of function modules

**User story:** As the platform operator, I want to reject modules outside the
supported contract, so that only well-formed Functions reach the lifting step.

#### Acceptance criteria

1. WHEN a trampolined `.wasm` module is submitted THEN the system SHALL
   validate it with an explicit feature allowlist of `sign-extension`,
   `saturating-float-to-int`, `bulk-memory` and `multi-memory` (on top of the
   wasm 1.0 core), and reject modules that need any other proposal. The
   allowlist was measured on the trampolined examples; `reference-types` is
   not needed after trampolining.
2. WHEN a module imports anything other than the provider's memory
   (`shopify_function_v2` `memory`) and functions that the provider exports
   under `shopify_function_v2` (the `_shopify_function_*` set, including
   `_shopify_function_alloc` and `_shopify_function_input_get_utf8_str_addr`)
   THEN the system SHALL reject it. Import and export types SHALL match the
   provider's.
3. WHEN a module exports anything other than `_start`, `main` and `memory`
   THEN the system SHALL reject it. (`main` is exported by the current
   examples.) The module SHALL export `_start` as a function of type
   `() -> ()`, and an exported `memory` SHALL be the module's own memory, not
   the imported provider memory.
4. IF a module defines more than one memory of its own, imports a memory other
   than the provider's, or defines more than one table THEN the system SHALL
   reject it. Imported tables, globals and tags, 64-bit or shared memories and
   tables, and tables with a non-funcref element type SHALL also be rejected.
5. WHEN a module exceeds the configured limits for size, initial memory,
   maximum memory, function count or table size THEN the system SHALL reject it.
6. WHEN a module is rejected THEN the system SHALL return a specific reason.

Status: met by `admit/` (task 4). The limits are placeholders, and admission is
not yet wired into the build (task 7).

### Requirement 2: Lifting and compilation

**User story:** As the platform operator, I want a reproducible, trusted build
step that turns a validated module into a native artifact, so that the VM never
compiles or loads untrusted code.

#### Acceptance criteria

1. WHEN a validated module is submitted THEN the system SHALL lift it to C (or
   LLVM IR) and compile it for the guest target with explicit memory bounds
   checks.
2. The generated code SHALL NOT depend on `mmap`, signals or an OS.
3. The build SHALL be deterministic: the same `.wasm` and toolchain version
   SHALL produce byte-identical artifacts.
4. The artifact SHALL record the toolchain versions and the source `.wasm`
   hash.
5. IF lifting or compilation fails THEN the system SHALL report the failure and
   produce no artifact.

Status: 2.1 and 2.2 met (tasks 3, 5, 8). 2.3 to 2.5 open (task 7).

### Requirement 3: Function behavior parity

**User story:** As a Function author, I want identical results to the current
wasmtime execution, so that moving to the micro VM does not change behavior.

#### Acceptance criteria

1. WHEN a module is run with an input THEN the system SHALL produce the same
   msgpack output bytes as the existing wasmtime harness, for every case in
   `integration_tests/tests/integration_test.rs`.
2. WHEN a module logs THEN the system SHALL produce the same log bytes,
   including the two-part ring-buffer behavior of `finalize`.
3. WHEN a module traps (including `panic`) THEN the system SHALL report a trap
   status and SHALL still return the logs written before the trap.
4. WHEN the same module is run twice with the same input THEN the output, logs
   and fuel count SHALL be identical.

Status: 3.1 to 3.3 met on all 31 cases natively, in the freestanding build and
in the VM (`harness/run_tests.py both` and `hl-both`), and on every timed call
of the benchmarks. 3.4 met for output and logs; fuel waits for task 6.

### Requirement 4: VM boundary

**User story:** As the platform operator, I want the host-guest interface to be
small and bounded, so that its attack surface is minimal.

#### Acceptance criteria

1. The host-guest interface SHALL consist of: the input buffer, the output
   buffer, the log buffer and a status code. The provider API calls SHALL NOT
   cross the VM boundary.
2. WHEN the input is larger than the configured input limit THEN the host SHALL
   reject the invocation before starting the VM.
3. WHEN an invocation finishes THEN the host SHALL use the output and logs only
   after the guest call has returned (they arrive as the call's return value),
   copy them out, and then validate them.
4. The host SHALL validate the lengths in the guest's result header against the
   size of the returned data and the configured limits, and SHALL treat an
   out-of-range value as a failure.
5. WHEN the output is not well-formed msgpack THEN the host SHALL treat the
   invocation as failed.
6. WHEN the output or logs exceed their configured limits THEN the host SHALL
   truncate or fail according to a configured policy.

Status: 4.1, 4.3 and 4.4 met (`hyperlight/runner`, `bench`). 4.2, 4.5 and 4.6
open (task 9).

### Requirement 5: Isolation between invocations

**User story:** As a merchant, I want no data to leak between invocations or
tenants.

#### Acceptance criteria

1. WHEN an invocation finishes THEN the system SHALL restore the guest to a
   clean pre-input state before the next invocation, or destroy the VM.
2. A restored state SHALL NOT contain any data from a previous invocation, in
   memory or in vCPU registers (including FP/SIMD registers).
3. A read-only artifact MAY be shared between VMs. No writable memory SHALL be
   shared between tenants.
4. The host SHALL enforce a wall-clock timeout independent of fuel.
5. The guest SHALL NOT have access to files, network, clock or randomness.
6. The reset SHALL be performed and enforced by the host. Its completeness
   SHALL NOT depend on any code running inside the guest. Guest behavior MAY
   affect the cost of the reset.
7. The isolation tests SHALL include a negative control for each mechanism
   they test (a run with the mechanism disabled that the test detects).
8. The clean pre-input state MAY be produced by host-chosen calls into the
   guest (instantiation, prefaulting) before any tenant input, and SHALL then
   be fixed for the life of the sandbox.

Status: 5.1, 5.2, 5.6, 5.7 and 5.8 met by the golden-image restore in
`vendor/hyperlight-host` (task 14): `bench minimal` (stateful leak guests) and
`bench verify` (byte-exact restore of all guest-writable memory), each with
negative controls, and the register checks in `experiments/probe` `golden`.
5.2 required fixing an FP/SIMD register leak in upstream Hyperlight. 5.3 holds
by construction (one sandbox per process) and is not tested across VMs. 5.4
open (task 9). 5.5 is NOT fully met: no host functions are registered, so there
is no file, network or randomness access, but the guest can read the ARM
virtual counter (`cntvct_el0`; the profiling build uses it). Trapping or
offsetting it is open.

### Requirement 6: Resource limits

**User story:** As the platform operator, I want bounded resource use per
invocation.

#### Acceptance criteria

1. WHEN a guest exceeds its instruction budget THEN execution SHALL stop with a
   fuel-exhausted status.
2. WHEN a guest exceeds the call-stack depth limit THEN execution SHALL trap
   with a stack-overflow status.
3. WHEN a guest tries to grow memory beyond its limit THEN `memory.grow` SHALL
   fail as defined by the wasm spec.
4. The instruction budget SHALL be deterministic: the same module and input
   SHALL consume the same amount of fuel on every run.
5. The fuel counts need not equal wasmtime's. The design SHALL document the
   cost model, and the project SHALL report the ratio to wasmtime's counts for
   each example, as information only.
6. A budget SHALL be chosen so that no example or representative real Function
   exhausts it, and a non-terminating loop does exhaust it.
7. The memory cap, call depth, transfer sizes and scratch size SHALL be build
   parameters.

Status: 6.2, 6.3 and 6.7 met (tasks 5 and 8). 6.3 holds while the scratch backs
the cap; with a smaller scratch, growth past it aborts the guest instead.
6.1 and 6.4 to 6.6 open (task 6).

### Requirement 7: Measurement

**User story:** As the engineer evaluating this approach, I want numbers, so
that the decision is based on data.

#### Acceptance criteria

1. The project SHALL report, for each example module, the artifact size, the
   per-invocation latency and the instruction count, for the wasmtime baseline
   and for the lifted build.
2. The project SHALL report cold-load and snapshot-restore cost separately
   from execution cost.
3. Results SHALL be reproducible from a single documented command.
4. Every timed result SHALL first be checked against wasmtime's output, logs and
   trap class, and a benchmark SHALL refuse to report timings if a check fails.

Status: latency, cold, restore and reuse costs reported in `docs/benchmarks.md`;
each benchmark is one `cargo run` command and checks results first (7.2 to 7.4).
Artifact sizes and instruction counts are partial, and there is no Linux
measurement (task 12).

### Requirement 8: Performance parity with wasmtime

**User story:** As the platform operator, I want hypervisor isolation without
paying more per invocation than wasmtime costs today, so that the stronger
boundary does not cost latency.

#### Acceptance criteria

1. For each benchmark case, the median latency of a host-isolated invocation
   SHALL be equal to or lower than the median latency of wasmtime warm on the
   same machine, in the same process, with the same input bytes.
2. "Host-isolated invocation" SHALL include the full reset to the clean state
   (Requirement 5), moving the input into the guest, running the function and
   moving the whole result out.
3. "wasmtime warm" SHALL be: modules already compiled; per invocation a new
   store, the provider and the function instantiated, the input written, `_start`
   and `finalize` run; fuel metering on; the wasmtime version the API repo uses.
4. The benchmark SHALL report the reset cost and the call cost separately.
5. The reset cost SHALL NOT grow with guest memory that the invocation does not
   touch.
6. The benchmark cases SHALL include small inputs (under 10 KB) and a 64 KB
   input.

Status: met for echo-small, cart-2, cart-100, log and panic (16 to 21 us
against 24 to 44 us). NOT met for echo-64k (77 us against 45 us); the cause is
known (design, "Performance") and the fix is open (task 15). 8.5 met: restore
plus a trivial call costs 11.2 to 11.7 us from 400 KiB to 4 MiB of scratch.
Measured on macOS/HVF only. The lifted build has no fuel metering yet, so the
comparison must be re-run after task 6.

## Out of scope

- Changes to the Shopify Function API contract or the provider's semantics.
- Production deployment, scheduling and fleet management of VMs.
- Wasm proposals beyond the allowlist in Requirement 1.
- Side-channel (Spectre-class) mitigation beyond what the hypervisor provides,
  including microarchitectural state that the reset does not cover.
- Matching wasmtime's fuel counts exactly, or the production stack size in bytes.
