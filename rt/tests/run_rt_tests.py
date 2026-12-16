#!/usr/bin/env python3
"""Runs the test guests (rt/tests/guests.py) on the freestanding runtime and on
wasmtime, and checks each against its expected outcome.

  build:   rt/tests/build_guests.sh   (DEPTH=<n> to change the call depth limit)
  run:     .venv/bin/python rt/tests/run_rt_tests.py

  RT_BACKEND=hl runs the lifted side inside a Hyperlight micro VM instead of the hosted
  process (build the images first: see hyperlight/build_tests.sh). Guests that depend on
  process-level knobs (RT_REPEAT, RT_ARENA_*) are skipped there.

Outcome strings: "0" (ran to completion), a trap class ("unreachable", "oob",
"exhaustion", ...), or "error:<name>" (runtime failure, freestanding runtime only).
"""
import json
import os
import re
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
EXP = os.path.abspath(os.path.join(HERE, "..", ".."))
OUT = os.path.join(EXP, os.environ.get("TESTS_DIR", "out/tests"))
BASELINE = os.path.join(EXP, "baseline", "target", "release", "baseline")
PROVIDER = os.path.join(EXP, "..", "shopify-function-wasm-api", "target", "wasm32-unknown-unknown",
                        "release", "shopify_function_provider.wasm")
DEPTH = int(os.environ.get("DEPTH", "500"))
BACKEND = os.environ.get("RT_BACKEND", "hosted")
HL_RUNNER = os.path.join(EXP, "hyperlight", "runner", "target", "release", "hl-runner")
HL_TESTS = os.path.join(EXP, os.environ.get("HL_TESTS_DIR", "out/hl-tests"))

manifest = json.load(open(os.path.join(OUT, "manifest.json")))


def outcome(line):
    m = re.match(r"(trap|error)=(\S+)", line)
    if not m:
        return f"?{line}"
    kind, val = m.groups()
    if kind == "error":
        return f"error:{val}"
    return "0" if val == "0" else val


def run_lifted(name, env):
    with tempfile.TemporaryDirectory() as d:
        i, o, l = (os.path.join(d, n) for n in "iol")
        open(i, "wb").write(b"")
        if BACKEND == "hl":
            cmd = [HL_RUNNER, os.path.join(HL_TESTS, name, "guest.elf"), i, o, l]
        else:
            cmd = [os.path.join(OUT, name, "harness"), i, o, l]
        p = subprocess.run(cmd, capture_output=True, text=True, env={**os.environ, **env}, timeout=60)
        lines = [outcome(x) for x in p.stdout.strip().splitlines()]
        return lines, p.returncode, p.stderr.strip()


def run_wasmtime(name):
    with tempfile.TemporaryDirectory() as d:
        i, o, l = (os.path.join(d, n) for n in "iol")
        open(i, "wb").write(b"")
        p = subprocess.run([BASELINE, os.path.join(OUT, name, "merged.wasm"), PROVIDER, i, o, l],
                           capture_output=True, text=True, timeout=60)
        return outcome(p.stdout.strip()), p.stderr.strip()


def expected_lifted(g):
    if g["lifted"] != "depth":
        return g["lifted"]
    n = g["depth"]
    if n <= DEPTH - 10:
        return "0"
    if n >= DEPTH + 10:
        return "exhaustion"
    return None  # too close to the limit to call


print(f"lifted side: {BACKEND}; call depth limit baked into the lifted build: {DEPTH}\n")
print(f"{'guest':26} {'lifted':>22} {'wasmtime':>14}  result")
passed = failed = 0
diverge = []
skipped = []
for name, g in manifest.items():
    if BACKEND == "hl" and g["env"]:
        skipped.append(name)
        continue
    want_l, want_w = expected_lifted(g), g["wasmtime"]
    got_l, rc, err = run_lifted(name, g["env"])
    got_w, _ = run_wasmtime(name)
    reps = int(g["env"].get("RT_REPEAT", "1"))
    ok_l = want_l is None or (len(got_l) == reps and all(x == want_l for x in got_l))
    ok_w = got_w == want_w
    shown_l = got_l[0] if len(set(got_l)) == 1 and got_l else ",".join(got_l)
    if reps > 1 and ok_l:
        shown_l += f" x{reps}"
    status = "ok" if ok_l and ok_w else "FAIL"
    if status == "ok":
        passed += 1
    else:
        failed += 1
    note = ""
    if want_l is not None and want_l != want_w:
        note = "  (intended difference)"
        diverge.append((name, want_l, want_w, g["note"]))
    elif want_l is None:
        note = "  (lifted not asserted: too close to the limit)"
    print(f"{name:26} {shown_l:>22} {got_w:>14}  {status}{note}")
    if status == "FAIL":
        print(f"    expected lifted={want_l} wasmtime={want_w}; got lifted={got_l} wasmtime={got_w} {err}")

print(f"\n{passed} passed, {failed} failed")
if skipped:
    print(f"skipped in the VM (need process-level knobs): {', '.join(skipped)}")
if diverge:
    print("\nIntended differences between the freestanding runtime and wasmtime:")
    for name, l, w, note in diverge:
        print(f"  {name}: lifted={l} wasmtime={w}. {note}")
sys.exit(1 if failed else 0)
