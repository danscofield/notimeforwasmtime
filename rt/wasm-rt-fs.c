/*
 * Freestanding replacement for wasm-rt-impl.c and wasm-rt-mem-impl.c.
 *
 * Differences from the reference runtime:
 *  - Linear memories and tables come from a fixed arena (rt_configure), not
 *    mmap/calloc/realloc. Each memory reserves its maximum size up front so it
 *    can grow in place; reserving costs address space, not touched pages.
 *  - Allocation failures raise a runtime error and trap instead of abort().
 *  - Traps use the runtime's own setjmp/longjmp (setjmp-asm.c).
 *  - No signal handlers, threads, thread-local storage or shared memories.
 *  - memory.grow is capped by rt_limits.max_memory_pages.
 *
 * Built with explicit bounds checks (WASM_RT_MEMCHECK_BOUNDS_CHECK=1) and stack
 * depth counting (WASM_RT_STACK_DEPTH_COUNT=1).
 */
#include "rt.h"
#include "wasm-rt.h"

/* --- state ---------------------------------------------------------------- */

int rt_last_error;

#ifdef RT_PROFILE
/* Profiling builds only: time spent clearing new memories (see run.c, rt_now). */
extern uint64_t rt_now(void);
uint64_t rt_clear_ticks;
#endif

wasm_rt_jmp_buf g_wasm_rt_jmp_buf;
uint32_t wasm_rt_call_stack_depth;
uint32_t wasm_rt_saved_call_stack_depth;

static bool g_initialized;

static uint8_t* g_arena;
static size_t g_arena_size;
static size_t g_arena_used;
static uint64_t g_max_memory_pages; /* 0 = unlimited */

/* Memories allocated since the last rt_arena_reset, for rt_prefault_memories. */
#define RT_MAX_MEMORIES 8
static wasm_rt_memory_t* g_memories[RT_MAX_MEMORIES];
static int g_nmemories;

#ifdef RT_WARM
/* Warm reset support. One byte per 4 KiB page of the arena says whether the page was written
 * since the last reset. RT_ARENA_BYTES is the arena size the image was built for. */
#ifndef RT_ARENA_BYTES
#error "RT_WARM needs RT_ARENA_BYTES"
#endif
uint8_t* rt_dirty_base;
uint8_t rt_dirty_map[(RT_ARENA_BYTES >> 12) + 2];

/* The regions to reset: each memory's and table's initial extent, with a pristine copy. */
#define RT_MAX_REGIONS 8
static struct {
  uint8_t* data;
  uint64_t bytes;
  uint8_t* pristine;
  int always; /* restore on every reset, not only when marked dirty (tables) */
} g_regions[RT_MAX_REGIONS];
static int g_nregions;

static void register_region(void* data, uint64_t bytes, int always) {
  if (g_nregions >= RT_MAX_REGIONS) {
    rt_last_error = RT_ERR_ARENA_EXHAUSTED;
    wasm_rt_trap(WASM_RT_TRAP_OOB);
  }
  g_regions[g_nregions].data = (uint8_t*)data;
  g_regions[g_nregions].bytes = bytes;
  g_regions[g_nregions].always = always;
  g_nregions++;
}
#endif

void rt_configure(void* arena, size_t arena_size, const rt_limits* limits) {
#ifdef RT_WARM
  rt_dirty_base = (uint8_t*)arena;
#endif
  g_arena = (uint8_t*)arena;
  g_arena_size = arena_size;
  g_arena_used = 0;
  g_max_memory_pages = limits ? limits->max_memory_pages : 0;
}

void rt_arena_reset(void) {
  g_arena_used = 0;
  g_nmemories = 0;
#ifdef RT_WARM
  g_nregions = 0;
#endif
  rt_last_error = RT_ERR_NONE;
}

/* Bump allocation, 64-byte aligned. Returns NULL if the arena is too small. */
static uint8_t* arena_alloc(uint64_t bytes) {
  uint64_t start = (g_arena_used + 63u) & ~(uint64_t)63u;
  if (start > g_arena_size || bytes > g_arena_size - start) {
    return NULL;
  }
  g_arena_used = (size_t)(start + bytes);
  return g_arena + start;
}

static void fail(rt_error_t e) {
  rt_last_error = e;
  wasm_rt_trap(WASM_RT_TRAP_OOB); /* the code is ignored; rt_last_error says why */
}

void rt_assert_fail(const char* expr, const char* file, int line) {
  (void)expr;
  (void)file;
  (void)line;
  __builtin_trap();
}

__attribute__((weak)) void abort(void) { __builtin_trap(); }

/* --- init and traps --------------------------------------------------------- */

void wasm_rt_init(void) { g_initialized = true; }
bool wasm_rt_is_initialized(void) { return g_initialized; }
void wasm_rt_free(void) { g_initialized = false; }

