/*
 * Native harness for the lifted Shopify Function build (task 3).
 *
 * Links the lifted provider (wasm2c -n shopify_function_v2) with a lifted,
 * trampolined guest (wasm2c -n guest). It mirrors the flow of run_example() in
 * integration_tests/tests/integration_test.rs:
 *
 *   initialize(len) -> write input at the returned offset -> guest _start()
 *   -> finalize() -> read output and logs.
 *
 * Usage: harness <input.msgpack> <output.msgpack> <logs.txt>
 * Prints one line to stdout: "trap=<class> <message>" (trap=0 means success).
 * Exit code is non-zero only for harness failures, not for guest traps.
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "wasm-rt-impl.h"
#include "provider.h"
#include "guest.h"

/* wasm_rt_impl_try() also sets the exception unwind target, which needs the
 * exceptions runtime. Our modules never use wasm exceptions, and
 * wasm_rt_trap() jumps straight to g_wasm_rt_jmp_buf, so set that directly. */
#define TRY() (WASM_RT_SAVE_STACK_DEPTH(), WASM_RT_SETJMP(g_wasm_rt_jmp_buf))

static uint8_t* read_file(const char* path, size_t* len) {
  FILE* f = fopen(path, "rb");
  if (!f) {
    perror(path);
    exit(2);
  }
  fseek(f, 0, SEEK_END);
  long n = ftell(f);
  fseek(f, 0, SEEK_SET);
  uint8_t* buf = malloc(n ? (size_t)n : 1);
  if (n && fread(buf, 1, (size_t)n, f) != (size_t)n) {
    perror("read");
    exit(2);
  }
  fclose(f);
  *len = (size_t)n;
  return buf;
}

static void write_file(const char* path, const uint8_t* data, size_t len) {
  FILE* f = fopen(path, "wb");
  if (!f) {
    perror(path);
    exit(2);
  }
  if (len && fwrite(data, 1, len, f) != len) {
    perror("write");
    exit(2);
  }
  fclose(f);
}

/* Bounds-checked view into the provider's memory. Exits on a bad range. */
static const uint8_t* prov_range(wasm_rt_memory_t* mem, uint64_t off, uint64_t len,
                                 const char* what) {
  if (off > mem->size || len > mem->size - off) {
    fprintf(stderr, "harness: %s out of range (off=%llu len=%llu size=%llu)\n", what,
            (unsigned long long)off, (unsigned long long)len,
            (unsigned long long)mem->size);
    exit(3);
  }
  return mem->data + off;
}

static uint32_t le32(const uint8_t* p) {
  return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16) |
         ((uint32_t)p[3] << 24);
}

static const char* trap_class(wasm_rt_trap_t t) {
  switch (t) {
    case WASM_RT_TRAP_OOB: return "oob";
    case WASM_RT_TRAP_INT_OVERFLOW: return "int_overflow";
    case WASM_RT_TRAP_DIV_BY_ZERO: return "div_by_zero";
    case WASM_RT_TRAP_INVALID_CONVERSION: return "invalid_conversion";
    case WASM_RT_TRAP_UNREACHABLE: return "unreachable";
    case WASM_RT_TRAP_CALL_INDIRECT: return "call_indirect";
    default: return "other";
  }
}

int main(int argc, char** argv) {
  if (argc != 4) {
    fprintf(stderr, "usage: %s <input.msgpack> <output.msgpack> <logs.txt>\n", argv[0]);
    return 2;
  }
  size_t input_len;
  uint8_t* input = read_file(argv[1], &input_len);

  wasm_rt_init();

  /* Provider: instantiate, allocate the input buffer, copy the input in. */
  w2c_shopify__function__v2 provider;
  wasm_rt_trap_t code;
  uint32_t input_off = 0;
  code = TRY();
  if (code == 0) {
    wasm2c_shopify__function__v2_instantiate(&provider);
    input_off = w2c_shopify__function__v2_initialize(&provider, (uint32_t)input_len);
  } else {
    printf("trap=%d provider setup: %s\n", code, wasm_rt_strerror(code));
    return 4;
  }
  wasm_rt_memory_t* pmem = w2c_shopify__function__v2_memory(&provider);
  memcpy((void*)prov_range(pmem, input_off, input_len, "input buffer"), input, input_len);

  /* Guest: instantiate against the provider, then run _start. */
  w2c_guest guest;
  int guest_trap = 0;
  code = TRY();
  if (code == 0) {
    wasm2c_guest_instantiate(&guest, (struct w2c_shopify__function__v2*)&provider);
    w2c_guest_0x5Fstart(&guest);
  } else {
    guest_trap = (int)code;
  }

  /* Finalize: always runs, so logs are available after a trap. */
  uint32_t res_off = 0;
  code = TRY();
  if (code == 0) {
    res_off = w2c_shopify__function__v2_finalize(&provider);
  } else {
    printf("trap=%d provider finalize: %s\n", code, wasm_rt_strerror(code));
    return 4;
  }
  const uint8_t* rec = prov_range(pmem, res_off, 24, "result record");
  uint32_t out_off = le32(rec + 0), out_len = le32(rec + 4);
  uint32_t l1_off = le32(rec + 8), l1_len = le32(rec + 12);
  uint32_t l2_off = le32(rec + 16), l2_len = le32(rec + 20);

  const uint8_t* out = prov_range(pmem, out_off, out_len, "output");
  const uint8_t* l1 = prov_range(pmem, l1_off, l1_len, "logs part 1");
  const uint8_t* l2 = prov_range(pmem, l2_off, l2_len, "logs part 2");

  write_file(argv[2], out, out_len);
  uint8_t* logs = malloc((size_t)l1_len + l2_len + 1);
  memcpy(logs, l1, l1_len);
  memcpy(logs + l1_len, l2, l2_len);
  write_file(argv[3], logs, (size_t)l1_len + l2_len);

  if (guest_trap)
    printf("trap=%s %s\n", trap_class((wasm_rt_trap_t)guest_trap),
           wasm_rt_strerror((wasm_rt_trap_t)guest_trap));
  else
    printf("trap=0 ok\n");
  return 0;
}
