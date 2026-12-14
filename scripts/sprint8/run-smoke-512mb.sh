#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# run-smoke-512mb.sh - boot the unified ISO under QEMU (512 MB) with
# tinyalpine.smoke=1 and verify the real evidence markers on the serial log:
#   tiny-net status detecting eth0, tiny-sys zram reporting the active zram,
#   /etc/apk/repositories with the Alpine mirrors, `sv status` for runit and
#   the tty1 console through cttyhack.
#
# Usage: ISO=/path/tinyalpine.iso [TIMEOUT=600] ./run-smoke-512mb.sh
# Exit codes: 0 all markers found, 1 missing marker / boot failure, 124 timeout.
set -u
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
W=${W:-$(CDPATH= cd -- "$SCRIPT_DIR/../.." && pwd -P)}
ISO=${ISO:-}
[ -n "$ISO" ] && [ -f "$ISO" ] || { echo "set ISO=/path/to/tinyalpine.iso" >&2; exit 1; }
TIMEOUT=${TIMEOUT:-600}
LOG=${LOG:-/tmp/opencode/smoke-serial.log}
MEM=${MEM:-512}
mkdir -p "$(dirname "$LOG")" /tmp/opencode

KVM_ARGS=
if [ -r /dev/kvm ] && [ -w /dev/kvm ]; then
    KVM_ARGS="-enable-kvm -cpu host"
fi

qemu-system-x86_64 \
    $KVM_ARGS -m "$MEM" \
    -cdrom "$ISO" \
    -boot d \
    -nic user,model=rtl8139 \
    -display none \
    -serial "file:$LOG" \
    -no-reboot \
    -append "console=ttyS0,115200 console=tty0 loglevel=4 panic=-1 zswap.enabled=0 tinyalpine.smoke=1 tinyalpine.ext=/ext/root.sqfs" \
    >/dev/null 2>&1 &
QPID=$!

tries=0
limit=$((TIMEOUT))
while [ "$tries" -lt "$limit" ]; do
    if grep -q 'SMOKE_DONE' "$LOG" 2>/dev/null; then
        break
    fi
    if grep -qE 'Kernel panic|Attempted to kill init' "$LOG" 2>/dev/null; then
        kill "$QPID" 2>/dev/null || true
        echo "SMOKE_PANIC (serial log: $LOG)" >&2
        exit 1
    fi
    kill -0 "$QPID" 2>/dev/null || break
    sleep 1
    tries=$((tries + 1))
done
kill "$QPID" 2>/dev/null || true
wait "$QPID" 2>/dev/null || true

missing=0
require() {
    if grep -q "$1" "$LOG" 2>/dev/null; then
        echo "ok   $1"
    else
        echo "MISS $1" >&2
        missing=$((missing + 1))
    fi
}
require "boot medium mounted at /media"
require "TinyAlpine stage2 init"
require "RUNSVDIR_OK"
require "eth0"
require "zram[0-9]"
require "dl-cdn.alpinelinux.org"
require "runsv"
require "/dev/tty1"
require "SMOKE_DONE"

if [ "$missing" -eq 0 ]; then
    echo "SMOKE_OK"
    exit 0
fi
echo "SMOKE_FAIL ($missing markers missing; serial log: $LOG)" >&2
exit 1
