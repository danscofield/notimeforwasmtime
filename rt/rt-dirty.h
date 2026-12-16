/*
 * Dirty-page tracking for the warm reset (prototype). Included by generated C that has been
 * patched by rt/patch_dirty.py. Every store and bulk-memory write to a wasm linear memory marks
 * the 4 KiB arena pages it touches; rt_reset_warm() later copies only those pages back from a
 * pristine copy, so a reused sandbox can be reset in time proportional to what a call changed.
 *
 * RT_NO_DIRTY turns the marking off. That exists only as a negative control for the tests (with
 * it the reset misses writes and a leak must be detected); never ship it.
 */
#ifndef RT_DIRTY_H
#define RT_DIRTY_H

#include <stdint.h>
#include "wasm-rt.h"

extern uint8_t* rt_dirty_base; /* start of the arena */
extern uint8_t rt_dirty_map[]; /* one byte per 4 KiB page of the arena */

#ifdef RT_NO_DIRTY
#define RT_MARK_DIRTY(mem, addr, n) ((void)0)
#else
static inline void rt_mark_dirty_fn(const wasm_rt_memory_t* mem, uint64_t addr, uint64_t n) {
  if (n == 0) {
    return;
  }
  uintptr_t off = (uintptr_t)(mem->data + addr) - (uintptr_t)rt_dirty_base;
  uintptr_t last = (off + (uintptr_t)n - 1) >> 12;
  for (uintptr_t p = off >> 12; p <= last; p++) {
    rt_dirty_map[p] = 1;
  }
}
#define RT_MARK_DIRTY(mem, addr, n) rt_mark_dirty_fn((mem), (addr), (n))
#endif

#endif
