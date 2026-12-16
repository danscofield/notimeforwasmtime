## 1. Correctness: RunWarm repeated on ONE sandbox, no host restore, results vs wasmtime
- echo: 400 calls alternating 2 input(s), 0 wrong
- cart-checkout-validation-wasm-api: 400 calls alternating 2 input(s), 0 wrong
- log: 400 calls alternating 1 input(s), 0 wrong
- panic: 400 calls alternating 1 input(s), 0 wrong

## 2. Isolation: `leak-probe` traps if its memory still holds what a previous run stored
- dirty-page reset ON,  300 RunWarm calls, no host restore: all clean = true
- NEGATIVE CONTROL, dirty marking OFF, calls 1-3 = ["0", "ERR runtime error: provider_trap", "ERR runtime error: provider_trap"] (the test can fail: yes)
- table-leak, NO reset (RunPrepared x3): ["0", "unreachable", "unreachable"]  <- the leak is real
- table-leak, reset that restores tables only when a page is marked dirty (old behavior), x3: ["0", "unreachable", "unreachable"]  <- still leaks
- table-leak, reset that always restores tables, 300 RunWarm calls: all clean = true
- write to own code        without Init (control): write succeeded       after InitWarm: BLOCKED (GuestAborted(15, "�Exception)
- write to read-only data  without Init (control): write succeeded       after InitWarm: BLOCKED (GuestAborted(15, "�Exception)
- protected image, 100 RunWarm calls still equal to wasmtime's: true

## 3. Memory growth, bulk memory and traps: each guest run 40 times on one sandbox, no host restore
- grow-zero              expected 0            -> 40/40 as expected
- grow-ok                expected 0            -> 40/40 as expected
- grow-to-cap            expected 0            -> 40/40 as expected
- initial-zero           expected 0            -> 40/40 as expected
- unreachable            expected unreachable  -> 40/40 as expected
- stack-overflow         expected exhaustion   -> 40/40 as expected
- fat-overflow           expected exhaustion   -> 40/40 as expected
- oob-bulk-fill          expected oob          -> 40/40 as expected
- oob-bulk-copy          expected oob          -> 40/40 as expected
- div-zero               expected div_by_zero  -> 40/40 as expected
- call-indirect-bad-sig  expected call_indirect -> 40/40 as expected
- recurse-400            expected 0            -> 40/40 as expected
- grow-then-oob          expected oob          -> 40/40 as expected

## 4. Speed: median microseconds per call, reused sandbox (no host restore)
| case | full `Run` reused (clears + instantiates) | **`RunWarm` (dirty-page reset)** | `RunPrepared` no reset (floor, unsafe) | wasmtime warm |
|---|---:|---:|---:|---:|
| echo-small | 50 | **10** | 3 | 29 |
| cart-2 | 48 | **8** | 5 | 26 |
| cart-100 | 51 | **11** | 6 | 29 |
| log | 48 | **6** | 3 | 24 |
| panic | 48 | **8** | 4 | 44 |
| echo-64k | 92 | **49** | 40 | 45 |
