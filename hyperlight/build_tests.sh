#!/usr/bin/env bash
# Builds a Hyperlight guest image for every test guest in out/tests/ (rt/tests/guests.py)
# so rt/tests/run_rt_tests.py can run them inside the VM:  RT_BACKEND=hl run_rt_tests.py
# Needs rt/tests/build_guests.sh to have run. Parameters as for build_function.sh.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
EXP="$(cd "$HERE/.." && pwd)"
export HL_OUT="${HL_OUT:-$EXP/out/hl-tests}"
n=0
for d in "$EXP"/out/tests/*/; do
  name="$(basename "$d")"
  [ "$name" = "_rt" ] && continue
  HL_LIFTED_DIR="$d" "$HERE/build_function.sh" "$name" | tail -1 >/dev/null
  n=$((n+1))
done
echo "built $n test images in $HL_OUT"
