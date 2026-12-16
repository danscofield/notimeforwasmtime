
### echo-small (14 B): pre-initialized, restored per call (medians of 1200, microseconds)
| scratch | transfer buffer | pool pages | restore | call | total | result |
|---:|---:|---:|---:|---:|---:|---|
| 12 MiB | 1 MiB | 768 | 78 | 38 | **116** | same |
| 8 MiB | 1 MiB | 768 | | | | fails: Init: GuestAborted(13, "Out of physical memory") |
| 7 MiB | 1 MiB | 768 | | | | fails: Init: GuestAborted(13, "Out of physical memory") |
| 6 MiB | 256 KiB | 192 | 40 | 37 | **77** | same |
| 5 MiB | 256 KiB | 192 | 34 | 35 | **68** | same |
| 4 MiB | 256 KiB | 192 | 27 | 33 | **60** | same |
| 4 MiB | 64 KiB | 48 | 27 | 34 | **60** | same |
| 3 MiB | 64 KiB | 48 | 20 | 34 | **54** | same |
| 2.5 MiB | 64 KiB | 48 | | | | fails: Init: GuestAborted(13, "Out of physical memory") |
| 2 MiB | 64 KiB | 48 | | | | fails: Init: GuestAborted(13, "Out of physical memory") |

### cart-100 (8.3 KB): pre-initialized, restored per call (medians of 1200, microseconds)
| scratch | transfer buffer | pool pages | restore | call | total | result |
|---:|---:|---:|---:|---:|---:|---|
| 12 MiB | 1 MiB | 768 | 77 | 37 | **115** | same |
| 8 MiB | 1 MiB | 768 | | | | fails: Init: GuestAborted(13, "Out of physical memory") |
| 7 MiB | 1 MiB | 768 | | | | fails: Init: GuestAborted(13, "Out of physical memory") |
| 6 MiB | 256 KiB | 192 | 39 | 35 | **75** | same |
| 5 MiB | 256 KiB | 192 | 33 | 35 | **68** | same |
| 4 MiB | 256 KiB | 192 | 26 | 35 | **62** | same |
| 4 MiB | 64 KiB | 48 | 26 | 35 | **62** | same |
| 3 MiB | 64 KiB | 48 | 18 | 35 | **53** | same |
| 2.5 MiB | 64 KiB | 48 | | | | fails: Init: GuestAborted(13, "Out of physical memory") |
| 2 MiB | 64 KiB | 48 | | | | fails: Init: GuestAborted(13, "Out of physical memory") |

### echo-64k (64 KiB): pre-initialized, restored per call (medians of 1200, microseconds)
| scratch | transfer buffer | pool pages | restore | call | total | result |
|---:|---:|---:|---:|---:|---:|---|
| 12 MiB | 1 MiB | 768 | 75 | 100 | **175** | same |
| 8 MiB | 1 MiB | 768 | | | | fails: Init: GuestAborted(13, "Out of physical memory") |
| 7 MiB | 1 MiB | 768 | | | | fails: Init: GuestAborted(13, "Out of physical memory") |
| 6 MiB | 256 KiB | 192 | 37 | 100 | **137** | same |
| 5 MiB | 256 KiB | 192 | 31 | 100 | **131** | same |
| 4 MiB | 256 KiB | 192 | 24 | 102 | **126** | same |
| 4 MiB | 64 KiB | 48 | 24 | 102 | **127** | same |
| 3 MiB | 64 KiB | 48 | 18 | 103 | **121** | same |
| 2.5 MiB | 64 KiB | 48 | | | | fails: Init: GuestAborted(13, "Out of physical memory") |
| 2 MiB | 64 KiB | 48 | | | | fails: Init: GuestAborted(13, "Out of physical memory") |
