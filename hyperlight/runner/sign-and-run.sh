#!/usr/bin/env bash
# cargo runner: macOS needs the com.apple.security.hypervisor entitlement to use HVF.
# Ad-hoc sign the freshly built binary, then run it.
set -euo pipefail
bin="$1"; shift
codesign --force --sign - --entitlements "$(dirname "$0")/hypervisor.entitlements" "$bin" 2>/dev/null
exec "$bin" "$@"
