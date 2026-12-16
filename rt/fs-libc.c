/*
 * The only libc functions the lifted code and the runtime need: the memcpy
 * family. Weak, so a Rust guest can let compiler_builtins provide them instead.
 *
 * Compiled with -fno-builtin so the compiler does not turn these loops back
 * into calls to themselves. Simple word-at-a-time copies; not tuned.
 */
#include <stddef.h>
#include <stdint.h>

#define WEAK __attribute__((weak))

/* Word accesses to byte buffers: tell the compiler they may alias anything. */
typedef uint64_t __attribute__((may_alias)) u64a;

WEAK void* memcpy(void* dst, const void* src, size_t n) {
  uint8_t* d = (uint8_t*)dst;
  const uint8_t* s = (const uint8_t*)src;
  /* Word copy when both are 8-aligned. */
  if ((((uintptr_t)d | (uintptr_t)s) & 7u) == 0) {
    while (n >= 8) {
      *(u64a*)d = *(const u64a*)s;
      d += 8;
      s += 8;
      n -= 8;
    }
  }
  while (n--) {
    *d++ = *s++;
  }
  return dst;
}

WEAK void* memmove(void* dst, const void* src, size_t n) {
  uint8_t* d = (uint8_t*)dst;
  const uint8_t* s = (const uint8_t*)src;
  if (d == s || n == 0) {
    return dst;
  }
  if (d < s || d >= s + n) {
    while (n--) {
      *d++ = *s++;
    }
  } else {
    d += n;
    s += n;
    while (n--) {
      *--d = *--s;
    }
  }
  return dst;
}

WEAK void* memset(void* dst, int c, size_t n) {
  uint8_t* d = (uint8_t*)dst;
  uint8_t b = (uint8_t)c;
  if (b == 0 && (((uintptr_t)d) & 7u) == 0) {
    while (n >= 8) {
      *(u64a*)d = 0;
      d += 8;
      n -= 8;
    }
  }
  while (n--) {
    *d++ = b;
  }
  return dst;
}

WEAK int memcmp(const void* a, const void* b, size_t n) {
  const uint8_t* x = (const uint8_t*)a;
  const uint8_t* y = (const uint8_t*)b;
  while (n--) {
    if (*x != *y) {
      return (int)*x - (int)*y;
    }
    x++;
    y++;
  }
  return 0;
}

WEAK void bzero(void* dst, size_t n) { memset(dst, 0, n); }
