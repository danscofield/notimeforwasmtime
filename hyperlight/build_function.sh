#!/usr/bin/env bash
# Builds the Hyperlight guest image for one lifted Shopify Function (task 8.2).
#
#   build_function.sh <name>        e.g. echo, panic, cart-checkout-validation-wasm-api
#
# Needs the lifted C from harness/build.sh (out/lifted/provider.c, out/lifted/<name>/guest.c).
# HL_LIFTED_DIR overrides where guest.c/guest.h are (the test guests live in out/tests/<name>).
# Output: out/hl/<example>/guest.elf and guest.elf.cfg (sizes the host runner reads).
#
# Parameters (environment, all optional):
#   RT_MAX_MEMORY_PAGES  cap on each linear memory, 64 KiB pages            (default 256 = 16 MiB)
#   RT_CALL_DEPTH        call depth limit baked into the lifted code         (default 500)
#   HL_MAX_IO_MIB        largest input or output the host will transfer     (default 4)
#   HL_IO_BUFFER_MIB     size of each host<->guest transfer buffer          (default 1)
#   HL_SCRATCH_MARGIN_MIB  scratch on top of arena + pools, for the input copy, the
#                          result copy, the stack and heap overhead   (default 2 x max io + 4)
#   HL_SCRATCH_MIB       scratch size, overriding the derived value (see below)
#
# Sizing. Hyperlight needs scratch >= 2 x pool + 96 KiB (the two transfer pools count).
# The arena is 2 x cap x 64 KiB + 1 MiB (the guest's and the provider's memory each reserve
# their cap). Arena pages are charged only when touched, so a smaller scratch works until a
# function grows its memory past what the scratch can back; then the guest ABORTS ("Out of
# physical memory") instead of memory.grow failing cleanly. The derived default
#     scratch = arena + 2 x pool + margin
# backs the whole cap, so the cap behaves as a clean limit. Use HL_SCRATCH_MIB to trade
# that away for a smaller sandbox.
set -euo pipefail

EX="${1:?usage: build_function.sh <example>}"
HERE="$(cd "$(dirname "$0")" && pwd)"
EXP="$(cd "$HERE/.." && pwd)"
OUT="${HL_OUT:-$EXP/out/hl}/$EX"

RT_MAX_MEMORY_PAGES=${RT_MAX_MEMORY_PAGES:-256}
RT_CALL_DEPTH=${RT_CALL_DEPTH:-500}
MAX_IO_MIB=${HL_MAX_IO_MIB:-4}
IO_BUF_MIB=${HL_IO_BUFFER_MIB:-1}
MARGIN_MIB=${HL_SCRATCH_MARGIN_MIB:-$(( 2 * MAX_IO_MIB + 4 ))}

# The warm path (HL_WARM=1) also keeps pristine copies of the memories in the arena.
ARENA_COPIES=0; [ "${HL_WARM:-0}" = "1" ] && ARENA_COPIES=2
ARENA_BYTES=$(( (2 + ARENA_COPIES) * RT_MAX_MEMORY_PAGES * 65536 + 1024 * 1024 ))
ARENA_MIB=$(( (ARENA_BYTES + 1048575) / 1048576 ))
# One pool holds (buffers needed for the largest transfer) + 1 spare + 1 slack.
POOL_BUFFERS=$(( (MAX_IO_MIB + IO_BUF_MIB - 1) / IO_BUF_MIB + 2 ))
IO_PAGES=$(( POOL_BUFFERS * IO_BUF_MIB * 256 ))
POOL_MIB=$(( POOL_BUFFERS * IO_BUF_MIB ))
SCRATCH_MIB=${HL_SCRATCH_MIB:-$(( ARENA_MIB + 2 * POOL_MIB + MARGIN_MIB ))}

LIFTED_DIR="${HL_LIFTED_DIR:-$EXP/out/lifted/$EX}"
[ -f "$EXP/out/lifted/provider.c" ] && [ -f "$LIFTED_DIR/guest.c" ] || {
  echo "missing lifted C for '$EX': run harness/build.sh first" >&2; exit 1; }

export PATH="/opt/homebrew/opt/llvm/bin:$PATH"
export LIBCLANG_PATH="/opt/homebrew/opt/llvm/lib"
export FN_LIFTED_DIR="$LIFTED_DIR"
export FN_PROVIDER_DIR="$EXP/out/lifted"
# Warm path (prototype): HL_WARM=1 patches a copy of the generated C so every memory write marks
# its page dirty, and builds with RT_WARM. HL_NO_DIRTY=1 additionally disables the marking, as a
# negative control for the isolation tests.
export FN_WARM="${HL_WARM:-0}" FN_NO_DIRTY="${HL_NO_DIRTY:-0}"
if [ "$FN_WARM" = "1" ]; then
  WARM_SRC="$OUT/warm-src"; mkdir -p "$WARM_SRC/fn" "$WARM_SRC/provider"
  python3 "$EXP/rt/patch_dirty.py" "$LIFTED_DIR/guest.c" "$WARM_SRC/fn/guest.c" >/dev/null
  cp "$LIFTED_DIR/guest.h" "$WARM_SRC/fn/guest.h"
  python3 "$EXP/rt/patch_dirty.py" "$EXP/out/lifted/provider.c" "$WARM_SRC/provider/provider.c" >/dev/null
  cp "$EXP/out/lifted/provider.h" "$WARM_SRC/provider/provider.h"
  export FN_LIFTED_DIR="$WARM_SRC/fn" FN_PROVIDER_DIR="$WARM_SRC/provider"
fi
export FN_RT_DIR="$EXP/rt"
export FN_WASM_RT_INCLUDE="$(brew --prefix)/include"
export RT_MAX_MEMORY_PAGES RT_CALL_DEPTH
# Profiling build (adds a RunProfile guest function with phase timings): FN_PROFILE=1
export FN_PROFILE="${FN_PROFILE:-0}"
FEATURES=""; [ "$FN_PROFILE" = "1" ] && FEATURES="--features profile"
# One cargo target dir for all functions so the Hyperlight dependencies compile once;
# the image is copied out right after each build.
export CARGO_TARGET_DIR="${HL_TARGET_DIR:-${HL_OUT:-$EXP/out/hl}/target}"
export RUSTUP_TOOLCHAIN="${HL_GUEST_TOOLCHAIN:-1.94.1}"

mkdir -p "$OUT"
( cd "$HERE/function-guest" && cargo hyperlight build --release $FEATURES 2>&1 | grep -E '^(error|warning: unused)|Finished|could not compile|-->|undefined|ld' | head -30 )

ELF="$CARGO_TARGET_DIR/aarch64-hyperlight-none/release/function-guest"
[ -f "$ELF" ] || { echo "guest build failed" >&2; exit 1; }
cp "$ELF" "$OUT/guest.elf"
cat > "$OUT/guest.elf.cfg" <<EOF
# Written by build_function.sh. The host runner reads this.
max_memory_pages=$RT_MAX_MEMORY_PAGES
call_depth=$RT_CALL_DEPTH
arena_bytes=$ARENA_BYTES
scratch_bytes=$(( SCRATCH_MIB * 1048576 ))
io_buffer_bytes=$(( IO_BUF_MIB * 1048576 ))
io_pool_pages=$IO_PAGES
EOF
echo "built $OUT/guest.elf (cap $RT_MAX_MEMORY_PAGES pages, arena ${ARENA_MIB} MiB, 2 pools ${POOL_MIB} MiB each, scratch ${SCRATCH_MIB} MiB, depth $RT_CALL_DEPTH)"
