# Benchmark: lifted function in Hyperlight vs wasmtime
host: Apple M5, macOS (HVF). Release build. One process, same input bytes for every backend.
iteration counts x3. Times are per invocation, microseconds.

### echo-small (input 14 B)
| mode                                         | median us |    p90 us |    p99 us |    min us | median split                   |
|----------------------------------------------|-----------|-----------|-----------|-----------|--------------------------------|
| wasmtime, cold (load module + instantiate)   |       233 |       250 |       447 |       215 |                                |
| wasmtime, warm (module loaded)               |        30 |        35 |        43 |        27 |                                |
| hyperlight, cold (57 MiB scratch)            |       699 |       751 |       982 |       648 | create 330, call 343           |
| hyperlight, restored (57 MiB scratch)        |       635 |       700 |       941 |       584 | restore 446, call 188          |
| hyperlight, cold (12 MiB scratch)            |       622 |       669 |       754 |       573 | create 272, call 341           |
| hyperlight, restored (12 MiB scratch)        |       261 |       276 |       321 |       243 | restore 74, call 186           |
| hyperlight, reused, NO reset (57 MiB)        |        50 |        56 |        63 |        49 |                                |

### echo-64k (input 65538 B)
| mode                                         | median us |    p90 us |    p99 us |    min us | median split                   |
|----------------------------------------------|-----------|-----------|-----------|-----------|--------------------------------|
| wasmtime, cold (load module + instantiate)   |       281 |       298 |       324 |       259 |                                |
| wasmtime, warm (module loaded)               |        50 |        58 |        77 |        43 |                                |
| hyperlight, cold (57 MiB scratch)            |       844 |       928 |      1638 |       763 | create 336, call 481           |
| hyperlight, restored (57 MiB scratch)        |       708 |       757 |       823 |       640 | restore 453, call 254          |
| hyperlight, cold (12 MiB scratch)            |       737 |       838 |      2393 |       685 | create 279, call 448           |
| hyperlight, restored (12 MiB scratch)        |       321 |       336 |       435 |       309 | restore 70, call 249           |
| hyperlight, reused, NO reset (57 MiB)        |        94 |       100 |       114 |        92 |                                |

### cart-2 (input 176 B)
| mode                                         | median us |    p90 us |    p99 us |    min us | median split                   |
|----------------------------------------------|-----------|-----------|-----------|-----------|--------------------------------|
| wasmtime, cold (load module + instantiate)   |       206 |       235 |       384 |       187 |                                |
| wasmtime, warm (module loaded)               |        28 |        32 |        47 |        25 |                                |
| hyperlight, cold (57 MiB scratch)            |       669 |       712 |       791 |       626 | create 320, call 324           |
| hyperlight, restored (57 MiB scratch)        |       638 |       686 |       745 |       573 | restore 454, call 182          |
| hyperlight, cold (12 MiB scratch)            |       590 |       623 |       688 |       557 | create 263, call 319           |
| hyperlight, restored (12 MiB scratch)        |       251 |       290 |       581 |       233 | restore 72, call 177           |
| hyperlight, reused, NO reset (57 MiB)        |        48 |        52 |        58 |        47 |                                |

### cart-100 (input 8301 B)
| mode                                         | median us |    p90 us |    p99 us |    min us | median split                   |
|----------------------------------------------|-----------|-----------|-----------|-----------|--------------------------------|
| wasmtime, cold (load module + instantiate)   |       218 |       235 |       270 |       191 |                                |
| wasmtime, warm (module loaded)               |        29 |        32 |        38 |        27 |                                |
| hyperlight, cold (57 MiB scratch)            |       684 |       712 |       767 |       638 | create 319, call 339           |
| hyperlight, restored (57 MiB scratch)        |       653 |       702 |       815 |       576 | restore 461, call 190          |
| hyperlight, cold (12 MiB scratch)            |       608 |       642 |       692 |       572 | create 264, call 336           |
| hyperlight, restored (12 MiB scratch)        |       264 |       296 |       470 |       242 | restore 74, call 189           |
| hyperlight, reused, NO reset (57 MiB)        |        52 |        52 |        58 |        50 |                                |

### log (input 0 B)
| mode                                         | median us |    p90 us |    p99 us |    min us | median split                   |
|----------------------------------------------|-----------|-----------|-----------|-----------|--------------------------------|
| wasmtime, cold (load module + instantiate)   |       179 |       251 |      1291 |       157 |                                |
| wasmtime, warm (module loaded)               |        27 |        31 |        55 |        24 |                                |
| hyperlight, cold (57 MiB scratch)            |       669 |       739 |      2261 |       600 | create 313, call 330           |
| hyperlight, restored (57 MiB scratch)        |       642 |       696 |       858 |       570 | restore 460, call 182          |
| hyperlight, cold (12 MiB scratch)            |       565 |       603 |       667 |       533 | create 240, call 316           |
| hyperlight, restored (12 MiB scratch)        |       246 |       257 |       275 |       233 | restore 72, call 173           |
| hyperlight, reused, NO reset (57 MiB)        |        47 |        50 |        56 |        46 |                                |

### panic (input 0 B)
| mode                                         | median us |    p90 us |    p99 us |    min us | median split                   |
|----------------------------------------------|-----------|-----------|-----------|-----------|--------------------------------|
| wasmtime, cold (load module + instantiate)   |       211 |       255 |       395 |       173 |                                |
| wasmtime, warm (module loaded)               |        46 |        69 |       202 |        34 |                                |
| hyperlight, cold (57 MiB scratch)            |       668 |       721 |       903 |       619 | create 307, call 338           |
| hyperlight, restored (57 MiB scratch)        |       658 |       723 |       947 |       583 | restore 468, call 190          |
| hyperlight, cold (12 MiB scratch)            |       588 |       652 |      1305 |       542 | create 249, call 330           |
| hyperlight, restored (12 MiB scratch)        |       252 |       263 |       278 |       244 | restore 72, call 179           |
| hyperlight, reused, NO reset (57 MiB)        |        48 |        52 |        58 |        48 |                                |
