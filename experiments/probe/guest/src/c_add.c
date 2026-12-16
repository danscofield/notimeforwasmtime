/* C compiled into the guest via build.rs + cc. Uses memcpy/memset, as lifted code does. */
#include <stdint.h>
#include <stddef.h>
void* memcpy(void*, const void*, size_t);
void* memset(void*, int, size_t);

static uint8_t scratch[64];

int32_t c_add(int32_t a, int32_t b) {
  uint8_t src[16];
  memset(src, (uint8_t)a, sizeof src);
  memcpy(scratch, src, sizeof src);
  double d = (double)a * 1.5;            /* uses the FP unit */
  return (int32_t)d - (int32_t)(a / 2) + b + scratch[3] * 0;
}
