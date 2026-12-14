#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# run-opencode-1024mb.sh - boot the Sprint 7 provisional ISO at 1024 MB and make
# a real request to the external model API through the OpenCode extension.
#
# The API key is only sourced inside the guest from a read-only 9p share; it is
# never copied into the worktree nor printed.
#
# Env:
#   TINYALPINE_SPRINT7  work dir (default /home/usb/tmp/sprint7)
#   ISO                 override ISO path
#   TA_QEMU_TIMEOUT     hard timeout seconds (default 600)
#   TA_QEMU_MEM         guest RAM MB (default 1024)
#
# Exit codes: 0 verified, 1 verification/boot failure, 124 timeout.
set -euo pipefail
W=${TINYALPINE_SPRINT7:-/home/usb/tmp/sprint7}
ISO=${ISO:-$W/iso/tinyalpine-tinyalpine.iso}
OUT=${1:-$W/evidence}
LOG=$OUT/opencode-serial.log
MON=$W/opencode-mon.sock
TIMEOUT=${TA_QEMU_TIMEOUT:-600}
MEM=${TA_QEMU_MEM:-1024}
mkdir -p "$OUT" "$W/iso-build/boot"
rm -f "$LOG" "$MON"
[ -f "$ISO" ] || { echo "ISO not found: $ISO" >&2; exit 1; }

# One QEMU at a time and enough host RAM. KVM needs roughly the guest size to
# fault pages in; below ~500 MB the host starts thrashing. Override with
# TA_ALLOW_LOW_MEM=1 only for short, deliberate runs.
if pgrep -f 'qemu-system-x86_64' >/dev/null 2>&1; then
    echo "QEMU_ALREADY_RUNNING: refusing to start a second instance" >&2
    exit 4
fi
AVAIL=$(free -m | awk '/^Mem:/{print $7}')
if [ "${TA_ALLOW_LOW_MEM:-0}" != 1 ] && [ -n "$AVAIL" ] && [ "$AVAIL" -lt 500 ]; then
    echo "HOST_LOW_MEM: available=${AVAIL}MB < 500MB (free memory or set TA_ALLOW_LOW_MEM=1)" >&2
    exit 3
fi
ext_cmdline() {
    xorriso -indev "$1" -ls /ext/ 2>/dev/null | tr -d "'" | \
        awk 'NF && $1 ~ /\.sqfs$/ {printf " tinyalpine.ext=/ext/%s", $1}'
}

K=$W/iso-build/boot/bzImage
IR=$W/iso-build/boot/initramfs.cpio.zst
rm -f "$K" "$IR"
xorriso -osirrox on -indev "$ISO" \
    -extract /boot/bzImage "$K" \
    -extract /boot/initramfs.cpio.zst "$IR" >/dev/null 2>&1
echo "host free -m before QEMU:"
free -m

# KVM by default; TA_ACCEL=tcg when /dev/kvm is not accessible.
ACCEL=${TA_ACCEL:-kvm}
if [ "$ACCEL" = tcg ]; then
    ACCEL_ARGS=(-accel tcg -cpu max)
    # JSC's JIT compile dwarfs runtime under emulation; use the interpreter.
    EXTRA_CMDLINE=" tinyalpine.opencode.nojit=1"
else
    ACCEL_ARGS=(-enable-kvm -cpu host)
    EXTRA_CMDLINE=""
fi
CMD="console=ttyS0 earlyprintk=serial panic=-1 loglevel=7 tinyalpine.opencode=1 tinyalpine.opencode.timeout=${TA_OPENCODE_RUN_TIMEOUT:-120}${EXTRA_CMDLINE}$(ext_cmdline "$ISO")"

set +e
timeout --signal=TERM --kill-after=15 "$TIMEOUT" qemu-system-x86_64 \
    -machine q35 "${ACCEL_ARGS[@]}" -smp 2 -m "$MEM" \
    -kernel "$K" -initrd "$IR" -append "$CMD" \
    -cdrom "$ISO" -boot d \
    -display none -serial "file:$LOG" \
    -monitor "unix:$MON,server,nowait" -no-reboot \
    -netdev user,id=n0 -device virtio-net-pci,netdev=n0 \
    -virtfs "local,path=/home/usb/tmp/sprint7-secrets,mount_tag=hostshare,security_model=none,readonly=on"
rc=$?
set -e

missing=0
require() {
    if grep -qF "$1" "$LOG" 2>/dev/null; then echo "ok: $1"; else
        echo "MISSING: $1" >&2; missing=1; fi
}
forbid() {
    if grep -qE "$1" "$LOG" 2>/dev/null; then
        echo "FORBIDDEN PATTERN PRESENT: $1" >&2; missing=1
    else echo "ok: no $1"; fi
}

echo "qemu rc=$rc, serial log: $LOG"
require "OPENCODE_VERSION_OK"
require "OPENCODE_API_OK"
require "TINYALPINE_OPENCODE_OK"
require "BOOT_TEXT_OK"
forbid "Kernel panic"
forbid "BUG: "

if [ "$missing" -eq 0 ] && grep -q 'BOOT_TEXT_OK' "$LOG" 2>/dev/null; then
    echo "OPENCODE_EXTERNAL_API_OK"
    exit 0
fi
if [ "$rc" -eq 124 ]; then
    echo "OPENCODE_TIMEOUT after ${TIMEOUT}s" >&2
    exit 124
fi
echo "OPENCODE_E2E_FAIL (qemu rc=$rc)" >&2
exit 1
