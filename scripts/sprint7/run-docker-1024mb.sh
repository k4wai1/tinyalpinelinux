#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# run-docker-1024mb.sh - boot the Sprint 7 provisional ISO at 1024 MB and drive
# the lazy Docker extension: arm socket, start dockerd, pull alpine:3.22, run a
# container with --network=host and another one on the bridge network
# (docker0 + veth + NAT + published port).
#
# Env:
#   TINYALPINE_SPRINT7  work dir (default /home/usb/tmp/sprint7)
#   ISO                 override ISO path
#   TA_QEMU_TIMEOUT     hard timeout seconds (default 900)
#   TA_QEMU_MEM         guest RAM MB (default 1024)
#
# Exit codes: 0 verified, 1 verification/boot failure, 124 timeout.
set -euo pipefail
W=${TINYALPINE_SPRINT7:-/home/usb/tmp/sprint7}
ISO=${ISO:-$W/iso/tinyalpine-tinyalpine.iso}
OUT=${1:-$W/evidence}
LOG=$OUT/docker-serial.log
MON=$W/docker-mon.sock
TIMEOUT=${TA_QEMU_TIMEOUT:-900}
MEM=${TA_QEMU_MEM:-1024}
mkdir -p "$OUT" "$W/iso-build/boot"
rm -f "$LOG" "$MON"
[ -f "$ISO" ] || { echo "ISO not found: $ISO" >&2; exit 1; }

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

# Boot the extracted kernel/initramfs so the cmdline can enable the hook; the
# ISO stays attached as -cdrom so /ext is the same medium.
K=$W/iso-build/boot/bzImage
IR=$W/iso-build/boot/initramfs.cpio.zst
rm -f "$K" "$IR"
xorriso -osirrox on -indev "$ISO" \
    -extract /boot/bzImage "$K" \
    -extract /boot/initramfs.cpio.zst "$IR" >/dev/null 2>&1
CMD="console=ttyS0 earlyprintk=serial panic=-1 loglevel=7 tinyalpine.docker=1 tinyalpine.docker.bridge=1$(ext_cmdline "$ISO")"

echo "host free -m before QEMU:"
free -m

# KVM by default; TA_ACCEL=tcg when /dev/kvm is not accessible.
ACCEL=${TA_ACCEL:-kvm}
if [ "$ACCEL" = tcg ]; then ACCEL_ARGS=(-accel tcg -cpu max); else ACCEL_ARGS=(-enable-kvm -cpu host); fi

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
require "DOCKER_LAZY_ARMED_OK"
require "DOCKERD_STARTED_OK"
require "DOCKER_PULL_OK"
require "DOCKER_RUN_OK"
require "DOCKER_NET_HOST_OK"
require "DOCKER_BRIDGE_RUN_OK"
require "BRIDGE_GW_PING_OK"
require "BRIDGE_EXT_PING_OK"
require "DOCKER_PORT_PUBLISH_LOCALHOST_OK"
forbid "Kernel panic"
forbid "BUG: "

if [ "$missing" -eq 0 ]; then
    echo "DOCKER_LAZY_E2E_OK"
    exit 0
fi
if [ "$rc" -eq 124 ]; then
    echo "DOCKER_TIMEOUT after ${TIMEOUT}s" >&2
    exit 124
fi
echo "DOCKER_E2E_FAIL (qemu rc=$rc)" >&2
exit 1
