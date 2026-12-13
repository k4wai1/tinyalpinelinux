#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# negative-guards.sh - unit tests for the fail-closed guards shared by the
# extension recipes and the ISO builder (scratch, glibc, GRUB, El Torito).
#
# Usage: negative-guards.sh
# Exit codes: 0 all tests passed, 1 a test failed.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
# shellcheck source=../lib/common.sh
. "$SCRIPT_DIR/../lib/common.sh"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/tinyalpine-guards.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

pass=0
fail=0

expect_ok() {
  local name="$1"
  shift
  if ( "$@" ) >/dev/null 2>&1; then
    pass=$((pass + 1))
    printf 'ok   %s\n' "$name"
  else
    fail=$((fail + 1))
    printf 'FAIL %s\n' "$name"
  fi
}

expect_fail() {
  local name="$1"
  shift
  if ( "$@" ) >/dev/null 2>&1; then
    fail=$((fail + 1))
    printf 'FAIL %s (expected rejection)\n' "$name"
  else
    pass=$((pass + 1))
    printf 'ok   %s (rejected)\n' "$name"
  fi
}

expect_ok   "scratch under /tmp" ta_guard_scratch "$TMP/scratch"
expect_fail "scratch /" ta_guard_scratch /
expect_fail "scratch /etc" ta_guard_scratch /etc
expect_fail "scratch /tmp exact" ta_guard_scratch /tmp
expect_fail "scratch relative" ta_guard_scratch relative
ln -s "$TMP" "$TMP/link"
expect_fail "scratch symlink" ta_guard_scratch "$TMP/link"

# The new recipes must reject dangerous scratch paths before touching tools.
expect_fail "glibc-loader rejects --scratch /" \
  "$SCRIPT_DIR/../glibc-loader/build-glibc-loader.sh" --scratch /
expect_fail "brave-origin rejects --scratch /etc" \
  "$SCRIPT_DIR/../brave-origin/build-brave-origin.sh" --scratch /etc

good="$TMP/good.cfg"
bad="$TMP/bad.cfg"
cat > "$good" <<'EOF'
menuentry x {
  search --no-floppy --set=r --file /boot/bzImage
  set root=$r
  linux /boot/bzImage quiet
  initrd /boot/initramfs.cpio.zst
}
EOF
cat > "$bad" <<'EOF'
menuentry x {
  linux /boot/bzImage quiet
  initrd /boot/initramfs.cpio.zst
}
EOF
expect_ok   "grub config with search" ta_check_grub_cfg "$good"
expect_fail "grub config without search" ta_check_grub_cfg "$bad"

torito_good='El Torito boot img :   1  BIOS  y   none  0x0000  0x00      4  2599
El Torito boot img :   2  UEFI  y   none  0x0000  0x00  10240  39'
torito_bios='El Torito boot img :   1  BIOS  y   none  0x0000  0x00      4  2599'
torito_uefi='El Torito boot img :   1  UEFI  y   none  0x0000  0x00  10240  39'
expect_ok   "torito BIOS+UEFI" ta_check_torito "$torito_good"
expect_fail "torito BIOS only" ta_check_torito "$torito_bios"
expect_fail "torito UEFI only" ta_check_torito "$torito_uefi"

if ta_have cc; then
  printf 'int main(void){return 0;}\n' > "$TMP/t.c"
  if cc -static -s -o "$TMP/static" "$TMP/t.c" 2>/dev/null; then
    if strings "$TMP/static" 2>/dev/null \
         | grep -E 'GLIBC_[0-9]|libc\.so\.6|ld-linux' >/dev/null; then
      expect_fail "glibc static rejected" ta_reject_glibc "$TMP/static" glibc-static
    else
      expect_ok   "musl static accepted" ta_reject_glibc "$TMP/static" musl-static
    fi
  else
    printf 'skip glibc/musl static test (cc -static unavailable)\n'
  fi
else
  printf 'skip glibc/musl static test (no cc)\n'
fi

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
