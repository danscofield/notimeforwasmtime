#!/usr/bin/env python3
"""Runs the cases from
shopify-function-wasm-api/integration_tests/tests/integration_test.rs against

  lifted    the wasm2c build (harness/build.sh)
  wasmtime  the wasmtime baseline (baseline/, cargo build --release)
  both      lifted and wasmtime, and requires identical output bytes, logs and trap class
  hl        the lifted function inside a Hyperlight micro VM (hyperlight/build_function.sh,
            hyperlight/runner)
  hl-both   hl and wasmtime, compared as for `both`

Usage: run_tests.py [lifted|wasmtime|both|hl|hl-both]   (default: both)

Fuel is only reported by the wasmtime backend and is printed for information.
The targets in integration_test.rs were set with a different toolchain and some
fail in the repo's own harness here, so they are not asserted. The lifted build
has no fuel yet (task 6).
"""
import os
import re
import subprocess
import sys
import tempfile

import msgpack

HERE = os.path.dirname(os.path.abspath(__file__))
EXP = os.path.abspath(os.path.join(HERE, ".."))
BUILD = os.path.join(EXP, "out", "lifted")
# Which lifted build to test: out/lifted (hosted wasm-rt) or out/fs (freestanding runtime).
LIFTED_DIR = os.path.join(EXP, os.environ.get("LIFTED_DIR", "out/lifted"))
HL_RUNNER = os.path.join(EXP, "hyperlight", "runner", "target", "release", "hl-runner")
HL_DIR = os.path.join(EXP, os.environ.get("HL_DIR", "out/hl"))
BASELINE = os.path.join(EXP, "baseline", "target", "release", "baseline")
PROVIDER_WASM = os.path.join(
    EXP, "..", "shopify-function-wasm-api", "target", "wasm32-unknown-unknown", "release",
    "shopify_function_provider.wasm")

MODE = sys.argv[1] if len(sys.argv) > 1 else "both"
if MODE not in ("lifted", "wasmtime", "both", "hl", "hl-both"):
    sys.exit(__doc__)

passed = failed = 0
mismatches = []
fuel_log = []  # (case, fuel, target)


def _exec(backend, example, input_bytes):
    with tempfile.TemporaryDirectory() as d:
        inp, out, logs = (os.path.join(d, n) for n in ("in", "out", "logs"))
        with open(inp, "wb") as f:
            f.write(input_bytes)
        if backend == "lifted":
            cmd = [os.path.join(LIFTED_DIR, example, "harness"), inp, out, logs]
        elif backend == "hl":
            cmd = [HL_RUNNER, os.path.join(HL_DIR, example, "guest.elf"), inp, out, logs]
        else:
            cmd = [BASELINE, os.path.join(BUILD, example, "merged.wasm"), PROVIDER_WASM,
                   inp, out, logs]
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=60)
        if p.returncode != 0:
            raise RuntimeError(f"{backend} exit {p.returncode}: {p.stdout}{p.stderr}")
        with open(out, "rb") as f:
            output = f.read()
        with open(logs, "rb") as f:
            log_bytes = f.read()
        line = p.stdout.strip()
        fuel = re.search(r"fuel=(\d+)", line)
        return {
            "line": re.sub(r" fuel=.*$", "", line),
            "trap": line.split()[0],  # trap=0 or trap=<class>
            "output": output,
            "logs_bytes": log_bytes,
            "logs": log_bytes.decode("utf-8", errors="replace"),
            "fuel": int(fuel.group(1)) if fuel else None,
        }


def run(case, example, input_bytes):
    """Runs the selected backend(s). Returns the primary result."""
    backends = {"both": ["lifted", "wasmtime"], "hl-both": ["hl", "wasmtime"]}.get(MODE, [MODE])
    results = {b: _exec(b, example, input_bytes) for b in backends}
    if len(backends) == 2:
        a, b = results[backends[0]], results[backends[1]]
        diffs = [k for k in ("trap", "output", "logs_bytes") if a[k] != b[k]]
        if diffs:
            mismatches.append((case, diffs, a["trap"], b["trap"]))
    primary = results[backends[0]]
    if "wasmtime" in results:
        primary = dict(primary, fuel=results["wasmtime"]["fuel"])
    return primary


def _sorted(v):
    """serde_json::Value objects are BTreeMaps, so the Rust tests serialize keys in
    sorted order. Do the same so inputs are byte-identical to the Rust harness
    (key order changes the provider's lookup cost, and therefore fuel)."""
    if isinstance(v, dict):
        return {k: _sorted(v[k]) for k in sorted(v)}
    if isinstance(v, list):
        return [_sorted(x) for x in v]
    return v


def enc(v):
    return msgpack.packb(_sorted(v), use_bin_type=True)


def check(name, cond, detail=""):
    global passed, failed
    if cond:
        passed += 1
        print(f"PASS  {name}")
    else:
        failed += 1
        print(f"FAIL  {name} {detail}")


