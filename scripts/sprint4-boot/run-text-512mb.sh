#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Sprint 4 ETAPA A: boot the medium ISO at 512 MB on the serial console and
# verify the Rust init, zram zstd, tmpfs, the core-rs tools and an ephemeral
# SquashFS loop mount.
#
# The kernel ships ATA/SATA as modules (=m) and the medium initramfs carries
# no modules, so a QEMU -cdrom cannot be seen by the guest. The ISO is
# attached as a virtio-blk disk instead (VIRTIO_BLK=y) and the kernel/initramfs
# are booted directly; init-media mounts /dev/vda as ISO9660 and binds /ext.
#
# Environment:
#   TINYALPINE_SPRINT4  work dir (default /home/usb/tmp/sprint4)
#   BOOT_TIMEOUT        seconds (default 120)
set -euo pipefail
W=${TINYALPINE_SPRINT4:-/home/usb/tmp/sprint4}
ISO=$W/iso/tinyalpine-tinyalpine.iso
KERNEL=$W/iso-build/boot/bzImage
INITRD=$W/iso-build/boot/initramfs.cpio.zst
LOG=$W/evidence/ta-serial-a.log
MON=$W/ta-mon.sock
mkdir -p "$W/evidence"
rm -f "$LOG" "$MON"

timeout "${BOOT_TIMEOUT:-120}" qemu-system-x86_64 \
    -machine q35 -cpu host -enable-kvm -smp 2 -m 512 \
    -kernel "$KERNEL" -initrd "$INITRD" \
    -append "console=tty0 console=ttyS0,115200 loglevel=4 panic=-1 zswap.enabled=0 tinyalpine.ext=/ext/root.sqfs" \
    -drive file="$ISO",format=raw,if=virtio,readonly=on \
    -display none -serial "file:$LOG" \
    -monitor "unix:$MON,server,nowait" -no-reboot -net none || true

grep -q 'BOOT_TEXT_OK' "$LOG" && echo "BOOT_TEXT_OK" || echo "BOOT_TEXT_FAIL"
echo "serial log: $LOG"
