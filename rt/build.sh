#!/usr/bin/env bash
# Builds the freestanding runtime test executables (task 5).
#
# Reuses the lifted C from harness/build.sh (out/lifted/provider.c, out/lifted/<ex>/guest.c).
# Compiles the lifted code, the runtime and rt_run() freestanding (no libc headers),
# and links them with only the hosted test driver main_hosted.c.
#   -> out/fs/<example>/harness   (same CLI and output format as out/lifted/<ex>/harness)
#
# Env: ARCH_FLAGS  extra clang flags for another architecture, e.g.
#                  ARCH_FLAGS="-arch x86_64 -msse4.1" OUT=out/fs-x86_64 (runs under Rosetta)
#      DEPTH   call stack depth limit baked into the lifted code (default 500, the
#              wasm-rt default). EXAMPLES  list of example names.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
EXP="$(cd "$HERE/.." && pwd)"
SRC="$EXP/out/lifted"
OUT="${OUT:-$EXP/out/fs}"
RTH="$(brew --prefix)/include" # wasm-rt.h
DEPTH=${DEPTH:-500}
EXAMPLES=${EXAMPLES:-"echo cart-checkout-validation-wasm-api log log-len log-past-capacity panic"}

[ -f "$SRC/provider.c" ] || { echo "run harness/build.sh first" >&2; exit 1; }

# Freestanding flags. -nostdlibinc drops the libc headers (only the compiler's
# own stdint.h/stddef.h/... remain), so any libc dependency is a compile error.
# -D_Thread_local= removes thread-local storage (the guest has none).
FS_CFLAGS="-O2 -std=c11 -ffreestanding -nostdlibinc -fno-stack-protector \
  -I$HERE/include -I$HERE -I$RTH \
  -D_Thread_local= -DWASM_RT_USE_MMAP=0 -DWASM_RT_MEMCHECK_BOUNDS_CHECK=1 \
  -DWASM_RT_STACK_DEPTH_COUNT=1 -DWASM_RT_MAX_CALL_STACK_DEPTH=$DEPTH \
  -Wno-unused-value -Wno-unused-function ${ARCH_FLAGS:-} ${EXTRA_CFLAGS:-}"

mkdir -p "$OUT"
clang $FS_CFLAGS -I"$SRC" -c "$SRC/provider.c" -o "$OUT/provider.o"
clang $FS_CFLAGS -c "$HERE/wasm-rt-fs.c" -o "$OUT/wasm-rt-fs.o"
clang $FS_CFLAGS -fno-builtin -c "$HERE/fs-libc.c" -o "$OUT/fs-libc.o"
clang $FS_CFLAGS -c "$HERE/setjmp-asm.c" -o "$OUT/setjmp-asm.o"
clang -O2 ${ARCH_FLAGS:-} -I"$HERE" -c "$HERE/main_hosted.c" -o "$OUT/main_hosted.o" # hosted

for ex in $EXAMPLES; do
  d="$OUT/$ex"
  mkdir -p "$d"
  clang $FS_CFLAGS -I"$SRC" -I"$SRC/$ex" -c "$SRC/$ex/guest.c" -o "$d/guest.o"
  clang $FS_CFLAGS -I"$SRC" -I"$SRC/$ex" -c "$HERE/run.c" -o "$d/run.o"
  clang ${ARCH_FLAGS:-} "$OUT/main_hosted.o" "$d/run.o" "$d/guest.o" "$OUT/provider.o" \
    "$OUT/wasm-rt-fs.o" "$OUT/fs-libc.o" "$OUT/setjmp-asm.o" -o "$d/harness"
  echo "built $d/harness"
done
