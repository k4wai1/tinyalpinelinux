#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# test-boot-qemu.sh - real BIOS/UEFI boot test when QEMU+OVMF exist, otherwise
# an explicit skip plus static BIOS+UEFI coherence checks.
#
# Real boot (reproducible in a container with qemu-system-x86, ovmf, xorriso):
#   TA_TEST_ISO=/path/tinyalpine.iso iso-builder/tests/test-boot-qemu.sh
#
#   BIOS:
#     timeout 180 qemu-system-x86_64 -m 1024 -cdrom "$TA_TEST_ISO" \
#       -boot order=d -nographic -no-reboot
#
#   UEFI (pflash, CODE/VARS pair):
#     cp OVMF_VARS.fd vars.fd
#     timeout 180 qemu-system-x86_64 -m 1024 \
#       -drive if=pflash,format=raw,readonly=on,file=OVMF_CODE.fd \
#       -drive if=pflash,format=raw,file=vars.fd \
#       -cdrom "$TA_TEST_ISO" -boot order=d -nographic -no-reboot
#
#   UEFI (combined firmware):
#     timeout 180 qemu-system-x86_64 -m 1024 -bios OVMF.fd \
#       -cdrom "$TA_TEST_ISO" -boot order=d -nographic -no-reboot
#
# Exit codes: 0 booted/static ok, 1 failure, 77 skipped (explicit, not a pass).

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd -P)"
# shellcheck source=../../kernel/lib/iso-check.sh
. "$ROOT/kernel/lib/iso-check.sh"
# shellcheck source=lib/fixtures.sh
. "$SCRIPT_DIR/lib/fixtures.sh"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/tinyalpine-qemu.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

ISO="${1:-${TA_TEST_ISO:-}}"

pass=0
fail=0
ok()  { pass=$((pass + 1)); printf 'ok   %s\n' "$1"; }
bad() { fail=$((fail + 1)); printf 'FAIL %s\n' "$1"; }

# --- Static coherence always runs (works without QEMU) ---------------------
if [ -n "$ISO" ] && [ -f "$ISO" ]; then
  static_img="$ISO"
else
  static_img="$TMP/synthetic-hybrid.iso"
  ta_fx_iso "$static_img" 136 136 section 1 1
fi
size="$(stat -c '%s' "$static_img")"
[ "$(od -An -c -j 32769 -N5 "$static_img" | tr -d ' \n')" = "CD001" ] \
  && ok "ISO9660 signature" || bad "missing ISO9660 signature"
[ "$(od -An -tx1 -j 510 -N2 "$static_img" | tr -d ' \n')" = "55aa" ] \
  && ok "MBR 0x55AA signature" || bad "missing MBR 0x55AA"
if ta_iso_check_hybrid "$static_img" "$size"; then
  ok "El Torito BIOS+EFI structure"
else
  bad "El Torito BIOS+EFI structure"
fi

qemu="$(command -v qemu-system-x86_64 || true)"
ovmf_combined=""
ovmf_code=""
ovmf_vars=""
for f in /usr/share/ovmf/OVMF.fd /usr/share/qemu/OVMF.fd \
         /usr/share/edk2/ovmf/OVMF.fd /usr/share/edk2/x64/OVMF.fd; do
  [ -f "$f" ] && { ovmf_combined="$f"; break; }
done
for f in /usr/share/OVMF/OVMF_CODE.fd /usr/share/OVMF/OVMF_CODE_4M.fd \
         /usr/share/edk2/ovmf/OVMF_CODE.fd /usr/share/edk2/x64/OVMF_CODE.fd; do
  [ -f "$f" ] && { ovmf_code="$f"; break; }
done
for f in /usr/share/OVMF/OVMF_VARS.fd /usr/share/OVMF/OVMF_VARS_4M.fd \
         /usr/share/edk2/ovmf/OVMF_VARS.fd /usr/share/edk2/x64/OVMF_VARS.fd; do
  [ -f "$f" ] && { ovmf_vars="$f"; break; }
done

skip_reasons=()
[ -n "$qemu" ] || skip_reasons+=("qemu-system-x86_64 not found")
[ -n "$ISO" ] || skip_reasons+=("no real ISO (set TA_TEST_ISO)")
if [ -z "$ovmf_combined" ] && { [ -z "$ovmf_code" ] || [ -z "$ovmf_vars" ]; }; then
  skip_reasons+=("OVMF firmware not found")
fi

# Marker: kernel banner plus hand-off to /init. isolinux/GRUB menus are not
# guaranteed on serial, the kernel cmdline has console=ttyS0,115200.
boot_marker() {
  grep -Eq 'Linux version' "$1" && grep -Eq 'Run /init|TinyAlpine|tinyalpine' "$1"
}

run_bios() {
  local log="$TMP/bios.log" rc=0
  printf '[qemu] BIOS: timeout 180 qemu-system-x86_64 -m 1024 -cdrom %q -boot order=d -nographic -no-reboot\n' "$ISO"
  timeout 180 "$qemu" -m 1024 -cdrom "$ISO" -boot order=d -nographic -no-reboot \
    >"$log" 2>&1 || rc=$?
  if boot_marker "$log"; then
    ok "BIOS boot reached kernel/init (qemu rc=$rc)"
  else
    bad "BIOS boot did not reach kernel/init (qemu rc=$rc, log: $log)"
    sed 's/^/     /' "$log" | tail -20
  fi
}

run_uefi() {
  local log="$TMP/uefi.log" rc=0
  if [ -n "$ovmf_combined" ]; then
    printf '[qemu] UEFI: timeout 180 qemu-system-x86_64 -m 1024 -bios %q -cdrom %q -boot order=d -nographic -no-reboot\n' \
      "$ovmf_combined" "$ISO"
    timeout 180 "$qemu" -m 1024 -bios "$ovmf_combined" -cdrom "$ISO" \
      -boot order=d -nographic -no-reboot >"$log" 2>&1 || rc=$?
  else
    cp "$ovmf_vars" "$TMP/OVMF_VARS.fd"
    printf '[qemu] UEFI: timeout 180 qemu-system-x86_64 -m 1024 -drive if=pflash,format=raw,readonly=on,file=%q -drive if=pflash,format=raw,file=%q -cdrom %q -boot order=d -nographic -no-reboot\n' \
      "$ovmf_code" "$TMP/OVMF_VARS.fd" "$ISO"
    timeout 180 "$qemu" -m 1024 \
      -drive "if=pflash,format=raw,readonly=on,file=$ovmf_code" \
      -drive "if=pflash,format=raw,file=$TMP/OVMF_VARS.fd" \
      -cdrom "$ISO" -boot order=d -nographic -no-reboot >"$log" 2>&1 || rc=$?
  fi
  if boot_marker "$log"; then
    ok "UEFI boot reached kernel/init (qemu rc=$rc)"
  else
    bad "UEFI boot did not reach kernel/init (qemu rc=$rc, log: $log)"
    sed 's/^/     /' "$log" | tail -20
  fi
}

if [ "${#skip_reasons[@]}" -ne 0 ]; then
  printf 'SKIP real boot test: %s\n' "$(IFS='; '; printf '%s' "${skip_reasons[*]}")"
  printf '     static BIOS+UEFI coherence was verified; nothing was installed.\n'
  [ "$fail" -eq 0 ] || exit 1
  exit 77
fi

printf '[qemu] qemu=%s ovmf=%s\n' "$qemu" "${ovmf_combined:-$ovmf_code}"
run_bios
run_uefi

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
