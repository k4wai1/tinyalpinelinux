#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# fixtures.sh - synthetic El Torito hybrid ISO images for the tests.
#
# The images are 1 MiB sparse files with a minimal ISO9660 Primary Volume
# Descriptor, an "EL TORITO SPECIFICATION" boot record, a boot catalog and
# (optionally) an MBR 0x55AA signature and a GPT "EFI PART" header. They are
# only meant to exercise the structural validators, not to boot.

ta_fx_zeros() {
  local i h=""
  for (( i = 0; i < $1; i++ )); do h+="00"; done
  printf '%s' "$h"
}

ta_fx_hex2bin() {
  local h="$1" i
  for (( i = 0; i < ${#h}; i += 2 )); do
    printf "\\$(printf '%03o' $(( 16#${h:i:2} )))"
  done
}

ta_fx_patch() { # file offset hex
  ta_fx_hex2bin "$3" | dd of="$1" bs=1 seek="$2" conv=notrunc 2>/dev/null
}

ta_fx_ascii() { # file offset text
  printf '%s' "$3" | dd of="$1" bs=1 seek="$2" conv=notrunc 2>/dev/null
}

ta_fx_boot_entry() { # indicator (decimal) -> 32-byte entry hex
  printf '%02x00%s' "$1" "$(ta_fx_zeros 30)"
}

ta_fx_section_header() { # platform (decimal) -> 32-byte header hex
  printf '91%02x0100%s' "$1" "$(ta_fx_zeros 28)"
}

ta_fx_validation() { # checksum_ok(0/1) -> 32-byte validation entry hex
  if [ "$1" -eq 1 ]; then
    printf '0100%saa5555aa' "$(ta_fx_zeros 26)"
  else
    printf '0100%s000055aa' "$(ta_fx_zeros 26)"
  fi
}

# ta_fx_iso OUT BIOS_IND EFI_IND EFI_MODE MBR CHECKSUM_OK
#   EFI_MODE: section | gpt | none
#   MBR:      1 writes 0x55AA at offset 510, 0 omits it
#   CHECKSUM_OK: 1 valid validation checksum, 0 wrong checksum
ta_fx_iso() {
  local out="$1" bios_ind="$2" efi_ind="$3" efi_mode="$4" mbr="$5" cksum="$6"
  local pvd=32768 torito=34816 cat=40960
  dd if=/dev/zero of="$out" bs=1024 count=1024 2>/dev/null

  # Primary Volume Descriptor (sector 16) and El Torito boot record (17).
  ta_fx_patch "$out" "$pvd" "00434430303101"
  ta_fx_patch "$out" "$torito" "00434430303101"
  ta_fx_ascii "$out" $(( torito + 7 )) "EL TORITO SPECIFICATION"
  ta_fx_patch "$out" $(( torito + 71 )) "14000000"   # catalog LBA 20

  [ "$mbr" -eq 1 ] && ta_fx_patch "$out" 510 "55aa"
  [ "$efi_mode" = "gpt" ] && ta_fx_ascii "$out" 512 "EFI PART"

  ta_fx_patch "$out" "$cat" "$(ta_fx_validation "$cksum")"
  ta_fx_patch "$out" $(( cat + 32 )) "$(ta_fx_boot_entry "$bios_ind")"
  if [ "$efi_mode" = "section" ]; then
    ta_fx_patch "$out" $(( cat + 64 )) "$(ta_fx_section_header 239)"
    ta_fx_patch "$out" $(( cat + 96 )) "$(ta_fx_boot_entry "$efi_ind")"
  fi
}
