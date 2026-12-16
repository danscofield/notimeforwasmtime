/*
 * rt_run(): one invocation of a lifted Shopify Function. This is the guest-side
 * entry point (design component 3). Compiled once per example, because it
 * includes the generated headers (guest.h from `wasm2c -n guest`, provider.h
 * from `wasm2c -n shopify_function_v2`).
 *
 * Flow, as in integration_tests/tests/integration_test.rs run_example():
 *   provider instantiate + initialize(len) -> copy input in
 *   -> guest instantiate + _start() -> provider finalize() -> result views.
 *
 * Every offset the guest side returns is bounds-checked before it is used.
 */
#include "rt.h"
#include "wasm-rt.h"
#include "provider.h"
#include "guest.h"

/* Optional phase timing for profiling builds: define RT_PROFILE and provide rt_now().
 * Off by default; compiles to nothing. */
#ifdef RT_PROFILE
extern uint64_t rt_now(void);
uint64_t rt_marks[8];
extern uint64_t rt_clear_ticks;
#define RT_MARK(i) (rt_marks[i] = rt_now())
#else
#define RT_MARK(i) ((void)0)
#endif

extern wasm_rt_jmp_buf g_wasm_rt_jmp_buf;
extern uint32_t wasm_rt_saved_call_stack_depth;

/* wasm_rt_impl_try() also sets an exception unwind target; we have no wasm
 * exceptions (rejected at admission), and wasm_rt_trap() jumps straight here. */
#define RT_TRY() \
  (wasm_rt_saved_call_stack_depth = wasm_rt_call_stack_depth, WASM_RT_SETJMP(g_wasm_rt_jmp_buf))

static int in_range(const wasm_rt_memory_t* mem, uint64_t off, uint64_t len) {
  return off <= mem->size && len <= mem->size - off;
}

static uint32_t le32(const uint8_t* p) {
  return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24);
}

/* Instances are static: rt_run re-instantiates them each run, and static storage keeps the
 * (potentially large) structs off the guest stack. rt_prepare() instantiates them once. */
static w2c_shopify__function__v2 provider;
static w2c_guest guest;

int rt_run(const uint8_t* input, uint32_t input_len, rt_result* result) {
  RT_MARK(0);
#ifdef RT_PROFILE
  rt_clear_ticks = 0;
#endif
  result->trap = 0;
  result->error = RT_ERR_NONE;
  result->output = 0;
  result->output_len = 0;
  result->logs[0] = result->logs[1] = 0;
  result->logs_len[0] = result->logs_len[1] = 0;

  rt_arena_reset();
  wasm_rt_call_stack_depth = 0;
  wasm_rt_init();
  RT_MARK(1);

  /* Provider: instantiate, allocate the input buffer. */
  volatile uint32_t input_off = 0;
  int code = RT_TRY();
  if (code == 0) {
    wasm2c_shopify__function__v2_instantiate(&provider);
    input_off = w2c_shopify__function__v2_initialize(&provider, input_len);
  } else {
    result->error = rt_last_error ? rt_last_error : RT_ERR_PROVIDER_TRAP;
    return result->error;
  }
  wasm_rt_memory_t* pmem = w2c_shopify__function__v2_memory(&provider);
  if (!in_range(pmem, input_off, input_len)) {
    result->error = RT_ERR_BAD_INPUT_OFFSET;
    return result->error;
  }
  RT_MARK(2); /* provider instantiated and initialized */
  memcpy(pmem->data + input_off, input, input_len);
  RT_MARK(3); /* input copied in */

  /* Guest: instantiate against the provider and run _start. A trap here is the
   * function's own, not a runtime failure, unless the arena ran out. */
  volatile int guest_trap = 0;
  code = RT_TRY();
  if (code == 0) {
    wasm2c_guest_instantiate(&guest, (struct w2c_shopify__function__v2*)&provider);
    RT_MARK(4); /* function instantiated */
    w2c_guest_0x5Fstart(&guest);
    RT_MARK(5); /* function ran */
  } else if (rt_last_error) {
    result->error = rt_last_error;
    return result->error;
  } else {
    guest_trap = code;
  }

  /* Finalize always runs, so logs written before a trap are available. */
  volatile uint32_t record_off = 0;
  code = RT_TRY();
  if (code == 0) {
    record_off = w2c_shopify__function__v2_finalize(&provider);
  } else {
    result->error = RT_ERR_PROVIDER_TRAP;
    return result->error;
  }
  RT_MARK(6); /* finalize done */
  if (!in_range(pmem, record_off, 24)) {
    result->error = RT_ERR_BAD_RESULT;
    return result->error;
  }
  const uint8_t* rec = pmem->data + record_off;
  uint32_t out_off = le32(rec + 0), out_len = le32(rec + 4);
  uint32_t l1_off = le32(rec + 8), l1_len = le32(rec + 12);
  uint32_t l2_off = le32(rec + 16), l2_len = le32(rec + 20);
  if (!in_range(pmem, out_off, out_len) || !in_range(pmem, l1_off, l1_len) ||
      !in_range(pmem, l2_off, l2_len)) {
    result->error = RT_ERR_BAD_RESULT;
    return result->error;
  }

  result->trap = guest_trap;
  result->output = pmem->data + out_off;
  result->output_len = out_len;
  result->logs[0] = pmem->data + l1_off;
  result->logs_len[0] = l1_len;
  result->logs[1] = pmem->data + l2_off;
  result->logs_len[1] = l2_len;
  RT_MARK(7);
  return RT_ERR_NONE;
}

