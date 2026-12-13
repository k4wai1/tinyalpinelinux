#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# boot-config.sh - write the ISOLINUX and GRUB boot menus (Domain E).
#
# Kept separate from build-iso.sh so the escaping and the `search` contract
# can be unit-tested without the full ISO toolchain.

# ta_write_isolinux_cfg FILE CMDLINE
ta_write_isolinux_cfg() {
  local out="$1" cmdline="$2"
  cat > "$out" <<EOF
DEFAULT tinyalpine
PROMPT 0
TIMEOUT 50
LABEL tinyalpine
  KERNEL /boot/bzImage
  INITRD /boot/initramfs.cpio.zst
  APPEND $cmdline
EOF
}

# ta_write_grub_cfg FILE VOLID CMDLINE
# VOLID is escaped with ta_grub_quote() so the label stays one GRUB argument.
# grub-mkstandalone hardcodes prefix=(memdisk)/boot/grub, so the medium must be
# located with `search` before absolute paths can be used.
ta_write_grub_cfg() {
  local out="$1" volid="$2" cmdline="$3" label
  label="$(ta_grub_quote "$volid")"
  cat > "$out" <<EOF
set timeout=5
set default=0
menuentry "TinyAlpine" {
  # grub-mkstandalone hardcodes prefix=(memdisk)/boot/grub, so root must be
  # located explicitly before using paths that live on the ISO9660 medium.
  set tiny_root=
  search --no-floppy --set=tiny_root --file /boot/bzImage
  if [ -z "\$tiny_root" ]; then
    search --no-floppy --set=tiny_root --label "$label"
  fi
  set root=\$tiny_root
  linux /boot/bzImage $cmdline
  initrd /boot/initramfs.cpio.zst
}
EOF
}
