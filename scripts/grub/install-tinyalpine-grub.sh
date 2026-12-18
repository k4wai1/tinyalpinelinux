#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# install-tinyalpine-grub.sh - install the validated TinyAlpine ISO into
# /boot/tinyalpine and add its menu entries to /etc/grub.d/40_custom.
#
# Run as root (sudo). It never touches Debian/Loc-OS kernels, /etc/grub.d/10_linux
# or /etc/grub.d/30_os-prober, and makes no partition/filesystem changes.
#
# Usage:
#   sudo install-tinyalpine-grub.sh ISO TEMPLATE [BACKUP_DIR]
#
# ISO       validated tinyalpine server ISO
# TEMPLATE  40_custom.tinyalpine.template with @BOOT_UUID@ already substituted
#           (or pass it raw and set BOOT_UUID in the environment)
# BACKUP_DIR default /root/grub-backup-stage55
#
# Exit codes: 0 ok, 1 runtime error, 2 usage.

set -eu

ISO=${1:-}
TEMPLATE=${2:-}
BACKUP=${3:-/root/grub-backup-stage55}
BOOT_UUID=${BOOT_UUID:-6e0a5834-e71a-41fb-822c-d4bd915d5c7d}
TINY_DIR=/boot/tinyalpine

[ "$(id -u)" -eq 0 ] || { echo "must run as root (sudo)" >&2; exit 2; }
[ -n "$ISO" ] && [ -f "$ISO" ] || { echo "ISO not found: ${ISO:-<none>}" >&2; exit 2; }
[ -n "$TEMPLATE" ] && [ -f "$TEMPLATE" ] || { echo "template not found: ${TEMPLATE:-<none>}" >&2; exit 2; }

echo "== backup to $BACKUP"
mkdir -p "$BACKUP"
for f in /etc/default/grub /etc/grub.d/40_custom /boot/grub/grub.cfg; do
    [ -f "$f" ] || continue
    cp -a "$f" "$BACKUP/$(echo "$f" | tr '/' '_')"
done
if [ -d "$TINY_DIR" ]; then
    cp -a "$TINY_DIR" "$BACKUP/boot_tinyalpine"
fi
ls -la "$BACKUP"

echo "== install ISO into $TINY_DIR"
mkdir -p "$TINY_DIR"
cp -f "$ISO" "$TINY_DIR/tinyalpine.iso"
sha256sum "$TINY_DIR/tinyalpine.iso"

echo "== extract bzImage and initramfs next to it"
WORK=$(mktemp -d)
xorriso -osirrox on -indev "$TINY_DIR/tinyalpine.iso" \
    -extract /boot/bzImage "$WORK/bzImage" \
    -extract /boot/initramfs.cpio.zst "$WORK/initramfs.cpio.zst" >/dev/null 2>&1
cp -f "$WORK/bzImage" "$TINY_DIR/bzImage"
cp -f "$WORK/initramfs.cpio.zst" "$TINY_DIR/initrd.img"
rm -rf "$WORK"
sha256sum "$TINY_DIR/bzImage" "$TINY_DIR/initrd.img"

echo "== update TinyAlpine entries in /etc/grub.d/40_custom"
CUSTOM=/etc/grub.d/40_custom
sed -e "s|@BOOT_UUID@|$BOOT_UUID|g" "$TEMPLATE" > /tmp/tinyalpine-grub-entries.$$
# Drop previous TinyAlpine menuentry blocks (from "menuentry \"TinyAlpine" up to
# the matching closing brace) and keep everything else byte-identical.
python3 - "$CUSTOM" /tmp/tinyalpine-grub-entries.$$ <<'PY'
import re, sys
path, entries = sys.argv[1], sys.argv[2]
text = open(path, encoding='utf-8').read()
out = []
skip = False
for line in text.splitlines(keepends=True):
    if line.lstrip().startswith('menuentry "TinyAlpine'):
        skip = True
    if skip:
        if line.strip() == '}':
            skip = False
        continue
    out.append(line)
new = ''.join(out).rstrip('\n') + '\n\n' + open(entries, encoding='utf-8').read()
open(path, 'w', encoding='utf-8').write(new)
PY
rm -f /tmp/tinyalpine-grub-entries.$$
chmod +x "$CUSTOM"
chmod 644 /etc/default/grub

echo "== enable menu display"
if grep -q '^GRUB_TIMEOUT_STYLE=' /etc/default/grub; then
    sed -i 's/^GRUB_TIMEOUT_STYLE=.*/GRUB_TIMEOUT_STYLE="menu"/' /etc/default/grub
else
    echo 'GRUB_TIMEOUT_STYLE="menu"' >> /etc/default/grub
fi
if grep -q '^GRUB_TIMEOUT=' /etc/default/grub; then
    sed -i 's/^GRUB_TIMEOUT=.*/GRUB_TIMEOUT=10/' /etc/default/grub
else
    echo 'GRUB_TIMEOUT=10' >> /etc/default/grub
fi

echo "== update-grub"
update-grub

echo "== grub-script-check"
grub-script-check /boot/grub/grub.cfg
echo "GRUB_SCRIPT_CHECK_OK"

echo "== menu entries"
grep -nE '^menuentry|^submenu' /boot/grub/grub.cfg