def check_fuel(name, fuel, target):
    """Informational only. The targets in integration_test.rs were set on CI with a
    different rustc, so several of them fail in the repo's own harness on this
    machine too (rustc 1.100.1). The baseline was checked to match the repo's
    harness exactly (see NOTES.md). Here we just record the numbers."""
    if fuel is None or target is None:
        return
    fuel_log.append((name, fuel, target))
    pct = (fuel - target) / target * 100
    print(f"INFO  {name}: wasmtime fuel {fuel} (repo target {target}, {pct:+.1f}%)")


def echo_case(name, value):
    try:
        r = run(name, "echo", enc(value))
        got = msgpack.unpackb(r["output"], raw=False, strict_map_key=False)
        check(name, r["trap"] == "trap=0" and got == value,
              f"line={r['line']!r} got={str(got)[:80]!r} want={str(value)[:80]!r}")
    except Exception as e:  # noqa: BLE001
        check(name, False, repr(e))


def cart(size, traverse_all):
    lines = [
        {
            "quantity": 1 if traverse_all else 2,
            "merchandise": {
                "id": f"gid://shopify/ProductVariant/{i + 1}",
                "title": f"Sample Product {i + 1}",
            },
        }
        for i in range(size)
    ]
    return {"cart": {"lines": lines}}


print(f"mode: {MODE}  lifted build: {os.path.relpath(LIFTED_DIR, EXP)}  vm images: {os.path.relpath(HL_DIR, EXP)}\n")

# echo
echo_case("echo bool true", True)
echo_case("echo bool false", False)
echo_case("echo null", None)
for i in [0, 1, -1, 2**31 - 1, -(2**31)]:
    echo_case(f"echo int {i}", i)
for f in [0.1, 1.1, -1.1, 1.7976931348623157e308, -1.7976931348623157e308]:
    echo_case(f"echo float {f}", f)
echo_case("echo utf8 string", "Hello, world!")
echo_case("echo object (interned)", {"foo": 1, "bar": 2})
echo_case("echo object (get_obj_prop)", {"abc": 1, "def": 2})
echo_case("echo object (get_at_index)", {"uvw": 1, "xyz": 2})
echo_case("echo array", [1, 2, 3])
echo_case("echo large string (65535)", "a" * 65535)

# cart checkout validation. Fuel targets are from integration_test.rs.
for label, size, trav, target in [("cart 2 lines, traverse all", 2, True, 9637),
                                  ("cart 100 lines, early exit", 100, False, 9017)]:
    try:
        r = run(label, "cart-checkout-validation-wasm-api", enc(cart(size, trav)))
        decoded = msgpack.unpackb(r["output"], raw=False, strict_map_key=False) if r["output"] else None
        check(f"{label} runs without trap", r["trap"] == "trap=0" and decoded is not None,
              f"line={r['line']!r}")
        print(f"      output: {str(decoded)[:100]}")
        check_fuel(label, r["fuel"], target)
    except Exception as e:  # noqa: BLE001
        check(label, False, repr(e))

# log
r = run("log", "log", b"")
check("log", r["trap"] == "trap=0" and r["logs"] == "Hi!\nHello\nHere's a third string\n✌️\n",
      f"line={r['line']!r} logs={r['logs']!r}")
check_fuel("log", r["fuel"], 466)

# log-len (the Rust test checks only fuel; we also check it runs)
for n, target in [(1, 744), (500, 2750), (1000, 4375), (5000, 17411), (10000, 33706),
                  (100000, 327055)]:
    r = run(f"log-len {n}", "log-len", enc(n))
    check(f"log-len {n} runs without trap", r["trap"] == "trap=0", f"line={r['line']!r}")
    check_fuel(f"log-len {n}", r["fuel"], target)

# log past capacity
r = run("log-past-capacity", "log-past-capacity", b"")
check("log-past-capacity", r["trap"] == "trap=0" and r["logs"] == "a" * 991 + "b" * 10,
      f"line={r['line']!r} len={len(r['logs'])}")
check_fuel("log-past-capacity", r["fuel"], 965)

# panic: expect an unreachable trap, logs preserved
r = run("panic", "panic", b"")
check("panic traps with unreachable", r["trap"] == "trap=unreachable", f"line={r['line']!r}")
check("panic logs preserved", r["logs"] == "panicked at api/examples/panic.rs:6:5:\nat the disco\n",
      f"logs={r['logs']!r}")

if MODE in ("both", "hl-both"):
    print("\nDifferential (%s vs wasmtime: trap class, output bytes, log bytes):" % ("hl" if MODE == "hl-both" else "lifted"))
    if mismatches:
        for case, diffs, a, b in mismatches:
            print(f"  MISMATCH {case}: {diffs} lifted={a} wasmtime={b}")
    else:
        print("  all cases identical")
    failed += len(mismatches)

print(f"\n{passed} passed, {failed} failed")
sys.exit(1 if failed else 0)
