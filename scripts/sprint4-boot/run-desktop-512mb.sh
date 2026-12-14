#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Sprint 4 ETAPA B: boot the medium ISO at 512 MB with virtio-gpu and virtio
# input, start MangoWC + foot, and capture the framebuffer through the QEMU
# monitor (headless screendump).
#
# Environment:
#   TINYALPINE_SPRINT4  work dir (default /home/usb/tmp/sprint4)
#   TA_QEMU_TIMEOUT     hard timeout in seconds (default 240; BOOT_TIMEOUT wins)
#   BOOT_TIMEOUT        poll window in seconds (legacy alias, default 240)
#
# Exit codes: 0 DESKTOP_READY, 2 DESKTOP_FAIL, 3 panic, 1 QEMU exited early,
#             124 hard timeout.
set -euo pipefail
W=${TINYALPINE_SPRINT4:-/home/usb/tmp/sprint4}
ISO=${ISO:-$W/iso/tinyalpine-tinyalpine.iso}
KERNEL=${KERNEL:-$W/iso-build/boot/bzImage}
INITRD=${INITRD:-$W/iso-build/boot/initramfs.cpio.zst}
OUT=${1:-$W/evidence}
LOG=${LOG:-$W/evidence/tb-serial-a.log}
MON=${MON:-$W/tb-mon.sock}
TIMEOUT=${BOOT_TIMEOUT:-${TA_QEMU_TIMEOUT:-240}}
mkdir -p "$OUT"
rm -f "$LOG" "$MON" "$OUT"/tb-shot-*.ppm "$OUT"/tb-shot-*.png

timeout --signal=TERM --kill-after=10 "$TIMEOUT" qemu-system-x86_64 \
    -machine q35 -cpu host -enable-kvm -smp 2 -m 512 \
    -kernel "$KERNEL" -initrd "$INITRD" \
    -append "console=tty0 console=ttyS0,115200 loglevel=4 panic=-1 zswap.enabled=0 tinyalpine.ext=/ext/root.sqfs tinyalpine.desktop=1" \
    -drive file="$ISO",format=raw,if=virtio,readonly=on \
    -vga virtio -device virtio-keyboard-pci -device virtio-mouse-pci \
    -display none -serial "file:$LOG" \
    -monitor "unix:$MON,server,nowait" -no-reboot -net none &
QPID=$!

mon() { printf '%s\n' "$1" | timeout 5 nc -U "$MON" >/dev/null 2>&1 || true; }

state=none
for _ in $(seq 1 "$TIMEOUT"); do
    if grep -q 'DESKTOP_READY' "$LOG" 2>/dev/null; then state=ready; break; fi
    if grep -q 'DESKTOP_FAIL' "$LOG" 2>/dev/null; then state=fail; break; fi
    if grep -qE 'Kernel panic|BUG: ' "$LOG" 2>/dev/null; then state=panic; break; fi
    kill -0 "$QPID" 2>/dev/null || { state=exited; break; }
    sleep 1
done
echo "state=$state"

if [ "$state" = ready ]; then
    sleep 8
    # MangoWC's default tile layout can leave a lone foot window tiny. Send the
    # compositor's "switch layout" binding (SUPER+n) so the single toplevel
    # fills the screen and the capture clearly shows panel + foot content.
    # Override with TA_DESKTOP_LAYOUT_KEY (set to "" to disable).
    layout_key=${TA_DESKTOP_LAYOUT_KEY-meta_l-n}
    if [ -n "$layout_key" ]; then
        mon "sendkey $layout_key"
        sleep 3
    fi
    mon "screendump $OUT/tb-shot-01.ppm"
    sleep 5
    mon "screendump $OUT/tb-shot-02.ppm"
    sleep 1
fi
mon quit
for _ in $(seq 1 20); do kill -0 "$QPID" 2>/dev/null || break; sleep 0.5; done
kill "$QPID" 2>/dev/null || true
qemu_rc=0
wait "$QPID" || qemu_rc=$?
if [ "$qemu_rc" -eq 124 ]; then
    state=timeout
    echo "state=$state (hard timeout ${TIMEOUT}s)"
fi

for p in "$OUT"/tb-shot-*.ppm; do
    [ -f "$p" ] || continue
    pnmtopng "$p" > "${p%.ppm}.png" 2>/dev/null || convert "$p" "${p%.ppm}.png"
    rm -f "$p"
done
for png in "$OUT"/tb-shot-*.png; do
    [ -f "$png" ] || continue
    if command -v identify >/dev/null 2>&1; then
        identify -format '%f %wx%h colors=%k mean=%[fx:mean]\n' "$png" || true
    fi
    ls -l "$png"
done
echo "serial log: $LOG"

case "$state" in
    ready) exit 0 ;;
    fail) exit 2 ;;
    panic) exit 3 ;;
    timeout) exit 124 ;;
    *) exit 1 ;;
esac
