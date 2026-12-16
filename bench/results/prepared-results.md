# Pre-initialized (snapshot after instantiate) vs full Run, both restored per call
Apple M5, HVF, microseconds per invocation (restore + call), medians of 1500; one process.

| case | scratch | full Run, restored | PRE-INITIALIZED, restored | split (restore + call) | wasmtime warm |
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

## Isolation checks (pre-initialized path, 12 MiB image)
- alternating a 14 B and a 64 KiB input for 200 restored calls, each equal to wasmtime's: yes
- `log` function (stateful logs in the provider), 200 restored calls, logs identical to wasmtime's every time: yes
- `log` with two RunPrepared calls and NO restore between them: first correct, second correct (this function keeps no state, so it proves nothing about safety; see leak-probe below)
- leak-probe, FULL Run twice on one sandbox with NO restore: first trap=0, second trap=0 (the full path re-instantiates and clears, so it is safe even without a reset)
- leak-probe, RunPrepared twice with NO restore: first trap=0, second trap=unreachable (state from the first run is visible to the second: it is NOT safe without a restore)
- leak-probe, RunPrepared with a restore before each of 200 calls: all ran clean (no leaked state): yes
