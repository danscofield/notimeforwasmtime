#!/usr/bin/env python3
"""Test guests for the freestanding runtime (task 5).

Each guest has the shape of a trampolined module (imports the provider's memory,
exports `_start` and its own `memory`), so the same harness runs it and wasmtime
runs it against the real provider.

Writes out/tests/<name>/guest.wat for every guest and prints the manifest
(name -> expectations) as JSON, which run_rt_tests.py reads.

Expectations: "0" = runs to completion, otherwise the trap class.
  lifted   what the freestanding runtime must do
  wasmtime what wasmtime does
When they differ it is a deliberate policy difference, explained in `note`.
"""
import json
import os
import sys

HEAD = '''(module
  (import "shopify_function_v2" "memory" (memory $prov 1))
  (memory $own (export "memory") {mem})
'''

GUESTS = {}


def guest(name, body, lifted="0", wasmtime=None, mem="1", note="", env=None, depth=None):
    GUESTS[name] = {
        "wat": HEAD.format(mem=mem) + body + ")\n",
        "lifted": lifted,
        "wasmtime": wasmtime if wasmtime is not None else lifted,
        "note": note,
        "env": env or {},
        "depth": depth,  # (n) recursion depth, for expectations that depend on DEPTH
    }


def start(body):
    return f'  (func (export "_start") {body})\n'


# --- traps: same class on both engines ---
guest("unreachable", start("unreachable"), "unreachable")
guest("div-zero", start("(drop (i32.div_u (i32.const 1) (i32.const 0)))"), "div_by_zero")
guest("int-overflow",
      start("(drop (i32.div_s (i32.const -2147483648) (i32.const -1)))"), "int_overflow")
guest("bad-trunc", start("(drop (i32.trunc_f64_s (f64.const nan)))"), "invalid_conversion")
guest("oob-load", start("(drop (i32.load $own (i32.const -16)))"), "oob")
guest("oob-store-edge", start("(i32.store $own (i32.const 65534) (i32.const 1))"), "oob")
guest("oob-bulk-fill", start("(memory.fill $own (i32.const 65000) (i32.const 0) (i32.const 1000))"), "oob")
guest("oob-bulk-copy", start("(memory.copy $own $own (i32.const 0) (i32.const 65000) (i32.const 1000))"), "oob")
guest("call-indirect-bad-index",
      '  (table 2 funcref)\n  (func $f)\n  (type $t (func))\n'
      + start("(call_indirect (type $t) (i32.const 5))"), "call_indirect")
guest("call-indirect-null",
      '  (table 2 funcref)\n  (type $t (func))\n'
      + start("(call_indirect (type $t) (i32.const 0))"), "call_indirect")
guest("call-indirect-bad-sig",
      '  (table 2 funcref)\n  (elem (i32.const 0) $f)\n  (func $f (param i32))\n  (type $t (func))\n'
      + start("(call_indirect (type $t) (i32.const 0))"), "call_indirect")

# --- stack depth ---
REC = '''  (func $f (param i32)
    local.get 0
    i32.eqz
    if
    else
      local.get 0
      i32.const 1
      i32.sub
      call $f
    end)
'''
guest("stack-overflow", '  (func $f (call $f))\n' + start("(call $f)"), "exhaustion")
for n in (100, 400, 1000, 5000, 50000):
    guest(f"recurse-{n}", REC + start(f"(call $f (i32.const {n}))"), "depth", "0" if n < 20000 else "exhaustion",
          depth=n,
          note="lifted traps at WASM_RT_MAX_CALL_STACK_DEPTH frames, wasmtime at its stack size")

def fat_recursion(n_locals):
    """Infinite recursion where n_locals i64 values (a chain of multiplications the
    compiler cannot fold) stay live across the call, so each native frame is large."""
    decls = " ".join("(local $l%d i64)" % k for k in range(n_locals))
    sets = ["      (local.set $l0 (i64.add (i64.extend_i32_u (local.get $n)) (i64.const 1)))"]
    for k in range(1, n_locals):
        sets.append("      (local.set $l%d (i64.add (i64.mul (local.get $l%d) "
                    "(i64.add (i64.extend_i32_u (local.get $n)) (i64.const %d))) (i64.const %d)))"
                    % (k, k - 1, k + 2, k))
    total = "(i64.const 0)"
    for k in range(n_locals):
        total = "(i64.xor %s (local.get $l%d))" % (total, k)
    return f"""  (func $f (param $n i32) (result i64)
    {decls}
{chr(10).join(sets)}
    (i64.add {total} (call $f (i32.add (local.get $n) (i32.const 1)))))
"""


