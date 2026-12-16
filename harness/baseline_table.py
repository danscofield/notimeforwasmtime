#!/usr/bin/env python3
"""Prints the wasmtime baseline table (task 2.2): sizes, fuel, guest time.
Time is instantiate + _start of the guest only (module compile excluded), median of N runs."""
import os, re, statistics, subprocess, sys, tempfile
sys.path.insert(0, os.path.dirname(__file__))
import msgpack

HERE = os.path.dirname(os.path.abspath(__file__)); EXP = os.path.abspath(os.path.join(HERE, ".."))
BUILD = os.path.join(EXP, "out", "lifted"); BASE = os.path.join(EXP, "baseline/target/release/baseline")
PROV = os.path.join(EXP, "../shopify-function-wasm-api/target/wasm32-unknown-unknown/release/shopify_function_provider.wasm")
N = int(os.environ.get("N", "21"))

def srt(v):
    return {k: srt(v[k]) for k in sorted(v)} if isinstance(v, dict) else [srt(x) for x in v] if isinstance(v, list) else v
def enc(v): return msgpack.packb(srt(v), use_bin_type=True)
def cart(n, trav):
    return {"cart": {"lines": [{"quantity": 1 if trav else 2, "merchandise": {
        "id": f"gid://shopify/ProductVariant/{i+1}", "title": f"Sample Product {i+1}"}} for i in range(n)]}}

CASES = [("echo", "echo", enc({"foo": 1, "bar": [1, 2, 3]})),
         ("cart-checkout-validation-wasm-api", "cart, 2 lines", enc(cart(2, True))),
         ("cart-checkout-validation-wasm-api", "cart, 100 lines", enc(cart(100, False))),
         ("log", "log", b""), ("log-len", "log-len 5000", enc(5000)),
         ("log-past-capacity", "log-past-capacity", b""), ("panic", "panic", b"")]

def run(ex, inp):
    with tempfile.TemporaryDirectory() as d:
        i, o, l = (os.path.join(d, n) for n in "iol")
        open(i, "wb").write(inp)
        out = subprocess.run([BASE, os.path.join(BUILD, ex, "merged.wasm"), PROV, i, o, l],
                             capture_output=True, text=True, check=True).stdout
        return int(re.search(r"fuel=(\d+)", out).group(1)), int(re.search(r"time_us=(\d+)", out).group(1))

print(f"provider.wasm: {os.path.getsize(PROV)} B")
print(f"{'case':22} {'merged.wasm':>11} {'input B':>8} {'fuel':>8} {'median us':>10} {'min us':>7}")
for ex, label, inp in CASES:
    runs = [run(ex, inp) for _ in range(N)]
    t = [r[1] for r in runs]
    print(f"{label:22} {os.path.getsize(os.path.join(BUILD, ex, 'merged.wasm')):>11} {len(inp):>8} "
          f"{runs[0][0]:>8} {statistics.median(t):>10.0f} {min(t):>7}")
