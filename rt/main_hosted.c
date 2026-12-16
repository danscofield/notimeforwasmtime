/*
 * Hosted test driver for the freestanding runtime (rt_run). Reads the input file,
 * calls rt_run, writes the output and logs, and prints one status line in the
 * same format as harness/harness.c:
 *
 *   rt_main <input.msgpack> <output.msgpack> <logs.txt>
 *   trap=0 ok            | trap=<class> <message> | error=<name>
 *
 * This is the only file that uses libc. Everything it calls is freestanding.
 * Environment (all optional, for tests):
 *   RT_MAX_MEMORY_PAGES  cap on each linear memory, in pages (default 256)
 *   RT_ARENA_BYTES       use only this much of the arena (tests arena exhaustion)
 *   RT_ARENA_FILL        fill the arena with this byte value before every run, to
 *                        check memories are zeroed on allocation and growth
 *   RT_REPEAT            run N times in one process; prints one status line per
 *                        run (tests re-entrancy after traps)
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "rt.h"

#define ARENA_BYTES (128u * 1024 * 1024)
static uint8_t g_arena[ARENA_BYTES] __attribute__((aligned(64)));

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

static void write_file(const char* path, const uint8_t* a, size_t alen, const uint8_t* b,
                       size_t blen) {
  FILE* f = fopen(path, "wb");
  if (!f) {
    perror(path);
    exit(2);
  }
  if ((alen && fwrite(a, 1, alen, f) != alen) || (blen && fwrite(b, 1, blen, f) != blen)) {
    perror("write");
    exit(2);
  }
  fclose(f);
}

int main(int argc, char** argv) {
  if (argc != 4) {
    fprintf(stderr, "usage: %s <input.msgpack> <output.msgpack> <logs.txt>\n", argv[0]);
    return 2;
  }
  size_t input_len;
  uint8_t* input = read_file(argv[1], &input_len);

  rt_limits limits = {.max_memory_pages = 256};
  if (getenv("RT_MAX_MEMORY_PAGES")) {
    limits.max_memory_pages = strtoull(getenv("RT_MAX_MEMORY_PAGES"), NULL, 10);
  }
  size_t arena_bytes = sizeof g_arena;
  if (getenv("RT_ARENA_BYTES")) {
    size_t n = (size_t)strtoull(getenv("RT_ARENA_BYTES"), NULL, 10);
    if (n < arena_bytes) arena_bytes = n;
  }
  int fill = getenv("RT_ARENA_FILL") ? (int)strtol(getenv("RT_ARENA_FILL"), NULL, 0) : -1;
  int repeat = getenv("RT_REPEAT") ? atoi(getenv("RT_REPEAT")) : 1;

  int last_err = 0;
  for (int i = 0; i < repeat; i++) {
    if (fill >= 0) memset(g_arena, fill, sizeof g_arena);
    rt_configure(g_arena, arena_bytes, &limits);

    rt_result r;
    int err = rt_run(input, (uint32_t)input_len, &r);
    if (err) {
      printf("error=%s\n", rt_error_name(err));
      last_err = err;
      continue;
    }
    write_file(argv[2], r.output, r.output_len, NULL, 0);
    write_file(argv[3], r.logs[0], r.logs_len[0], r.logs[1], r.logs_len[1]);
    if (r.trap) {
      printf("trap=%s %s\n", rt_trap_class(r.trap), rt_trap_message(r.trap));
    } else {
      printf("trap=0 ok\n");
    }
  }
  return last_err ? 3 : 0;
}
