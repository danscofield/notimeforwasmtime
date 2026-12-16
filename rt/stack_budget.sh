#!/usr/bin/env bash
# Sizing the call depth limit (task 5.3).
#
# The lifted code limits recursion by counting wasm calls (WASM_RT_MAX_CALL_STACK_DEPTH),
# not by measuring stack bytes. The count is only a safe limit if
#     depth_limit * (largest native stack frame in the lifted code) <= stack available.
# This script finds the largest frame (clang -Wframe-larger-than) in the provider and in
# each guest and prints the biggest depth limit that fits a given stack.
#
# Usage: STACK_BYTES=65536 rt/stack_budget.sh [lifted.c ...]
#   default files: the provider and every example guest under build/
#   STACK_BYTES    stack the guest has (default 65536)
#   RESERVE        bytes kept for the runtime's own frames and the entry point (default 8192)
#   TARGET         clang target triple (default: the host)
#
# The bound is conservative (it assumes every frame is the largest) and per
# optimization level / target: re-run it when either changes.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
EXP="$(cd "$HERE/.." && pwd)"
STACK_BYTES=${STACK_BYTES:-65536}
RESERVE=${RESERVE:-8192}
TARGET=${TARGET:-}
RTH="$(brew --prefix)/include"

files=("$@")
if [ ${#files[@]} -eq 0 ]; then
  files=("$EXP/out/lifted/provider.c")
  for g in "$EXP"/out/lifted/*/guest.c; do files+=("$g"); done
fi

max_frame() {
  local f="$1"
  clang ${TARGET:+--target=$TARGET} -O2 -std=c11 -ffreestanding -nostdlibinc -fno-stack-protector \
    -I"$HERE/include" -I"$HERE" -I"$RTH" -I"$EXP/out/lifted" -I"$(dirname "$f")" \
    -D_Thread_local= -DWASM_RT_USE_MMAP=0 -DWASM_RT_MEMCHECK_BOUNDS_CHECK=1 \
    -DWASM_RT_STACK_DEPTH_COUNT=1 -Wno-unused-value -Wno-unused-function \
    -Wframe-larger-than=1 -c "$f" -o /dev/null 2>&1 |
    grep -o 'stack frame size ([0-9]*)' | grep -o '[0-9]*' | sort -n | tail -1
}

overall=0
printf "%-62s %12s\n" "file" "max frame (B)"
for f in "${files[@]}"; do
  m="$(max_frame "$f")"
  m=${m:-0}
  printf "%-62s %12s\n" "${f#$EXP/}" "$m"
  [ "$m" -gt "$overall" ] && overall=$m
done
# The provider and the guest call each other, so the worst case is the largest frame overall.
echo
echo "largest frame overall: $overall B"
if [ "$overall" -gt 0 ]; then
  echo "stack $STACK_BYTES B, reserve $RESERVE B -> depth limit that fits: $(( (STACK_BYTES - RESERVE) / overall ))"
  echo "build the lifted code with -DWASM_RT_MAX_CALL_STACK_DEPTH=<n> (rt/build.sh: DEPTH=<n>)"
fi
