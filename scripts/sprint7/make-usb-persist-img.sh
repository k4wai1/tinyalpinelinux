#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# make-usb-persist-img.sh - create a ~64 MiB raw image with one FAT32 partition
# labelled TAPERSIST (MBR, partition starts at LBA 2048).
#
# The FAT filesystem is built in a Docker Alpine container; the MBR entry is
# written with Python so no loop device or privileged mount is needed on the
# small host.
#
# Usage: make-usb-persist-img.sh [OUT.img]
set -euo pipefail
OUT=${1:-/home/usb/tmp/sprint7/usb/usb-persist.img}
mkdir -p "$(dirname "$OUT")"
WORK=$(mktemp -d "${TMPDIR:-/tmp}/ta-usb.XXXXXX")
trap 'rm -rf "$WORK"' EXIT

# 64 MiB total, partition LBA 2048..end (1 MiB reserved for the MBR).
truncate -s 64M "$WORK/disk.img"
truncate -s 63M "$WORK/fs.img"
docker run --rm -v "$WORK:$WORK" alpine:3.22 \
    sh -c "apk add --no-cache dosfstools >/dev/null && \
           mkfs.vfat -F 32 -n TAPERSIST -i 54415053 '$WORK/fs.img'" >/dev/null

# Copy the FAT image into LBA 2048 (1 MiB) and write one MBR partition entry.
python3 - "$WORK/disk.img" "$WORK/fs.img" <<'PY'
import struct, sys
disk_path, fs_path = sys.argv[1], sys.argv[2]
with open(fs_path, "rb") as f:
    fs = f.read()
start_lba = 2048
with open(disk_path, "r+b") as d:
    d.seek(start_lba * 512)
    d.write(fs)
# MBR partition entry 1 at offset 446.
entry = bytearray(16)
entry[0] = 0x00            # not bootable
entry[1:4] = bytes([0xFE, 0xFF, 0xFF])  # CHS start (ignored, LBA used)
entry[4] = 0x0C            # FAT32 LBA
entry[5:8] = bytes([0xFE, 0xFF, 0xFF])  # CHS end (ignored)
struct.pack_into("<I", entry, 8, start_lba)
struct.pack_into("<I", entry, 12, len(fs) // 512)
with open(disk_path, "r+b") as d:
    d.seek(446)
    d.write(entry)
    d.seek(510)
    d.write(b"\x55\xaa")
PY

mv "$WORK/disk.img" "$OUT"
echo "created $OUT ($(stat -c '%s' "$OUT") bytes, label TAPERSIST, start LBA 2048)"
