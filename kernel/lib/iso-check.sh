#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# iso-check.sh - El Torito / hybrid ISO structure validation (Domain A).
#
# Sourceable library used by kernel/make-usb.sh and by the tests. It does
# not touch the filesystem beyond reading the candidate image.
#
# El Torito 1.0 field values (authoritative):
#   Validation entry  (offset 0 of a catalog): byte 0 = 0x01, byte 1 =
#     platform (0x00 = 80x86 BIOS, 0xEF = EFI), bytes 30-31 = 0x55 0xAA.
#   Initial/default entry and section entries: byte 0 = 0x88 (bootable)
#     or 0x00 (not bootable).
#   Section header entry: byte 0 = 0x90 (more headers follow) or 0x91
#     (final header), byte 1 = platform for the section entries that follow.
#
# Note: 0x88 (decimal 136) is the *bootable* indicator. 0x91 (decimal 145)
# is a section header, not a boot entry. 0x98 (decimal 152) is not defined
# by the specification. See docs/reports/REPORT-010-boot-and-usb-hardening.md
# and EDK2 MdePkg/Include/IndustryStandard/ElTorito.h.

TA_ET_ID_VALIDATION=1        # 0x01
TA_ET_ID_NOT_BOOTABLE=0      # 0x00
TA_ET_ID_BOOTABLE=136        # 0x88
TA_ET_ID_SECTION_MORE=144    # 0x90
TA_ET_ID_SECTION_FINAL=145   # 0x91
TA_ET_PLATFORM_BIOS=0        # 0x00
TA_ET_PLATFORM_EFI=239       # 0xEF

ta_iso_warn() { printf '[iso] WARN: %s\n' "$*" >&2; }

ta_iso_byte_at() { # file offset
  od -An -tu1 -j "$2" -N1 "$1" 2>/dev/null | tr -d ' \n'
}

ta_iso_u32_le_at() { # file offset -> little-endian u32
  local b0 b1 b2 b3
  b0="$(ta_iso_byte_at "$1" "$2")"
  b1="$(ta_iso_byte_at "$1" $(( $2 + 1 )))"
  b2="$(ta_iso_byte_at "$1" $(( $2 + 2 )))"
  b3="$(ta_iso_byte_at "$1" $(( $2 + 3 )))"
  [ -n "$b0" ] && [ -n "$b1" ] && [ -n "$b2" ] && [ -n "$b3" ] || return 1
  echo $(( b0 + b1 * 256 + b2 * 65536 + b3 * 16777216 ))
}

ta_iso_has_el_torito_id() { # volume descriptor offset
  local id
  id="$(dd if="$1" bs=1 skip=$(( $2 + 7 )) count=32 status=none 2>/dev/null \
        | tr -d '\000' | sed 's/[[:space:]]*$//')"
  [ "$id" = "EL TORITO SPECIFICATION" ]
}

ta_iso_entry_is_bootable() { # indicator byte (decimal)
  [ "$1" = "$TA_ET_ID_BOOTABLE" ]
}

# ta_iso_validation_ok FILE OFFSET
# Enforce the 0x55AA key and the 16-bit word checksum of a validation entry
# (the words must sum to 0 mod 65536). od -tu2 uses host endianness, which is
# little-endian on the x86_64 hosts TinyAlpine targets.
ta_iso_validation_ok() {
  local iso="$1" off="$2" key words sum count
  key="$(od -An -tx1 -j $(( off + 30 )) -N2 "$iso" 2>/dev/null | tr -d ' \n')"
  [ "$key" = "55aa" ] || return 1
  words="$(od -An -tu2 -v -j "$off" -N32 "$iso" 2>/dev/null \
           | awk '{for (i = 1; i <= NF; i++) s += $i; n += NF} END {print (s % 65536) " " n}')"
  sum="${words% *}"
  count="${words#* }"
  [ "$count" = "16" ] || return 1
  [ "$sum" = "0" ]
}

# ta_iso_check_hybrid ISO SIZE
# Accept only a hybrid image that carries an ISO9660 El Torito catalog with
# a bootable BIOS entry, a bootable EFI entry (section platform 0xEF or a GPT
# with an EFI system partition), and the MBR 0x55AA signature.
ta_iso_check_hybrid() {
  local iso="$1" size="$2"
  local base=32768 sector off type catalog="" cat_off=0
  local eoff id platform
  local has_boot=0 has_bios=0 has_efi=0 has_mbr=0

  [ -f "$iso" ] || return 1

  if [ "$(od -An -tx1 -j 510 -N2 "$iso" 2>/dev/null | tr -d ' \n')" = "55aa" ]; then
    has_mbr=1
  fi

  for (( sector = 0; sector < 16; sector++ )); do
    off=$(( base + sector * 2048 ))
    [ "$off" -lt "$size" ] || break
    type="$(ta_iso_byte_at "$iso" "$off")"
    [ "$type" = "255" ] && break
    if [ "$type" = "0" ] && ta_iso_has_el_torito_id "$iso" "$off"; then
      catalog="$(ta_iso_u32_le_at "$iso" $(( off + 71 )))" || return 1
      cat_off=$(( catalog * 2048 ))
      [ "$cat_off" -gt 0 ] && [ $(( cat_off + 32 )) -le "$size" ] || return 1
      break
    fi
  done
  [ -n "$catalog" ] || { ta_iso_warn "no El Torito boot record found"; return 1; }

  # The validation entry's platform applies to the initial/default entry;
  # each section header entry switches the platform for the entries after it.
  platform="$TA_ET_PLATFORM_BIOS"
  for (( eoff = 0; eoff < 64; eoff++ )); do
    off=$(( cat_off + eoff * 32 ))
    [ $(( off + 32 )) -le "$size" ] || break
    id="$(ta_iso_byte_at "$iso" "$off")"
    case "$id" in
      "$TA_ET_ID_VALIDATION")
        ta_iso_validation_ok "$iso" "$off" \
          || { ta_iso_warn "invalid El Torito validation entry (key/checksum)"; return 1; }
        platform="$(ta_iso_byte_at "$iso" $(( off + 1 )))"
        ;;
      "$TA_ET_ID_SECTION_MORE"|"$TA_ET_ID_SECTION_FINAL")
        platform="$(ta_iso_byte_at "$iso" $(( off + 1 )))"
        ;;
      "$TA_ET_ID_BOOTABLE")
        has_boot=1
        [ "$platform" = "$TA_ET_PLATFORM_BIOS" ] && has_bios=1
        [ "$platform" = "$TA_ET_PLATFORM_EFI" ] && has_efi=1
        ;;
      "$TA_ET_ID_NOT_BOOTABLE")
        ;;
      *)
        break
        ;;
    esac
  done

  if [ "$has_efi" -eq 0 ] \
     && [ "$(od -An -tx1 -j 512 -N8 "$iso" 2>/dev/null | tr -d ' \n')" = "4546492050415254" ]; then
    has_efi=1
  fi

  [ "$has_boot" -eq 1 ] || { ta_iso_warn "El Torito catalog has no bootable (0x88) entry"; return 1; }
  [ "$has_bios" -eq 1 ] || { ta_iso_warn "El Torito catalog has no bootable BIOS entry"; return 1; }
  [ "$has_efi" -eq 1 ]  || { ta_iso_warn "no bootable EFI entry (El Torito platform 0xEF or GPT)"; return 1; }
  [ "$has_mbr" -eq 1 ]  || { ta_iso_warn "no hybrid MBR signature (0x55AA at offset 510)"; return 1; }
  return 0
}
