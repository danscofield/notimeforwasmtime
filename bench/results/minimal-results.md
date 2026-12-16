## Isolation on this path (golden restore + stage-2 protection before every call)
- leak-probe: control without reset 0 then unreachable (leak detected: true); 300 restored calls all clean: true
- table-leak: control without reset 0 then unreachable (leak detected: true); 300 restored calls all clean: true

## Speed: median microseconds per isolated call (restore + call), 3000 calls
| case | wasmtime warm | Hyperlight restore (pre-initialized, 12 MiB) | **golden + stage-2 (this fork)** | split (restore + call) | hot pages (16 KiB) | protection faults |
|---|---:|---:|---:|---|---:|---:|
| echo-small | 30 | 106 | **19** | 7.1 + 12.2 | 22 | 0 |
| cart-2 | 27 | 101 | **17** | 5.9 + 10.8 | 16 | 0 |
| cart-100 | 29 | 109 | **21** | 7.7 + 13.6 | 24 | 0 |
| log | 24 | 98 | **16** | 6.0 + 9.5 | 16 | 0 |
| panic | 44 | 105 | **18** | 7.0 + 11.0 | 22 | 0 |
| echo-64k | 45 | 183 | **77** | 15.5 + 60.4 | 56 | 0 |
