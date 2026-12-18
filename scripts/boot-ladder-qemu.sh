#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# boot-ladder-qemu.sh - measure the real minimum RAM of a TinyAlpine server ISO.
#
# Boots the ISO directly (no -kernel/-initrd) in QEMU+KVM once per memory size,
# waiting for SSH, then captures /proc/meminfo, /proc/slabinfo (top caches) and
# /proc/swaps from the guest. One QEMU runs at a time, always under `timeout`.
#
# Usage:
#   boot-ladder-qemu.sh [MEM_MB...]        (default: 32 40 48 64 256)
#
# Environment:
#   ISO       server ISO (default /home/usb/tmp/stage055/iso/tinyalpine-server-x86_64.iso)
#   SHARE     host share with ssh/ keypair (default /home/usb/tmp/stage055/share)
#   OUT       evidence directory (default /home/usb/tmp/stage055/evidence/ladder)
#   TIMEOUT   seconds per boot (default 120)
#   SMP       vCPUs (default 1)
#   EXTRA     extra QEMU args appended to every boot (word split)
#
# Exit codes: 0 every size booted, 1 some size failed (expected for the floor),
#             2 usage/environment error.

set -uo pipefail

ISO=${ISO:-/home/usb/tmp/stage055/iso/tinyalpine-server-x86_64.iso}
SHARE=${SHARE:-/home/usb/tmp/stage055/share}
OUT=${OUT:-/home/usb/tmp/stage055/evidence/ladder}
TIMEOUT=${TIMEOUT:-120}
SMP=${SMP:-1}
KEY="$SHARE/ssh/id_ed25519"
MEM_LIST=("$@")
[ "${#MEM_LIST[@]}" -gt 0 ] || MEM_LIST=(32 40 48 64 256)

command -v qemu-system-x86_64 >/dev/null 2>&1 || { echo "qemu-system-x86_64 not found" >&2; exit 2; }
[ -r /dev/kvm ] || { echo "/dev/kvm not accessible" >&2; exit 2; }
[ -f "$ISO" ] || { echo "ISO not found: $ISO" >&2; exit 2; }
[ -f "$KEY" ] || { echo "SSH key not found: $KEY" >&2; exit 2; }

mkdir -p "$OUT"
PORT=22410
QEMU_PID=""
overall=0

stop_qemu() {
    # Only the QEMU started by this script, never another host instance.
    if [ -n "$QEMU_PID" ]; then
        kill -TERM "$QEMU_PID" 2>/dev/null || true
        for _ in $(seq 1 20); do
            kill -0 "$QEMU_PID" 2>/dev/null || break
            sleep 0.5
        done
        kill -KILL "$QEMU_PID" 2>/dev/null || true
        wait "$QEMU_PID" 2>/dev/null || true
        QEMU_PID=""
    fi
}
trap stop_qemu EXIT INT TERM

ssh_guest() {
    local port="$1"; shift
    ssh -i "$KEY" -o IdentitiesOnly=yes -o StrictHostKeyChecking=no \
        -o UserKnownHostsFile=/dev/null -o BatchMode=yes \
        -o ConnectTimeout=3 -o LogLevel=ERROR -p "$port" root@127.0.0.1 "$@"
}

for MEM in "${MEM_LIST[@]}"; do
    PORT=$((PORT + 1))
    SERIAL="$OUT/m${MEM}-serial.log"
    ERR="$OUT/m${MEM}-qemu.err"
    GUEST="$OUT/m${MEM}-guest.txt"
    rm -f "$SERIAL" "$ERR" "$GUEST"

    echo "== -m ${MEM}M (-smp $SMP) =="
    # shellcheck disable=SC2086
    timeout --signal=TERM --kill-after=10 "$TIMEOUT" \
        qemu-system-x86_64 -machine q35 -enable-kvm -cpu host -smp "$SMP" -m "${MEM}M" \
        -display none -serial "file:$SERIAL" -no-reboot \
        -device virtio-net-pci,netdev=n0 \
        -netdev "user,id=n0,hostfwd=tcp:127.0.0.1:$PORT-:22" \
        -virtfs "local,path=$SHARE,mount_tag=hostshare,security_model=none,readonly=on" \
        ${EXTRA:-} -cdrom "$ISO" -boot d >"$ERR" 2>&1 &
    QEMU_PID=$!

    up=0
    for _ in $(seq 1 60); do
        if ssh_guest "$PORT" true >/dev/null 2>&1; then up=1; break; fi
        if ! kill -0 "$QEMU_PID" 2>/dev/null; then break; fi
        sleep 1
    done

    if [ "$up" -eq 1 ]; then
        echo "   SSH up"
        {
            echo "=== uname ==="; ssh_guest "$PORT" uname -a
            echo "=== cmdline ==="; ssh_guest "$PORT" cat /proc/cmdline
            echo "=== meminfo ==="; ssh_guest "$PORT" cat /proc/meminfo
            echo "=== swaps ==="; ssh_guest "$PORT" cat /proc/swaps
            echo "=== free ==="; ssh_guest "$PORT" free -k
            echo "=== slabinfo top 15 ==="
            ssh_guest "$PORT" 'sort -k3 -nr /proc/slabinfo 2>/dev/null | head -15'
            echo "=== slab totals ==="
            ssh_guest "$PORT" 'awk "/^slabinfo/{next} {o+=\$2; a+=\$3} END{print \"active_objs=\" a, \"num_objs=\" o, \"objsize_sum_active=\" o}" /proc/slabinfo'
            echo "=== zram ==="; ssh_guest "$PORT" 'cat /sys/block/zram0/disksize /sys/block/zram0/comp_algorithm 2>/dev/null; zramctl 2>&1 || true'
            echo "=== modules ==="; ssh_guest "$PORT" 'cut -d" " -f1 /proc/modules'
            echo "=== boot initramfs freed? ==="
            ssh_guest "$PORT" 'grep -E "initramfs|rootfs" /proc/mounts || true; df -h / 2>/dev/null | tail -1'
        } >"$GUEST" 2>&1
        ssh_guest "$PORT" 'sync; poweroff -f' >/dev/null 2>&1 || true
        for _ in $(seq 1 20); do kill -0 "$QEMU_PID" 2>/dev/null || break; sleep 0.5; done
        stop_qemu
    else
        echo "   FAILED to reach SSH"
        if grep -qE 'Out of memory|oom-kill|Kernel panic|Attempted to kill init' "$SERIAL" 2>/dev/null; then
            grep -m5 -E 'Out of memory|oom-kill|Killed process|Kernel panic|Attempted to kill init' "$SERIAL"
        fi
        tail -5 "$SERIAL" 2>/dev/null
        stop_qemu
        overall=1
    fi
done

echo "evidence: $OUT"
exit "$overall"
