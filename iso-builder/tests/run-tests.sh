#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# run-tests.sh - run the iso-builder / kernel hardening tests.
#
# Usage: iso-builder/tests/run-tests.sh [--with-qemu]
# Exit codes: 0 all tests passed (skips allowed), 1 a test failed.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
WITH_QEMU=0
[ "${1:-}" = "--with-qemu" ] && WITH_QEMU=1

tests=(
  test-el-torito.sh
  test-volume-id.sh
  test-static.sh
)
[ "$WITH_QEMU" -eq 1 ] && tests+=(test-boot-qemu.sh)

passed=0
skipped=0
failed=0
failed_names=()

for t in "${tests[@]}"; do
  printf '\n=== %s ===\n' "$t"
  rc=0
  bash "$SCRIPT_DIR/$t" || rc=$?
  case "$rc" in
    0)  passed=$((passed + 1)) ;;
    77) skipped=$((skipped + 1)) ;;
    *)  failed=$((failed + 1)); failed_names+=("$t (rc=$rc)") ;;
  esac
done

printf '\n=== summary ===\n'
printf 'suites passed: %d, skipped: %d, failed: %d\n' "$passed" "$skipped" "$failed"
if [ "$failed" -ne 0 ]; then
  printf 'failed: %s\n' "${failed_names[*]}"
  exit 1
fi
