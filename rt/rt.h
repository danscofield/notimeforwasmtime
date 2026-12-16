/*
 * Freestanding runtime for the lifted Shopify Function build (task 5).
 *
 * Replaces wasm-rt's OS-dependent parts (mmap, malloc, signals, libc setjmp)
 * with a fixed arena, bounds-checked memory growth, and its own
 * setjmp/longjmp (assembly, aarch64 and x86_64). No libc is required beyond the memcpy family (fs-libc.c,
 * weak symbols that a Rust guest's compiler_builtins can replace).
 *
 * The entry point rt_run() is the shape the Hyperlight guest will expose:
 * input bytes in, output/logs/status out.
 */
#ifndef RT_H
#define RT_H

#include <stddef.h>
#include <stdint.h>

/* Failures of the runtime itself, as opposed to traps in the function. */
typedef enum {
  RT_ERR_NONE = 0,
  RT_ERR_ARENA_EXHAUSTED = 1,  /* arena too small for the memories/tables requested */
  RT_ERR_MEMORY_LIMIT = 2,     /* module's initial memory exceeds the configured limit */
  RT_ERR_PROVIDER_TRAP = 3,    /* the provider trapped (setup or finalize) */
  RT_ERR_BAD_INPUT_OFFSET = 4, /* provider returned an input buffer outside its memory */
  RT_ERR_BAD_RESULT = 5,       /* finalize returned offsets/lengths outside provider memory */
} rt_error_t;

typedef struct {
  /* Cap on any one linear memory, in 64 KiB pages. Applied on top of the
   * module's own declared maximum. memory.grow past it fails as in the wasm
   * spec (returns -1). 0 means 65536 (no cap beyond the arena). */
  uint64_t max_memory_pages;
} rt_limits;

typedef struct {
  /* 0 if the function finished; otherwise the wasm_rt_trap_t it trapped with. */
  int trap;
  /* Non-zero if the runtime failed (rt_error_t). Output and logs are not valid. */
  int error;
  /* Views into the provider's memory. Valid until the next rt_run or
   * rt_configure. The caller copies them out. Logs come in two parts (ring
   * buffer). */
  const uint8_t* output;
  uint32_t output_len;
  const uint8_t* logs[2];
  uint32_t logs_len[2];
} rt_result;

/* Gives the runtime its memory (any alignment of 16 bytes or more). Call before
 * rt_run. The arena does not need to be zeroed: memories are cleared on
 * allocation and growth. */
void rt_configure(void* arena, size_t arena_size, const rt_limits* limits);

/* Runs one invocation: provider setup, input copy, the function's _start,
 * finalize. Always attempts finalize, so logs written before a trap are
 * returned. Returns result->error. */
int rt_run(const uint8_t* input, uint32_t input_len, rt_result* result);

/* Pre-initialized variant (prototype). rt_prepare() instantiates the provider and the function
 * once; rt_run_prepared() then runs one invocation on that instantiated state: provider
 * initialize, input copy, _start, finalize. The instances and the arena are mutated by a run
 * and are NOT reset, so a prepared state is single use: it is only correct if the whole
 * memory image is restored to the state right after rt_prepare() before every run (e.g. a
 * Hyperlight snapshot taken after rt_prepare()). Call rt_configure() first. */
int rt_prepare(void);
int rt_run_prepared(const uint8_t* input, uint32_t input_len, rt_result* result);

/* Maps in (by reading, so contents are unchanged) up to `extra_pages` 64 KiB pages above the
 * current size of every memory allocated since the last arena reset. For a guest whose pages
 * are mapped on first touch: call after rt_prepare() and before the host captures its image, so
 * that growth after a restore does not fault. Changes no wasm-visible state. */
void rt_prefault_memories(uint64_t extra_pages);

/* Warm path (prototype; needs the generated C patched by rt/patch_dirty.py and RT_WARM defined).
 * rt_prepare_warm() = rt_prepare() plus a pristine copy of everything a run can change.
 * rt_run_warm() first resets to that copy, copying back only the 4 KiB pages that were written
 * since (dirty-page tracking), then runs. The sandbox can be reused for many calls without a host
 * restore. Isolation between calls then rests on the tracking and the reset being complete. */
int rt_prepare_warm(void);
int rt_run_warm(const uint8_t* input, uint32_t input_len, rt_result* result);

#ifdef RT_WARM
/* Marks the pages of [p, p+n) dirty, for writes the runtime makes itself (the input copy). */
void rt_mark_dirty_ptr(const void* p, size_t n);
/* Internal: capture and restore the arena regions registered by wasm_rt_allocate_*. */
void rt_pristine_capture(void);
void rt_restore_pristine(void);
#else
#define rt_mark_dirty_ptr(p, n) ((void)0)
#endif

/* Short class name for a wasm_rt_trap_t, e.g. "unreachable", "oob",
 * "exhaustion". Same names the wasmtime baseline prints. */
const char* rt_trap_class(int trap);
const char* rt_trap_message(int trap);
const char* rt_error_name(int error);

/* Internal, shared by the runtime sources. */
extern int rt_last_error;
void rt_arena_reset(void);

#endif
