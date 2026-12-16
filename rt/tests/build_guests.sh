#!/usr/bin/env bash
# Builds the test guests (rt/tests/guests.py) against the freestanding runtime.
#   guest.wat -> wasm-tools parse -> merged.wasm -> wasm2c -n guest -> guest.c
#   clang (freestanding) + runtime -> out/tests/<name>/harness
# merged.wasm is also what the wasmtime baseline runs.
#
# Env: ARCH_FLAGS  extra clang flags, e.g. "-arch x86_64 -msse4.1" with OUT=out/tests-x86_64
#      DEPTH  call stack depth limit baked into the lifted code (default 500)
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
RT="$(cd "$HERE/.." && pwd)"
EXP="$(cd "$RT/.." && pwd)"
SRC="$EXP/out/lifted"          # provider.c / provider.h from harness/build.sh
OUT="${OUT:-$EXP/out/tests}"
RTH="$(brew --prefix)/include"
DEPTH=${DEPTH:-500}

[ -f "$SRC/provider.c" ] || { echo "run harness/build.sh first" >&2; exit 1; }

FS_CFLAGS="-O2 -std=c11 -ffreestanding -nostdlibinc -fno-stack-protector \
  -I$RT/include -I$RT -I$RTH \
  -D_Thread_local= -DWASM_RT_USE_MMAP=0 -DWASM_RT_MEMCHECK_BOUNDS_CHECK=1 \
  -DWASM_RT_STACK_DEPTH_COUNT=1 -DWASM_RT_MAX_CALL_STACK_DEPTH=$DEPTH \
  -Wno-unused-value -Wno-unused-function ${ARCH_FLAGS:-}"

mkdir -p "$OUT/_rt"
python3 "$HERE/guests.py" "$OUT"

# Runtime objects, once.
clang $FS_CFLAGS -I"$SRC" -c "$SRC/provider.c" -o "$OUT/_rt/provider.o"
clang $FS_CFLAGS -c "$RT/wasm-rt-fs.c" -o "$OUT/_rt/wasm-rt-fs.o"
clang $FS_CFLAGS -fno-builtin -c "$RT/fs-libc.c" -o "$OUT/_rt/fs-libc.o"
clang $FS_CFLAGS -c "$RT/setjmp-asm.c" -o "$OUT/_rt/setjmp-asm.o"
clang -O2 ${ARCH_FLAGS:-} -I"$RT" -c "$RT/main_hosted.c" -o "$OUT/_rt/main_hosted.o"

for d in "$OUT"/*/; do
  name="$(basename "$d")"
  [ "$name" = "_rt" ] && continue
  wasm-tools parse "$d/guest.wat" -o "$d/merged.wasm"
  wasm2c "$d/merged.wasm" -n guest -o "$d/guest.c"
  clang $FS_CFLAGS -I"$SRC" -I"$d" -c "$d/guest.c" -o "$d/guest.o"
  clang $FS_CFLAGS -I"$SRC" -I"$d" -c "$RT/run.c" -o "$d/run.o"
  clang ${ARCH_FLAGS:-} "$OUT/_rt/main_hosted.o" "$d/run.o" "$d/guest.o" "$OUT/_rt/provider.o" \
    "$OUT/_rt/wasm-rt-fs.o" "$OUT/_rt/fs-libc.o" "$OUT/_rt/setjmp-asm.o" -o "$d/harness" 2>/dev/null
done
echo "built $(ls -d "$OUT"/*/ | grep -vc _rt) test guests in $OUT (DEPTH=$DEPTH)"
