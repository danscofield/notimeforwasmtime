#!/usr/bin/env bash
# Task 5.5: cross-compile the lifted code and the runtime for bare-metal targets
# (no OS, no libc, no sysroot) and report any symbol that is referenced but not
# defined by the objects themselves. An empty list means the image links with no
# libc at all (the memcpy family comes from fs-libc.c, or from the Rust guest's
# compiler_builtins).
#
# Usage: rt/check_freestanding.sh            (checks every example, both targets)
#   X86_FEATURES="-msse4.1"   extra x86_64 flags (default: baseline x86_64)
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
EXP="$(cd "$HERE/.." && pwd)"
SRC="$EXP/out/lifted"
RTH="$(brew --prefix)/include"
DEPTH=${DEPTH:-500}
EXAMPLES=${EXAMPLES:-"echo cart-checkout-validation-wasm-api log log-len log-past-capacity panic"}
TARGETS=${TARGETS:-"aarch64-unknown-none-elf x86_64-unknown-none-elf"}

check_target() {
  local target="$1" extra="$2" tmp
  tmp="$(mktemp -d)"
  local cflags="--target=$target -O2 -std=c11 -ffreestanding -nostdlibinc -fno-stack-protector \
    -I$HERE/include -I$HERE -I$RTH \
    -D_Thread_local= -DWASM_RT_USE_MMAP=0 -DWASM_RT_MEMCHECK_BOUNDS_CHECK=1 \
    -DWASM_RT_STACK_DEPTH_COUNT=1 -DWASM_RT_MAX_CALL_STACK_DEPTH=$DEPTH \
    -Wno-unused-value -Wno-unused-function $extra"
  local objs=()
  clang $cflags -I"$SRC" -c "$SRC/provider.c" -o "$tmp/provider.o"; objs+=("$tmp/provider.o")
  clang $cflags -c "$HERE/wasm-rt-fs.c" -o "$tmp/wasm-rt-fs.o"; objs+=("$tmp/wasm-rt-fs.o")
  clang $cflags -fno-builtin -c "$HERE/fs-libc.c" -o "$tmp/fs-libc.o"; objs+=("$tmp/fs-libc.o")
  clang $cflags -c "$HERE/setjmp-asm.c" -o "$tmp/setjmp-asm.o"; objs+=("$tmp/setjmp-asm.o")
  local worst=0
  for ex in $EXAMPLES; do
    mkdir -p "$tmp/$ex"
    clang $cflags -I"$SRC" -I"$SRC/$ex" -c "$SRC/$ex/guest.c" -o "$tmp/$ex/guest.o"
    clang $cflags -I"$SRC" -I"$SRC/$ex" -c "$HERE/run.c" -o "$tmp/$ex/run.o"
    # Undefined = referenced by some object and defined by none of them.
    local all=("${objs[@]}" "$tmp/$ex/guest.o" "$tmp/$ex/run.o")
    nm -g --defined-only "${all[@]}" 2>/dev/null | awk '$0 !~ /:$/ && NF>=3 {print $NF}' | sort -u > "$tmp/defined"
    nm -u "${all[@]}" 2>/dev/null | awk '$0 !~ /:$/ && NF>=1 {print $NF}' | sort -u > "$tmp/undefined"
    local missing
    missing="$(comm -13 "$tmp/defined" "$tmp/undefined" | tr '\n' ' ')"
    if [ -n "$missing" ]; then
      echo "  $ex: UNRESOLVED: $missing"
      worst=1
    else
      echo "  $ex: ok (no unresolved symbols)"
    fi
  done
  rm -rf "$tmp"
  return $worst
}

status=0
for t in $TARGETS; do
  extra=""
  case "$t" in x86_64*) extra="${X86_FEATURES:-}";; esac
  echo "== $t $extra"
  check_target "$t" "$extra" || status=1
done
exit $status