void wasm_rt_trap(wasm_rt_trap_t code) {
  wasm_rt_call_stack_depth = wasm_rt_saved_call_stack_depth;
  /* Same as WASM_RT_LONGJMP, but a missing setjmp traps the machine instead of
   * returning into garbage. */
  if (!g_wasm_rt_jmp_buf.initialized) {
    __builtin_trap();
  }
  g_wasm_rt_jmp_buf.initialized = false;
  siglongjmp(g_wasm_rt_jmp_buf.buffer, (int)code);
}

const char* wasm_rt_strerror(wasm_rt_trap_t trap) {
  switch (trap) {
    case WASM_RT_TRAP_NONE: return "No error";
    case WASM_RT_TRAP_OOB: return "Out-of-bounds access in linear memory or a table";
    case WASM_RT_TRAP_INT_OVERFLOW: return "Integer overflow on divide or truncation";
    case WASM_RT_TRAP_DIV_BY_ZERO: return "Integer divide by zero";
    case WASM_RT_TRAP_INVALID_CONVERSION: return "Conversion from NaN to integer";
    case WASM_RT_TRAP_UNREACHABLE: return "Unreachable instruction executed";
    case WASM_RT_TRAP_CALL_INDIRECT: return "Invalid call_indirect or signature mismatch";
    case WASM_RT_TRAP_NULL_REF: return "Null reference";
    case WASM_RT_TRAP_UNCAUGHT_EXCEPTION: return "Uncaught exception";
    case WASM_RT_TRAP_UNALIGNED: return "Unaligned atomic";
    case WASM_RT_TRAP_EXHAUSTION: return "Call stack exhausted";
    default: return "Unknown trap";
  }
}

const char* rt_trap_message(int trap) { return wasm_rt_strerror((wasm_rt_trap_t)trap); }

const char* rt_trap_class(int trap) {
  switch ((wasm_rt_trap_t)trap) {
    case WASM_RT_TRAP_NONE: return "0";
    case WASM_RT_TRAP_OOB: return "oob";
    case WASM_RT_TRAP_INT_OVERFLOW: return "int_overflow";
    case WASM_RT_TRAP_DIV_BY_ZERO: return "div_by_zero";
    case WASM_RT_TRAP_INVALID_CONVERSION: return "invalid_conversion";
    case WASM_RT_TRAP_UNREACHABLE: return "unreachable";
    case WASM_RT_TRAP_CALL_INDIRECT: return "call_indirect";
    case WASM_RT_TRAP_EXHAUSTION: return "exhaustion";
    default: return "other";
  }
}

const char* rt_error_name(int error) {
  switch ((rt_error_t)error) {
    case RT_ERR_NONE: return "none";
    case RT_ERR_ARENA_EXHAUSTED: return "arena_exhausted";
    case RT_ERR_MEMORY_LIMIT: return "memory_limit";
    case RT_ERR_PROVIDER_TRAP: return "provider_trap";
    case RT_ERR_BAD_INPUT_OFFSET: return "bad_input_offset";
    case RT_ERR_BAD_RESULT: return "bad_result";
    default: return "unknown";
  }
}

/* --- linear memory ---------------------------------------------------------- */

static bool mul_overflow_u64(uint64_t a, uint64_t b, uint64_t* out) {
  return __builtin_mul_overflow(a, b, out);
}

void wasm_rt_allocate_memory(wasm_rt_memory_t* memory,
                             uint64_t initial_pages,
                             uint64_t max_pages,
                             bool is64,
                             uint32_t page_size) {
  /* Only default 32-bit memories are supported (the admission validator
   * rejects the others). */
  if (is64 || page_size != WASM_DEFAULT_PAGE_SIZE) {
    fail(RT_ERR_MEMORY_LIMIT);
  }
  if (g_max_memory_pages != 0 && max_pages > g_max_memory_pages) {
    max_pages = g_max_memory_pages;
  }
  if (initial_pages > max_pages) {
    fail(RT_ERR_MEMORY_LIMIT);
  }
  uint64_t reserve, initial;
  if (mul_overflow_u64(max_pages, page_size, &reserve) ||
      mul_overflow_u64(initial_pages, page_size, &initial)) {
    fail(RT_ERR_MEMORY_LIMIT);
  }
  uint8_t* data = arena_alloc(reserve);
  if (!data) {
    fail(RT_ERR_ARENA_EXHAUSTED);
  }
  /* The arena is reused across invocations: clear what the memory starts with. */
#ifdef RT_PROFILE
  uint64_t clear_start = rt_now();
#endif
  memset(data, 0, (size_t)initial);
#ifdef RT_PROFILE
  rt_clear_ticks += rt_now() - clear_start;
#endif
#ifdef RT_WARM
  register_region(data, initial, 0);
#endif
  memory->data = data;
  memory->data_end = data + reserve;
  memory->page_size = page_size;
  memory->pages = initial_pages;
  memory->max_pages = max_pages;
  memory->size = initial;
  memory->is64 = false;
  if (g_nmemories < RT_MAX_MEMORIES) {
    g_memories[g_nmemories++] = memory;
  }
}

