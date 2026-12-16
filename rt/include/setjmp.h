/* Freestanding setjmp/longjmp: see rt/setjmp-asm.c (aarch64 and x86_64).
 * clang's __builtin_setjmp is not implemented for aarch64. */
#ifndef RT_SETJMP_H
#define RT_SETJMP_H
typedef unsigned long long jmp_buf[24];
typedef unsigned long long sigjmp_buf[24];
int rt_setjmp(unsigned long long* buf) __attribute__((returns_twice));
void rt_longjmp(unsigned long long* buf, int val) __attribute__((noreturn));
#define setjmp(b) rt_setjmp(b)
#define sigsetjmp(b, save) rt_setjmp(b)
#define longjmp(b, v) rt_longjmp((b), (v))
#define siglongjmp(b, v) rt_longjmp((b), (v))
#endif
