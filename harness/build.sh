#!/usr/bin/env bash
# Builds the native lifted harness for each example (task 3).
#   provider.wasm -> wasm2c -n shopify_function_v2 -> provider.c
#   example.wasm  -> trampoline -> merged.wasm -> wasm2c -n guest -> guest.c
#   clang: harness.c + provider.c + guest.c + wasm-rt -> out/lifted/<example>/harness
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
EXP="$(cd "$HERE/.." && pwd)"
REPO="$EXP/../shopify-function-wasm-api"
WASM_DIR="$REPO/target/wasm32-unknown-unknown/release"
TRAMPOLINE="$REPO/target/release/shopify_function_trampoline"
RT="$(brew --prefix wabt)/share/wabt/wasm2c"
BUILD="$EXP/out/lifted"
EXAMPLES=${EXAMPLES:-"echo cart-checkout-validation-wasm-api log log-len log-past-capacity panic"}

CFLAGS="-O2 -std=c11 -DWASM_RT_USE_MMAP=0 -DWASM_RT_MEMCHECK_BOUNDS_CHECK=1 \
  -I$RT -I$(brew --prefix)/include -Wno-unused-value -Wno-unused-function"

mkdir -p "$BUILD"

# Provider (shared by all examples).
wasm2c "$WASM_DIR/shopify_function_provider.wasm" -n shopify_function_v2 -o "$BUILD/provider.c"
clang $CFLAGS -c "$BUILD/provider.c" -o "$BUILD/provider.o"
clang $CFLAGS -c "$RT/wasm-rt-impl.c" -o "$BUILD/wasm-rt-impl.o"
clang $CFLAGS -c "$RT/wasm-rt-mem-impl.c" -o "$BUILD/wasm-rt-mem-impl.o"

for ex in $EXAMPLES; do
  d="$BUILD/$ex"
  mkdir -p "$d"
  "$TRAMPOLINE" -i "$WASM_DIR/examples/$ex.wasm" -o "$d/merged.wasm"
  wasm2c "$d/merged.wasm" -n guest -o "$d/guest.c"
  clang $CFLAGS -I"$BUILD" -I"$d" -c "$d/guest.c" -o "$d/guest.o"
  # harness.c includes "provider.h" and "guest.h"
  clang $CFLAGS -I"$BUILD" -I"$d" -c "$HERE/harness.c" -o "$d/harness.o"
  clang "$d/harness.o" "$d/guest.o" "$BUILD/provider.o" \
    "$BUILD/wasm-rt-impl.o" "$BUILD/wasm-rt-mem-impl.o" -o "$d/harness"
  echo "built $d/harness"
done
