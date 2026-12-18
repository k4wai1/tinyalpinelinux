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
# Back up only the *pristine* originals: if a previous run already saved them,
# keep those (a second run must not overwrite them with our own output).
for f in /etc/default/grub /etc/grub.d/40_custom /boot/grub/grub.cfg; do
    [ -f "$f" ] || continue
    dst="$BACKUP/$(echo "$f" | tr '/' '_')"
    if [ -e "$dst" ]; then
        echo "   keep existing backup $dst"
    else
        cp -a "$f" "$dst"
    fi
done
if [ -d "$TINY_DIR" ] && [ ! -e "$BACKUP/boot_tinyalpine" ]; then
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
TMP_ENTRIES=$(mktemp /tmp/tinyalpine-grub-entries.XXXXXX)
trap 'rm -f "$TMP_ENTRIES"' EXIT
sed -e "s|@BOOT_UUID@|$BOOT_UUID|g" "$TEMPLATE" > "$TMP_ENTRIES"
# The TinyAlpine block lives between the BEGIN/END markers. A rerun replaces it
# in place, so template comments never accumulate and other entries stay
# byte-identical. Legacy (unmarked) TinyAlpine menuentries from earlier
# installs are removed on the first run.
python3 - "$CUSTOM" "$TMP_ENTRIES" <<'PY'
import sys
path, entries = sys.argv[1], sys.argv[2]
begin, end = '# BEGIN tinyalpine (managed by install-tinyalpine-grub.sh)', '# END tinyalpine'
block = begin + '\n' + open(entries, encoding='utf-8').read().rstrip('\n') + '\n' + end + '\n'
lines = open(path, encoding='utf-8').read().splitlines(keepends=True)
out, i, replaced = [], 0, False
while i < len(lines):
    line = lines[i]
    if line.strip() == begin:
        while i < len(lines) and lines[i].strip() != end:
            i += 1
        i += 1  # skip the END line
        if not replaced:
            out.append(block)
            replaced = True
        continue
    if line.lstrip().startswith('menuentry "TinyAlpine'):
        # Skip the whole legacy entry, counting braces (entries are flat).
        depth = 0
        while i < len(lines):
            depth += lines[i].count('{') - lines[i].count('}')
            i += 1
            if depth <= 0:
                break
        continue
    out.append(line)
    i += 1
if not replaced:
    if out and not out[-1].endswith('\n'):
        out[-1] += '\n'
    out.append('\n' + block)
open(path, 'w', encoding='utf-8').write(''.join(out))
PY
chmod +x "$CUSTOM"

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
