#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# run-usb-persist.sh - two sequential QEMU boots on the SAME USB image:
#   1) tinyalpine.usb.persist=save  -> write a token and tiny-persist save
#   2) no flag (cold boot)          -> auto-restore from TAPERSIST
# Fails if the token does not come back without manual intervention.
#
# Env:
#   TINYALPINE_SPRINT7  work dir (default /home/usb/tmp/sprint7)
#   ISO                 override ISO path
#   TA_QEMU_TIMEOUT     per-boot timeout seconds (default 300)
#   TA_QEMU_MEM         guest RAM MB (default 1024)
set -euo pipefail
W=${TINYALPINE_SPRINT7:-/home/usb/tmp/sprint7}
ISO=${ISO:-$W/iso/tinyalpine-tinyalpine.iso}
OUT=${1:-$W/evidence}
IMG=${USB_IMG:-$W/usb/usb-persist.img}
TIMEOUT=${TA_QEMU_TIMEOUT:-300}
MEM=${TA_QEMU_MEM:-1024}
mkdir -p "$OUT" "$W/iso-build/boot" "$W/usb"
[ -f "$ISO" ] || { echo "ISO not found: $ISO" >&2; exit 1; }
[ -f "$IMG" ] || bash "$(dirname "$0")/make-usb-persist-img.sh" "$IMG"

# One QEMU at a time and enough host RAM.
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

# Accelerator: KVM by default; TA_ACCEL=tcg falls back to TCG (slow) when
# /dev/kvm is not accessible in the current session.
ACCEL=${TA_ACCEL:-kvm}
if [ "$ACCEL" = tcg ]; then ACCEL_ARGS=(-accel tcg -cpu max); else ACCEL_ARGS=(-enable-kvm -cpu host); fi

boot() {
    local log="$1" cmd="$2"
    rm -f "$log"
    set +e
    timeout --signal=TERM --kill-after=15 "$TIMEOUT" qemu-system-x86_64 \
        -machine q35 "${ACCEL_ARGS[@]}" -smp 2 -m "$MEM" \
        -kernel "$K" -initrd "$IR" -append "console=ttyS0 earlyprintk=serial panic=-1 loglevel=7 $cmd$(ext_cmdline "$ISO")" \
        -cdrom "$ISO" -boot d \
        -display none -serial "file:$log" \
        -monitor "unix:$W/usb-mon.sock,server,nowait" -no-reboot \
        -device qemu-xhci \
        -device usb-storage,drive=usbdisk \
        -drive if=none,id=usbdisk,file="$IMG",format=raw
    local rc=$?
    set -e
    echo "qemu rc=$rc, log=$log"
    return "$rc"
}

SAVE_LOG=$OUT/usb-save-serial.log
COLD_LOG=$OUT/usb-cold-serial.log

echo "== boot 1: save =="
boot "$SAVE_LOG" "tinyalpine.usb.persist=save"
grep -E 'USB_PERSIST_|tiny-persist|backup ok' "$SAVE_LOG" || true
SAVE_TOKEN=$(sed -n 's/^USB_PERSIST_TOKEN=//p' "$SAVE_LOG" | head -1)
[ -n "$SAVE_TOKEN" ] || { echo "USB_PERSIST_SAVE_TOKEN_MISSING" >&2; exit 1; }
grep -q 'USB_PERSIST_SAVE_OK' "$SAVE_LOG" || { echo "USB_PERSIST_SAVE_NOT_OK" >&2; exit 1; }
echo "saved token: $SAVE_TOKEN"

echo "== boot 2: cold restore (no flag) =="
boot "$COLD_LOG" ""
grep -E 'USB_PERSIST_|tiny-persist|restore ok' "$COLD_LOG" || true
RESTORED=$(sed -n 's/^USB_PERSIST_RESTORED_TOKEN=//p' "$COLD_LOG" | head -1)

fail=0
grep -q 'USB_PERSIST_COLD_RESTORE_OK' "$COLD_LOG" || { echo "MISSING: USB_PERSIST_COLD_RESTORE_OK" >&2; fail=1; }
if [ "$RESTORED" != "$SAVE_TOKEN" ]; then
    echo "TOKEN MISMATCH: saved='$SAVE_TOKEN' restored='$RESTORED'" >&2
    fail=1
fi
grep -q 'Kernel panic' "$COLD_LOG" && { echo "Kernel panic on cold boot" >&2; fail=1; }

if [ "$fail" -eq 0 ]; then
    echo "USB_PERSIST_COLD_E2E_OK (token $SAVE_TOKEN restored)"
    exit 0
fi
echo "USB_PERSIST_E2E_FAIL" >&2
exit 1
