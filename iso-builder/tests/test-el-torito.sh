#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# test-el-torito.sh - El Torito boot-indicator regression tests (H-1).
#
# Proves the specification mapping: 0x88 (136) is bootable, 0x00 is not,
# 0x90/0x91 are section headers (not boot entries), and 0x98 (152) is not a
# defined boot indicator. The synthetic catalogs mirror real xorriso output
# (validation 0x01, initial 0x88, section header 0x91/0xEF, section 0x88).
#
# Usage: test-el-torito.sh
# Exit codes: 0 pass, 1 failure.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd -P)"
# shellcheck source=lib/fixtures.sh
. "$SCRIPT_DIR/lib/fixtures.sh"
# shellcheck source=../../kernel/lib/iso-check.sh
. "$ROOT/kernel/lib/iso-check.sh"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/tinyalpine-el-torito.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

pass=0
fail=0

check_rc() { # name expected_rc command...
  local name="$1" want="$2" rc=0
  shift 2
  "$@" >/dev/null 2>&1 || rc=$?
  if [ "$rc" -eq "$want" ]; then
    pass=$((pass + 1)); printf 'ok   %s\n' "$name"
  else
    fail=$((fail + 1)); printf 'FAIL %s (rc=%d want=%d)\n' "$name" "$rc" "$want"
  fi
}

iso_check() { ta_iso_check_hybrid "$1" "$(stat -c '%s' "$1")"; }

# Predicate: only 0x88 is bootable.
check_rc "indicator 0x88 is bootable"     0 ta_iso_entry_is_bootable 136
check_rc "indicator 0x00 is not bootable" 1 ta_iso_entry_is_bootable 0
check_rc "indicator 0x91 (header) not bootable" 1 ta_iso_entry_is_bootable 145
check_rc "indicator 0x98 (undefined) not bootable" 1 ta_iso_entry_is_bootable 152

# Full catalog: BIOS 0x88 + EFI section 0x88 + MBR 0x55AA.
ta_fx_iso "$TMP/hybrid.iso" 136 136 section 1 1
check_rc "hybrid BIOS+EFI accepted" 0 iso_check "$TMP/hybrid.iso"

# Non-bootable initial entry (0x00) must not be accepted.
ta_fx_iso "$TMP/nonboot.iso" 0 0 section 1 1
check_rc "all-non-bootable catalog rejected" 1 iso_check "$TMP/nonboot.iso"

# 0x00 BIOS + 0x88 EFI is not a BIOS-bootable hybrid.
ta_fx_iso "$TMP/nobios.iso" 0 136 section 1 1
check_rc "EFI-only catalog (no BIOS boot) rejected" 1 iso_check "$TMP/nobios.iso"

# Bootable BIOS but non-bootable EFI section and no GPT.
ta_fx_iso "$TMP/noefi.iso" 136 0 section 1 1
check_rc "non-bootable EFI section without GPT rejected" 1 iso_check "$TMP/noefi.iso"

# Non-bootable catalog plus a GPT ESP: the old false positive.
ta_fx_iso "$TMP/gptnonboot.iso" 0 0 gpt 1 1
check_rc "GPT does not rescue a non-bootable catalog" 1 iso_check "$TMP/gptnonboot.iso"

# GPT ESP with a bootable BIOS entry is a valid UEFI route.
ta_fx_iso "$TMP/gptok.iso" 136 0 gpt 1 1
check_rc "bootable BIOS + GPT ESP accepted" 0 iso_check "$TMP/gptok.iso"

# 0x91 alone (section header) is not a boot entry.
ta_fx_iso "$TMP/headeronly.iso" 0 0 section 1 1
check_rc "section header 0x91 alone rejected" 1 iso_check "$TMP/headeronly.iso"

# Hybrid structure needs the MBR signature.
ta_fx_iso "$TMP/nombr.iso" 136 136 section 0 1
check_rc "missing MBR 0x55AA rejected" 1 iso_check "$TMP/nombr.iso"

# Validation entry key/checksum is enforced.
ta_fx_iso "$TMP/badcksum.iso" 136 136 section 1 0
check_rc "bad validation checksum rejected" 1 iso_check "$TMP/badcksum.iso"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