void rt_prefault_memories(uint64_t extra_pages) {
  for (int i = 0; i < g_nmemories; i++) {
    wasm_rt_memory_t* m = g_memories[i];
    uint8_t* p = m->data + m->size;
    uint64_t room = (uint64_t)(m->data_end - p);
    uint64_t want = extra_pages * m->page_size;
    uint8_t* end = p + (want < room ? want : room);
    /* One read per 4 KiB: the guest maps the page on the fault and the bytes stay as they are. */
    for (; p < end; p += 4096) {
      (void)*(volatile uint8_t*)p;
    }
  }
}

uint64_t wasm_rt_grow_memory(wasm_rt_memory_t* memory, uint64_t delta) {
  uint64_t old_pages = memory->pages;
  if (delta == 0) {
    return old_pages;
  }
  uint64_t new_pages = old_pages + delta;
  if (new_pages < old_pages || new_pages > memory->max_pages) {
    return (uint64_t)-1; /* the wasm spec lets memory.grow fail */
  }
  uint64_t old_size = memory->size;
  uint64_t new_size = new_pages * memory->page_size; /* <= reserved, cannot overflow */
  /* New pages must read as zero, whatever the arena held before. */
  memset(memory->data + old_size, 0, (size_t)(new_size - old_size));
  memory->pages = new_pages;
  memory->size = new_size;
  return old_pages;
}

void wasm_rt_free_memory(wasm_rt_memory_t* memory) {
  /* The arena is released all at once by rt_arena_reset. */
  (void)memory;
}

/* --- funcref tables --------------------------------------------------------- */

void wasm_rt_allocate_funcref_table(wasm_rt_funcref_table_t* table,
                                    uint32_t elements,
                                    uint32_t max_elements) {
  /* Tables never grow here (no table.grow in our modules), so reserve exactly
   * `elements`. */
  uint64_t bytes;
  if (mul_overflow_u64(elements, sizeof(wasm_rt_funcref_t), &bytes)) {
    fail(RT_ERR_ARENA_EXHAUSTED);
  }
  wasm_rt_funcref_t* data = (wasm_rt_funcref_t*)arena_alloc(bytes);
  if (!data) {
    fail(RT_ERR_ARENA_EXHAUSTED);
  }
  memset(data, 0, (size_t)bytes); /* all-zero is the null funcref */
#ifdef RT_WARM
  /* Table writes (table.set, table.init, ...) are not hooked, so tables are always restored. */
  register_region(data, bytes, 1);
#endif
  table->data = data;
  table->size = elements;
  table->max_size = max_elements;
}

void wasm_rt_free_funcref_table(wasm_rt_funcref_table_t* table) { (void)table; }

#ifdef RT_WARM
void rt_mark_dirty_ptr(const void* p, size_t n) {
  if (n == 0) {
    return;
  }
  uintptr_t off = (uintptr_t)p - (uintptr_t)rt_dirty_base;
  for (uintptr_t pg = off >> 12; pg <= (off + n - 1) >> 12; pg++) {
    rt_dirty_map[pg] = 1;
  }
}

/* After instantiation: keep a pristine copy of every region and forget all dirty marks. */
void rt_pristine_capture(void) {
  for (int i = 0; i < g_nregions; i++) {
    uint8_t* copy = arena_alloc(g_regions[i].bytes);
    if (!copy) {
      rt_last_error = RT_ERR_ARENA_EXHAUSTED;
      wasm_rt_trap(WASM_RT_TRAP_OOB);
    }
    memcpy(copy, g_regions[i].data, (size_t)g_regions[i].bytes);
    g_regions[i].pristine = copy;
  }
  memset(rt_dirty_map, 0, sizeof rt_dirty_map);
}

/* Copies back only the pages written since the last reset, then clears the marks. Pages beyond a
 * region's initial extent (memory that grew) are not copied: the memory's size is restored with
 * the instance, and memory.grow zeroes new pages itself. */
void rt_restore_pristine(void) {
  for (int i = 0; i < g_nregions; i++) {
    uintptr_t a = (uintptr_t)(g_regions[i].data - rt_dirty_base);
    uintptr_t b = a + (uintptr_t)g_regions[i].bytes;
    if (b == a) {
      continue;
    }
    if (g_regions[i].always) {
      memcpy(rt_dirty_base + a, g_regions[i].pristine, (size_t)g_regions[i].bytes);
      continue;
    }
    for (uintptr_t pg = a >> 12; pg <= (b - 1) >> 12; pg++) {
      if (rt_dirty_map[pg]) {
        uintptr_t s0 = pg << 12 > a ? pg << 12 : a;
        uintptr_t e0 = (pg + 1) << 12 < b ? (pg + 1) << 12 : b;
        memcpy(rt_dirty_base + s0, g_regions[i].pristine + (s0 - a), e0 - s0);
      }
    }
  }
  /* Marks on every page, including the ones beyond the initial extents, start over. */
  memset(rt_dirty_map, 0, (g_arena_used >> 12) + 2);
}
#endif