guest("fat-overflow", fat_recursion(100) + start("(drop (call $f (i32.const 0)))"), "exhaustion",
      note="large frames: the depth limit must fit the native stack (see stack_budget.sh)")

# --- memory ---
guest("initial-zero",
      start("(if (i32.load $own (i32.const 1000)) (then unreachable))"), "0",
      note="own memory starts zeroed even if the arena held garbage")
guest("grow-ok",
      start("""(if (i32.ne (memory.grow $own (i32.const 1)) (i32.const 1)) (then unreachable))
      (i32.store $own (i32.const 65536) (i32.const 7))
      (if (i32.ne (i32.load $own (i32.const 65536)) (i32.const 7)) (then unreachable))
      (if (i32.ne (memory.size $own) (i32.const 2)) (then unreachable))"""), "0")
guest("grow-zero",
      start("""(drop (memory.grow $own (i32.const 4)))
      (if (i32.load $own (i32.const 65536)) (then unreachable))
      (if (i32.load $own (i32.const 327676)) (then unreachable))"""), "0",
      note="new pages read as zero even if the arena held garbage")
guest("grow-then-oob",
      start("""(drop (memory.grow $own (i32.const 1)))
      (drop (i32.load $own (i32.const 131072)))"""), "oob")
guest("grow-huge-fails",
      start("(if (i32.ne (memory.grow $own (i32.const 70000)) (i32.const -1)) (then unreachable))"), "0",
      note="beyond 65536 pages fails on every engine")
guest("grow-to-cap",
      start("""(if (i32.ne (memory.grow $own (i32.const 255)) (i32.const 1)) (then unreachable))
      (i32.store $own (i32.const 16777212) (i32.const 77))
      (if (i32.ne (i32.load $own (i32.const 16777212)) (i32.const 77)) (then unreachable))"""), "0",
      note="uses the whole 256-page cap: needs a scratch that backs the arena (hyperlight/README.md)")
guest("leak-probe",
      start("""(if (i32.load $own (i32.const 1000)) (then unreachable))
      (i32.store $own (i32.const 1000) (i32.const 7))"""), "0",
      note="traps if memory still holds what a previous run stored: detects state leaking between runs")
guest("table-leak",
      """  (table $t 2 funcref)
  (func $f)
  (elem declare func $f)
""" + start("""(if (i32.eqz (ref.is_null (table.get $t (i32.const 1)))) (then unreachable))
      (table.set $t (i32.const 1) (ref.func $f))"""), "0",
      note="traps if its table still holds what a previous run stored (table writes are not memory writes)")
guest("grow-zero-delta",
      start("(if (i32.ne (memory.grow $own (i32.const 0)) (i32.const 1)) (then unreachable))"), "0")
guest("grow-over-limit",
      start("(if (i32.eq (memory.grow $own (i32.const 300)) (i32.const -1)) (then unreachable))"),
      "unreachable", "0",
      note="policy: lifted caps memory at RT_MAX_MEMORY_PAGES (256), wasmtime allows it")
guest("initial-over-limit", start("nop"), "error:memory_limit", "0", mem="300",
      note="policy: lifted refuses an initial memory above the cap (admission rejects it first)")

# --- runtime behavior, driven by the environment ---
guest("trap-repeat", start("unreachable"), "unreachable", env={"RT_REPEAT": "3"},
      note="three runs in one process give the same result: state is reset after a trap")
guest("ok-repeat", start("nop"), "0", env={"RT_REPEAT": "3"})
guest("arena-exhausted", start("nop"), "error:arena_exhausted", "0",
      env={"RT_ARENA_BYTES": "1000000"},
      note="policy: lifted fails cleanly if the arena is too small")
guest("dirty-arena-zero",
      start("""(if (i32.load $own (i32.const 1000)) (then unreachable))
      (drop (memory.grow $own (i32.const 2)))
      (if (i32.load $own (i32.const 65540)) (then unreachable))"""), "0",
      env={"RT_ARENA_FILL": "0xAA"},
      note="arena prefilled with 0xAA before each run")

if __name__ == "__main__":
    out = sys.argv[1]
    for name, g in GUESTS.items():
        d = os.path.join(out, name)
        os.makedirs(d, exist_ok=True)
        with open(os.path.join(d, "guest.wat"), "w") as f:
            f.write(g["wat"])
    manifest = {k: {kk: vv for kk, vv in v.items() if kk != "wat"} for k, v in GUESTS.items()}
    with open(os.path.join(out, "manifest.json"), "w") as f:
        json.dump(manifest, f, indent=1)
    print(f"{len(GUESTS)} guests")
