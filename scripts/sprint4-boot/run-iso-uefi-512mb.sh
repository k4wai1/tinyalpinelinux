#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Sprint 5: boot the hybrid ISO at 512 MB through OVMF/UEFI (`-cdrom`). The
# OVMF CODE image is read-only; a writable copy of VARS is used so the firmware
# can store its boot variables during the run.
#
# Environment:
#   TINYALPINE_SPRINT5  work dir (default /home/usb/tmp/sprint5)
#   TA_QEMU_TIMEOUT     hard timeout in seconds (default 180)
#   OVMF_CODE           default /usr/share/OVMF/OVMF_CODE_4M.fd
#   OVMF_VARS           default /usr/share/OVMF/OVMF_VARS_4M.fd
#   ISO                 override the ISO path
#
# Exit codes: 0 verified, 1 verification/boot failure, 124 timeout.
set -euo pipefail
W=${TINYALPINE_SPRINT5:-/home/usb/tmp/sprint5}
ISO=${ISO:-$W/iso/tinyalpine-tinyalpine.iso}
OVMF_CODE=${OVMF_CODE:-/usr/share/OVMF/OVMF_CODE_4M.fd}
OVMF_VARS=${OVMF_VARS:-/usr/share/OVMF/OVMF_VARS_4M.fd}
OUT=${1:-$W/evidence}
LOG=$OUT/uefi-serial.log
MON=$W/uefi-mon.sock
VARS=$W/OVMF_VARS_4M.fd
TIMEOUT=${TA_QEMU_TIMEOUT:-180}
mkdir -p "$OUT"
rm -f "$LOG" "$MON" "$VARS"
[ -f "$ISO" ] || { echo "ISO not found: $ISO" >&2; exit 1; }
[ -f "$OVMF_CODE" ] || { echo "OVMF CODE not found: $OVMF_CODE" >&2; exit 1; }
[ -f "$OVMF_VARS" ] || { echo "OVMF VARS not found: $OVMF_VARS" >&2; exit 1; }
# Verify *before* booting that the medium really carries an El Torito UEFI
# image; otherwise OVMF could boot through a different path.
if ! command -v xorriso >/dev/null 2>&1; then
    echo "xorriso is required to verify the El Torito boot images" >&2
    exit 1
fi
ELTORITO=$(xorriso -indev "$ISO" -report_el_torito plain 2>/dev/null) || {
    echo "xorriso could not read $ISO" >&2; exit 1;
}
printf '%s\n' "$ELTORITO" | sed -n '/El Torito/p'
printf '%s\n' "$ELTORITO" | grep -Eq 'El Torito boot img *: *[0-9]+ +UEFI +y' || {
    echo "MISSING: El Torito UEFI boot image in $ISO" >&2; exit 1;
}
printf '%s\n' "$ELTORITO" | grep -Eq 'El Torito img path *: *[0-9]+ +/boot/efi\.img' || {
    echo "MISSING: El Torito UEFI image path /boot/efi.img" >&2; exit 1;
}
cp "$OVMF_VARS" "$VARS"

set +e
timeout --signal=TERM --kill-after=10 "$TIMEOUT" qemu-system-x86_64 \
    -machine q35 -cpu host -enable-kvm -smp 2 -m 512 \
    -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE" \
    -drive if=pflash,format=raw,file="$VARS" \
    -cdrom "$ISO" -boot d \
    -display none -serial "file:$LOG" \
    -monitor "unix:$MON,server,nowait" -no-reboot -net none
rc=$?
set -e

missing=0
require() {
    if grep -qF "$1" "$LOG" 2>/dev/null; then
        echo "ok: $1"
    else
        echo "MISSING: $1" >&2
        missing=1
    fi
}
forbid() {
    if grep -qE "$1" "$LOG" 2>/dev/null; then
        echo "FORBIDDEN PATTERN PRESENT: $1" >&2
        missing=1
    else
        echo "ok: no $1"
    fi
}

echo "qemu rc=$rc, serial log: $LOG"
require "TinyAlpine"
require "boot medium mounted at /media"
require "zram swap enabled"
require "TinyAlpine stage2 init"
require "switch root complete"
require "BOOT_TEXT_OK"
require "GLIBC_ISOLATED_PROBE_OK"
forbid "Kernel panic"
forbid "BUG: "

if grep -q 'BOOT_TEXT_OK' "$LOG" 2>/dev/null && [ "$missing" -eq 0 ]; then
    echo "BOOT_UEFI_CDROM_OK"
    exit 0
fi
if [ "$rc" -eq 124 ]; then
    echo "BOOT_UEFI_TIMEOUT after ${TIMEOUT}s" >&2
    exit 124
fi
echo "BOOT_UEFI_FAIL (qemu rc=$rc)" >&2
exit 1