/* ---- Pre-initialized variant (prototype; see rt.h) --------------------------------------- */

int rt_prepare(void) {
  rt_arena_reset();
  wasm_rt_call_stack_depth = 0;
  wasm_rt_init();
  int code = RT_TRY();
  if (code != 0) {
    return rt_last_error ? rt_last_error : RT_ERR_PROVIDER_TRAP;
  }
  wasm2c_shopify__function__v2_instantiate(&provider);
  wasm2c_guest_instantiate(&guest, (struct w2c_shopify__function__v2*)&provider);
  return RT_ERR_NONE;
}

int rt_run_prepared(const uint8_t* input, uint32_t input_len, rt_result* result) {
  RT_MARK(0);
  result->trap = 0;
  result->error = RT_ERR_NONE;
  result->output = 0;
  result->output_len = 0;
  result->logs[0] = result->logs[1] = 0;
  result->logs_len[0] = result->logs_len[1] = 0;
  wasm_rt_call_stack_depth = 0;

  volatile uint32_t input_off = 0;
  int code = RT_TRY();
  if (code == 0) {
    input_off = w2c_shopify__function__v2_initialize(&provider, input_len);
  } else {
    result->error = RT_ERR_PROVIDER_TRAP;
    return result->error;
  }
  RT_MARK(1); /* provider initialize done */
  wasm_rt_memory_t* pmem = w2c_shopify__function__v2_memory(&provider);
  if (!in_range(pmem, input_off, input_len)) {
    result->error = RT_ERR_BAD_INPUT_OFFSET;
    return result->error;
  }
  memcpy(pmem->data + input_off, input, input_len);
  rt_mark_dirty_ptr(pmem->data + input_off, input_len);
  RT_MARK(2); /* input copied in */

  volatile int guest_trap = 0;
  code = RT_TRY();
  if (code == 0) {
    w2c_guest_0x5Fstart(&guest);
  } else {
    guest_trap = code;
  }
  RT_MARK(3); /* function ran */

  volatile uint32_t record_off = 0;
  code = RT_TRY();
  if (code == 0) {
    record_off = w2c_shopify__function__v2_finalize(&provider);
  } else {
    result->error = RT_ERR_PROVIDER_TRAP;
    return result->error;
  }
  RT_MARK(4); /* finalize done */
  if (!in_range(pmem, record_off, 24)) {
    result->error = RT_ERR_BAD_RESULT;
    return result->error;
  }
  const uint8_t* rec = pmem->data + record_off;
  uint32_t out_off = le32(rec + 0), out_len = le32(rec + 4);
  uint32_t l1_off = le32(rec + 8), l1_len = le32(rec + 12);
  uint32_t l2_off = le32(rec + 16), l2_len = le32(rec + 20);
  if (!in_range(pmem, out_off, out_len) || !in_range(pmem, l1_off, l1_len) ||
      !in_range(pmem, l2_off, l2_len)) {
    result->error = RT_ERR_BAD_RESULT;
    return result->error;
  }
  result->trap = guest_trap;
  result->output = pmem->data + out_off;
  result->output_len = out_len;
  result->logs[0] = pmem->data + l1_off;
  result->logs_len[0] = l1_len;
  result->logs[1] = pmem->data + l2_off;
  result->logs_len[1] = l2_len;
  RT_MARK(5);
  return RT_ERR_NONE;
}

/* ---- Warm path (prototype; see rt.h) ------------------------------------------------------ */
#ifdef RT_WARM
static w2c_shopify__function__v2 provider_pristine;
static w2c_guest guest_pristine;

int rt_prepare_warm(void) {
  int err = rt_prepare();
  if (err) {
    return err;
  }
  /* The instance structs hold the globals, the memories' sizes and the data-segment flags. */
  memcpy(&provider_pristine, &provider, sizeof provider);
  memcpy(&guest_pristine, &guest, sizeof guest);
  int code = RT_TRY();
  if (code != 0) {
    return rt_last_error ? rt_last_error : RT_ERR_ARENA_EXHAUSTED;
  }
  rt_pristine_capture();
  return RT_ERR_NONE;
}

int rt_run_warm(const uint8_t* input, uint32_t input_len, rt_result* result) {
  rt_restore_pristine();
  memcpy(&provider, &provider_pristine, sizeof provider);
  memcpy(&guest, &guest_pristine, sizeof guest);
  return rt_run_prepared(input, input_len, result);
}
#else
int rt_prepare_warm(void) { return RT_ERR_PROVIDER_TRAP; }
int rt_run_warm(const uint8_t* input, uint32_t input_len, rt_result* result) {
  (void)input; (void)input_len; (void)result;
  return RT_ERR_PROVIDER_TRAP;
}
#endif
