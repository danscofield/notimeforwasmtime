#!/usr/bin/env bash
# Builds hl-runner and ad-hoc signs it with the hypervisor entitlement. macOS refuses to
# create a VM for an unsigned binary (HvfError 0xfae94007), and every rebuild drops the
# signature, so run this instead of plain `cargo build` when you use the binary directly.
set -euo pipefail
cd "$(dirname "$0")"
cargo build --release
codesign --force --sign - --entitlements hypervisor.entitlements target/release/hl-runner
echo "built and signed $(pwd)/target/release/hl-runner"
