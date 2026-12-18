#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# boot-ladder-disk-qemu.sh - boot a TinyAlpine ISO from a raw ext4 disk image
# through the initramfs loopback path (iso_uuid=<uuid> iso_file=<path>), the
# same way GRUB loads /boot/tinyalpine/tinyalpine.iso from an installed system.
#
# The disk image has an MBR with one ext4 partition holding the ISO at
# $ISO_IN_DISK. No -cdrom is passed: the ISO is only reachable as a file.
#
# Environment:
#   ISO          ISO to place on the disk (default /home/usb/tmp/stage055/iso/tinyalpine-server-x86_64.iso)
#   ISO_IN_DISK  path inside the partition (default /boot/tinyalpine/tinyalpine.iso)
#   KERNEL       bzImage extracted from the ISO (default /home/usb/tmp/stage055/loop/kernel)
#   INITRD       initramfs extracted from the ISO (default /home/usb/tmp/stage055/loop/initramfs.cpio.zst)
#   SHARE        host share with ssh/ keypair (default /home/usb/tmp/stage055/share)
#   OUT          evidence directory (default /home/usb/tmp/stage055/evidence/loopboot)
#   MEM          guest RAM in MB (default 256)
#   TIMEOUT      seconds (default 150)
#
# Exit codes: 0 loopback boot reached SSH, 1 failed, 2 usage/environment.

set -uo pipefail

ISO=${ISO:-/home/usb/tmp/stage055/iso/tinyalpine-server-x86_64.iso}
ISO_IN_DISK=${ISO_IN_DISK:-/boot/tinyalpine/tinyalpine.iso}
KERNEL=${KERNEL:-/home/usb/tmp/stage055/loop/kernel}
INITRD=${INITRD:-/home/usb/tmp/stage055/loop/initramfs.cpio.zst}
SHARE=${SHARE:-/home/usb/tmp/stage055/share}
OUT=${OUT:-/home/usb/tmp/stage055/evidence/loopboot}
MEM=${MEM:-256}
TIMEOUT=${TIMEOUT:-150}
KEY="$SHARE/ssh/id_ed25519"
DISK="$OUT/disk.img"
PORT=22430

for f in "$ISO" "$KERNEL" "$INITRD" "$KEY"; do
    [ -f "$f" ] || { echo "missing: $f" >&2; exit 2; }
done
command -v qemu-system-x86_64 >/dev/null 2>&1 || { echo "qemu missing" >&2; exit 2; }
[ -r /dev/kvm ] || { echo "/dev/kvm not accessible" >&2; exit 2; }

mkdir -p "$OUT"
QEMU_PID=""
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

