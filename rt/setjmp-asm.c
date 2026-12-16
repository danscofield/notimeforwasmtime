/*
 * Freestanding setjmp/longjmp for aarch64 and x86_64 (SysV).
 *
 * clang's __builtin_setjmp/__builtin_longjmp are not implemented for aarch64, so
 * the runtime carries its own. They save and restore the callee-saved registers,
 * the stack pointer and the return address; nothing else.
 *
 * rt_setjmp must be declared returns_twice (see include/setjmp.h) so the compiler
 * does not keep values in registers across it.
 *
 * jmp_buf layout (words of 8 bytes):
 *   aarch64: x19..x30 [0..11], sp [12], d8..d15 [13..20]
 *   x86_64:  rbx rbp r12 r13 r14 r15 [0..5], rsp-after-return [6], return addr [7]
 */
#if defined(__APPLE__)
#define SYM(name) "_" #name
#define TYPE(name)
#else
#define SYM(name) #name
#if defined(__aarch64__)
#define TYPE(name) ".type " #name ", %function\n"
#else
#define TYPE(name) ".type " #name ", @function\n"
#endif
#endif

#if defined(__aarch64__)

__asm__(
    ".text\n"
    ".p2align 2\n"
    ".globl " SYM(rt_setjmp) "\n" TYPE(rt_setjmp)
    SYM(rt_setjmp) ":\n"
    "  stp x19, x20, [x0, #0]\n"
    "  stp x21, x22, [x0, #16]\n"
    "  stp x23, x24, [x0, #32]\n"
    "  stp x25, x26, [x0, #48]\n"
    "  stp x27, x28, [x0, #64]\n"
    "  stp x29, x30, [x0, #80]\n"
    "  mov x2, sp\n"
    "  str x2, [x0, #96]\n"
    "  stp d8, d9, [x0, #104]\n"
    "  stp d10, d11, [x0, #120]\n"
    "  stp d12, d13, [x0, #136]\n"
    "  stp d14, d15, [x0, #152]\n"
    "  mov w0, #0\n"
    "  ret\n"
    ".p2align 2\n"
    ".globl " SYM(rt_longjmp) "\n" TYPE(rt_longjmp)
    SYM(rt_longjmp) ":\n"
    "  ldp x19, x20, [x0, #0]\n"
    "  ldp x21, x22, [x0, #16]\n"
    "  ldp x23, x24, [x0, #32]\n"
    "  ldp x25, x26, [x0, #48]\n"
    "  ldp x27, x28, [x0, #64]\n"
    "  ldp x29, x30, [x0, #80]\n"
    "  ldr x2, [x0, #96]\n"
    "  mov sp, x2\n"
    "  ldp d8, d9, [x0, #104]\n"
    "  ldp d10, d11, [x0, #120]\n"
    "  ldp d12, d13, [x0, #136]\n"
    "  ldp d14, d15, [x0, #152]\n"
    "  cmp w1, #0\n"
    "  csinc w0, w1, wzr, ne\n" /* val ? val : 1 */
    "  ret\n");

#elif defined(__x86_64__)

__asm__(
    ".text\n"
    ".globl " SYM(rt_setjmp) "\n" TYPE(rt_setjmp)
    SYM(rt_setjmp) ":\n"
    "  movq %rbx, 0(%rdi)\n"
    "  movq %rbp, 8(%rdi)\n"
    "  movq %r12, 16(%rdi)\n"
    "  movq %r13, 24(%rdi)\n"
    "  movq %r14, 32(%rdi)\n"
    "  movq %r15, 40(%rdi)\n"
    "  leaq 8(%rsp), %rdx\n"
    "  movq %rdx, 48(%rdi)\n"
    "  movq (%rsp), %rdx\n"
    "  movq %rdx, 56(%rdi)\n"
    "  xorl %eax, %eax\n"
    "  ret\n"
    ".globl " SYM(rt_longjmp) "\n" TYPE(rt_longjmp)
    SYM(rt_longjmp) ":\n"
    "  movl %esi, %eax\n"
    "  testl %eax, %eax\n"
    "  jnz 1f\n"
    "  incl %eax\n"
    "1:\n"
    "  movq 0(%rdi), %rbx\n"
    "  movq 8(%rdi), %rbp\n"
    "  movq 16(%rdi), %r12\n"
    "  movq 24(%rdi), %r13\n"
    "  movq 32(%rdi), %r14\n"
    "  movq 40(%rdi), %r15\n"
    "  movq 48(%rdi), %rsp\n"
    "  jmpq *56(%rdi)\n");

#else
#error "setjmp-asm.c: unsupported architecture (aarch64 and x86_64 only)"
#endif
