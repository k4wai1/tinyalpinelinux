#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Sprint 4 ETAPA A: boot the medium ISO at 512 MB on the serial console and
# verify the Rust init, zram zstd, tmpfs, the core-rs tools and an ephemeral
# SquashFS loop mount.
#
# The Sprint 4 kernel ships ATA/SATA as modules (=m); Sprint 5 packs them into
# the initramfs, so the ISO can additionally be booted through -cdrom by the
# dedicated run-iso-*.sh harnesses. This script still boots kernel/initrd
# directly with the ISO on virtio-blk.
#
# Environment:
#   TINYALPINE_SPRINT4  work dir (default /home/usb/tmp/sprint4)
#   TA_QEMU_TIMEOUT     hard timeout in seconds (default 180; BOOT_TIMEOUT wins)
#   BOOT_TIMEOUT        legacy alias for TA_QEMU_TIMEOUT
#
# Exit codes: 0 BOOT_TEXT_OK, 1 boot failure, 124 timeout.
set -euo pipefail
W=${TINYALPINE_SPRINT4:-/home/usb/tmp/sprint4}
ISO=$W/iso/tinyalpine-tinyalpine.iso
KERNEL=$W/iso-build/boot/bzImage
INITRD=$W/iso-build/boot/initramfs.cpio.zst
LOG=$W/evidence/ta-serial-a.log
MON=$W/ta-mon.sock
TIMEOUT=${BOOT_TIMEOUT:-${TA_QEMU_TIMEOUT:-180}}
mkdir -p "$W/evidence"
rm -f "$LOG" "$MON"

set +e
timeout --signal=TERM --kill-after=10 "$TIMEOUT" qemu-system-x86_64 \
    -machine q35 -cpu host -enable-kvm -smp 2 -m 512 \
    -kernel "$KERNEL" -initrd "$INITRD" \
    -append "console=tty0 console=ttyS0,115200 loglevel=4 panic=-1 zswap.enabled=0 tinyalpine.ext=/ext/root.sqfs" \
    -drive file="$ISO",format=raw,if=virtio,readonly=on \
    -display none -serial "file:$LOG" \
    -monitor "unix:$MON,server,nowait" -no-reboot -net none
rc=$?
set -e

if grep -q 'BOOT_TEXT_OK' "$LOG" 2>/dev/null; then
    echo "BOOT_TEXT_OK"
    exit 0
fi
if [ "$rc" -eq 124 ]; then
    echo "BOOT_TEXT_TIMEOUT after ${TIMEOUT}s (serial log: $LOG)" >&2
    exit 124
fi
echo "BOOT_TEXT_FAIL (qemu rc=$rc, serial log: $LOG)" >&2
exit 1