# Build a 161 MiB raw disk (1 MiB MBR gap + 160 MiB ext4 partition): MBR +
# one ext4 partition starting at 1 MiB, with the ISO copied into $ISO_IN_DISK.
# UUID is read back from the image.
build_disk() {
    rm -f "$DISK" "$OUT/part.img"
    truncate -s 160M "$OUT/part.img"
    docker run --rm -v "$OUT:/w" alpine:3.22 sh -c '
        apk add --no-cache e2fsprogs >/dev/null
        mkfs.ext4 -F -q -L TINYBOOT /w/part.img
    ' || return 1
    local uuid
    uuid=$(python3 - "$OUT/part.img" <<'PY'
import sys, uuid
with open(sys.argv[1], 'rb') as f:
    f.seek(1024 + 0x68)
    raw = f.read(16)
print(uuid.UUID(bytes=raw))
PY
) || return 1
    [ -n "$uuid" ] || return 1
    echo "$uuid" > "$OUT/disk.uuid"
    # Copy the ISO inside the ext4 image with debugfs (e2fsprogs) and create dirs.
    local dir
    dir=$(dirname "$ISO_IN_DISK")
    docker run --rm -v "$OUT:/w" -v "$ISO:/iso.iso:ro" alpine:3.22 sh -c "
        apk add --no-cache e2fsprogs-extra >/dev/null 2>&1 || apk add --no-cache e2fsprogs >/dev/null
        img=/w/part.img
        d='$dir'
        cur=''
        for comp in \$(echo \"\$d\" | tr '/' ' '); do
            cur=\"\$cur/\$comp\"
            printf 'mkdir %s\n' \"\$cur\" | debugfs -w -f - \$img >/dev/null 2>&1 || true
        done
        debugfs -w -R 'write /iso.iso $ISO_IN_DISK' \$img >/dev/null
    " || return 1
    python3 - "$OUT/part.img" "$DISK" <<'PY'
import struct, sys
part=open(sys.argv[1],'rb').read()
disk=bytearray(1024*1024+len(part))
disk[1024*1024:]=part
e=bytearray(16)
e[1:4]=bytes([0xFE,0xFF,0xFF]); e[4]=0x83; e[5:8]=bytes([0xFE,0xFF,0xFF])
struct.pack_into('<I',e,8,2048)
struct.pack_into('<I',e,12,len(part)//512)
disk[446:462]=e
disk[510:512]=b'\x55\xaa'
open(sys.argv[2],'wb').write(disk)
PY
}

if [ ! -f "$DISK" ] || [ "${REBUILD_DISK:-0}" = 1 ]; then
    echo "building $DISK with $ISO at $ISO_IN_DISK"
    build_disk || { echo "disk build failed" >&2; exit 2; }
fi
UUID=$(cat "$OUT/disk.uuid")

SERIAL="$OUT/serial.log"
ERR="$OUT/qemu.err"
rm -f "$SERIAL" "$ERR"
echo "== loopback boot: iso_uuid=$UUID iso_file=$ISO_IN_DISK -m ${MEM}M =="
timeout --signal=TERM --kill-after=10 "$TIMEOUT" \
    qemu-system-x86_64 -machine q35 -enable-kvm -cpu host -smp 1 -m "${MEM}M" \
    -display none -serial "file:$SERIAL" -no-reboot \
    -drive "file=$DISK,format=raw,if=virtio" \
    -device virtio-net-pci,netdev=n0 \
    -netdev "user,id=n0,hostfwd=tcp:127.0.0.1:$PORT-:22" \
    -virtfs "local,path=$SHARE,mount_tag=hostshare,security_model=none,readonly=on" \
    -kernel "$KERNEL" \
    -initrd "$INITRD" \
    -append "console=tty0 console=ttyS0,115200 loglevel=4 panic=-1 zswap.enabled=0 tinyalpine.mode=server tinyalpine.ext=/ext/root.sqfs tinyalpine.ext=/ext/all-modules.sqfs tinyalpine.ext=/ext/firmware.sqfs iso_uuid=$UUID iso_file=$ISO_IN_DISK" \
    >"$ERR" 2>&1 &
QEMU_PID=$!

up=0
for _ in $(seq 1 100); do
    if ssh -i "$KEY" -o IdentitiesOnly=yes -o StrictHostKeyChecking=no \
        -o UserKnownHostsFile=/dev/null -o BatchMode=yes -o ConnectTimeout=3 \
        -o LogLevel=ERROR -p "$PORT" root@127.0.0.1 true >/dev/null 2>&1; then
        up=1
        break
    fi
    kill -0 "$QEMU_PID" 2>/dev/null || break
    sleep 1
done

{
    echo "=== serial markers ==="
    grep -E 'iso_file=|/ext ready|tinyalpine-init|BOOT_TEXT_OK|CONSOLE_SHELL_READY|SSHD_STARTED|DHCP_OK|mounted persistence' "$SERIAL" || true
    echo "=== mounts ==="
    ssh -i "$KEY" -o IdentitiesOnly=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
        -o BatchMode=yes -o ConnectTimeout=3 -o LogLevel=ERROR -p "$PORT" root@127.0.0.1 \
        'cat /proc/cmdline; grep -E " /media | /ext | loop" /proc/mounts; losetup -a' 2>&1 || true
} | tee "$OUT/result.txt"

if [ "$up" -eq 1 ]; then
    ssh -i "$KEY" -o IdentitiesOnly=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
        -o BatchMode=yes -o ConnectTimeout=3 -o LogLevel=ERROR -p "$PORT" root@127.0.0.1 \
        'sync; poweroff -f' >/dev/null 2>&1 || true
fi
stop_qemu
if [ "$up" -eq 1 ]; then echo "LOOPBACK_BOOT_OK"; exit 0; fi
echo "LOOPBACK_BOOT_FAILED"; tail -20 "$SERIAL"; exit 1
