#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# make-usb.sh - Safe bootable USB writer for TinyAlpine (Domain A / kernel).
#
# Writes a hybrid BIOS/UEFI ISO (produced by iso-builder, Domain E) to a
# whole block device using dd, after a battery of destructive-action
# safety checks. The ISO must be hybrid (isolinux/GRUB + EFI boot image);
# this tool does not build the ISO, only records it to the USB device.
#
# Safety guarantees:
#   * Target must be a whole block device (not a partition, not a file).
#   * Target must not be mounted, nor have any mounted children.
#   * Target must not back /, /boot, /boot/efi, /home, /var or any swap.
#   * Target must be writable and at least as large as the ISO.
#   * Target must not be a virtual device (loop/ram/zram/dm/md) by default.
#   * Explicit confirmation: type the device basename, unless --yes is used.
#   * --dry-run performs every check and prints the plan without writing.
#
# Usage:
#   sudo ./kernel/make-usb.sh --iso <file.iso> --device <whole-disk> [options]
#
# Options:
#   -i, --iso FILE        Hybrid ISO image to write (required).
#   -d, --device DEV      Whole-disk block device, e.g. /dev/sdb (required).
#   -y, --yes             Skip the interactive confirmation (dangerous).
#   -n, --dry-run         Run all safety checks, print plan, write nothing.
#       --verify          After writing, compare ISO sha256 with read-back.
#       --allow-virtual   Permit loop/ram/zram/dm/md targets (testing only).
#       --force-iso       Write even if the ISO9660 signature is missing.
#   -h, --help            Show this help.
#
# Exit codes: 0 ok, 1 runtime/abort, 2 usage error, 4 unsafe target.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
# shellcheck source=lib/iso-check.sh
. "$SCRIPT_DIR/lib/iso-check.sh"

ISO=""
DEV=""
ASSUME_YES=0
DRY_RUN=0
VERIFY=0
ALLOW_VIRTUAL=0
FORCE_ISO=0

log()  { printf '[usb] %s\n' "$*"; }
warn() { printf '[usb] WARN: %s\n' "$*" >&2; }
die()  { printf '[usb] ERROR: %s\n' "$*" >&2; exit "${2:-1}"; }
abort(){ printf '[usb] UNSAFE: %s\n' "$*" >&2; exit 4; }

usage() {
  awk 'NR == 1 {next} /^#/ {sub(/^# ?/, ""); print; next} {exit}' "${BASH_SOURCE[0]}"
}

# ---------------------------------------------------------------------------
# Hybrid ISO checks (ISO9660 PVD + El Torito + EFI boot image) live in
# kernel/lib/iso-check.sh so the tests can source them directly.
# ---------------------------------------------------------------------------

while [ $# -gt 0 ]; do
  case "$1" in
    -h|--help)        usage; exit 0 ;;
    -i|--iso)         [ $# -ge 2 ] || die "missing value for --iso" 2; ISO="$2"; shift ;;
    -d|--device)      [ $# -ge 2 ] || die "missing value for --device" 2; DEV="$2"; shift ;;
    -y|--yes)         ASSUME_YES=1 ;;
    -n|--dry-run)     DRY_RUN=1 ;;
    --verify)         VERIFY=1 ;;
    --allow-virtual)  ALLOW_VIRTUAL=1 ;;
    --force-iso)      FORCE_ISO=1 ;;
    *) die "unknown argument: $1 (try --help)" 2 ;;
  esac
  shift
done

[ -n "$ISO" ] || die "--iso is required (try --help)" 2
[ -n "$DEV" ] || die "--device is required (try --help)" 2

# ---------------------------------------------------------------------------
# Input validation
# ---------------------------------------------------------------------------
[ -e "$ISO" ] || die "ISO does not exist: $ISO"
[ -f "$ISO" ] || die "ISO is not a regular file: $ISO"
[ -r "$ISO" ] || die "ISO is not readable: $ISO"
ISO_REAL="$(readlink -f "$ISO")"
ISO_SIZE="$(stat -c '%s' "$ISO_REAL")"
[ "$ISO_SIZE" -gt 0 ] || die "ISO is empty: $ISO_REAL"

if [ "$FORCE_ISO" -eq 0 ]; then
  sig="$(od -An -tc -j 32769 -N5 "$ISO_REAL" 2>/dev/null | tr -d ' \n' || true)"
  if [ "$sig" != "CD001" ]; then
    abort "no ISO9660 signature at 0x8001 (got '${sig:-none}'); use --force-iso to override"
  fi
  log "ISO9660 signature OK"
  if ! ta_iso_check_hybrid "$ISO_REAL" "$ISO_SIZE"; then
    abort "ISO is not a hybrid BIOS/UEFI image (El Torito BIOS+EFI + MBR 0x55AA required); use --force-iso to override"
  fi
  log "hybrid El Torito/EFI boot structure OK"
fi

[ -e "$DEV" ] || die "device does not exist: $DEV"
[ -b "$DEV" ] || abort "not a block device: $DEV (whole disk required)"
DEV_REAL="$(readlink -f "$DEV")"
BASE="$(basename "$DEV_REAL")"
SYSFS="/sys/class/block/$BASE"
[ -d "$SYSFS" ] || abort "no sysfs entry for $DEV_REAL"

# ---------------------------------------------------------------------------
# Refuse partitions and virtual devices
# ---------------------------------------------------------------------------
if [ -f "$SYSFS/partition" ]; then
  abort "$DEV_REAL is a partition; pass the whole disk (e.g. /dev/sdb, not /dev/sdb1)"
fi

case "$BASE" in
  loop*|ram*|zram*|nbd*|dm-*|md*|sr*)
    if [ "$ALLOW_VIRTUAL" -eq 0 ]; then
      abort "$DEV_REAL looks virtual ($BASE); use --allow-virtual only for testing"
    else
      warn "virtual device allowed by request: $BASE"
    fi
    ;;
esac

# ---------------------------------------------------------------------------
# Writable / read-only check
# ---------------------------------------------------------------------------
[ -w "$DEV_REAL" ] || abort "device is not writable: $DEV_REAL"
if [ -r "$SYSFS/ro" ] && [ "$(cat "$SYSFS/ro")" = "1" ]; then
  abort "device is read-only: $DEV_REAL"
fi

# ---------------------------------------------------------------------------
# Mounted check (device and all children)
# ---------------------------------------------------------------------------
if command -v lsblk >/dev/null 2>&1; then
  mounted="$(lsblk -nrpo NAME,MOUNTPOINT "$DEV_REAL" 2>/dev/null \
             | awk 'NF >= 2 && $2 != "" {print $1" -> "$2}')"
else
  mounted="$(awk -v d="$DEV_REAL" '$1 == d || index($1, d) == 1 {print $1" -> "$2}' \
             /proc/mounts 2>/dev/null || true)"
fi
if [ -n "$mounted" ]; then
  printf '%s\n' "$mounted" >&2
  abort "$DEV_REAL (or a partition of it) is mounted; unmount everything first"
fi

# ---------------------------------------------------------------------------
# Refuse the system disk
# ---------------------------------------------------------------------------
if ! command -v findmnt >/dev/null 2>&1 || ! command -v lsblk >/dev/null 2>&1; then
  abort "findmnt and lsblk are required to prove this is not the system disk"
fi

system_disks() {
  local mnt src pk
  for mnt in / /boot /boot/efi /home /var; do
    src="$(findmnt -n -o SOURCE --target "$mnt" 2>/dev/null || true)"
    [ -n "$src" ] || continue
    [ -b "$src" ] || continue
    pk="$(lsblk -no PKNAME "$src" 2>/dev/null | head -1 || true)"
    if [ -n "$pk" ]; then printf '/dev/%s\n' "$pk"; else readlink -f "$src"; fi
  done
  awk 'NR > 1 && $1 ~ /^\/dev\// {print $1}' /proc/swaps 2>/dev/null \
    | while read -r sw; do
        [ -b "$sw" ] || continue
        pk="$(lsblk -no PKNAME "$sw" 2>/dev/null | head -1 || true)"
        if [ -n "$pk" ]; then printf '/dev/%s\n' "$pk"; else readlink -f "$sw"; fi
      done
}

while read -r sd; do
  [ -n "$sd" ] || continue
  if [ "$(readlink -f "$sd")" = "$DEV_REAL" ]; then
    abort "$DEV_REAL is the system disk ($sd); refusing to destroy the running host"
  fi
done < <(system_disks | sort -u)

# ---------------------------------------------------------------------------
# Capacity check
# ---------------------------------------------------------------------------
if command -v blockdev >/dev/null 2>&1; then
  DEV_BYTES="$(blockdev --getsize64 "$DEV_REAL" 2>/dev/null || echo 0)"
fi
if [ -z "${DEV_BYTES:-}" ] || [ "${DEV_BYTES:-0}" -eq 0 ]; then
  sectors="$(cat "$SYSFS/size" 2>/dev/null || echo 0)"
  DEV_BYTES=$(( sectors * 512 ))
fi
[ "$DEV_BYTES" -gt 0 ] || abort "cannot determine size of $DEV_REAL"
if [ "$DEV_BYTES" -lt "$ISO_SIZE" ]; then
  abort "device too small ($DEV_BYTES B) for ISO ($ISO_SIZE B)"
fi

# ---------------------------------------------------------------------------
# Summary + confirmation
# ---------------------------------------------------------------------------
read_sys() { cat "$SYSFS/device/$1" 2>/dev/null || echo "unknown"; }
MODEL="$(read_sys model)"
SERIAL="$(read_sys serial)"
HUMAN_SIZE="$(numfmt --to=iec --suffix=B "$DEV_BYTES" 2>/dev/null || echo "$DEV_BYTES B")"
ISO_HUMAN="$(numfmt --to=iec --suffix=B "$ISO_SIZE" 2>/dev/null || echo "$ISO_SIZE B")"
ISO_SHA="$(sha256sum "$ISO_REAL" | awk '{print $1}')"

echo
echo "  ISO    : $ISO_REAL"
echo "           $ISO_HUMAN  sha256=$ISO_SHA"
echo "  TARGET : $DEV_REAL  ($BASE)"
echo "           model=${MODEL% }  serial=${SERIAL% }  size=$HUMAN_SIZE"
echo
warn "ALL DATA on $DEV_REAL will be IRREVERSIBLY DESTROYED."

if [ "$DRY_RUN" -eq 1 ]; then
  log "dry-run: all safety checks passed; nothing written"
  printf '  would run: dd if=%q of=%q bs=4M conv=fsync status=progress && sync\n' \
    "$ISO_REAL" "$DEV_REAL"
  exit 0
fi

[ "$EUID" -eq 0 ] || die "must run as root to write a block device (or use --dry-run)"

if [ "$ASSUME_YES" -eq 0 ]; then
  [ -t 0 ] || die "no TTY for confirmation; re-run interactively or pass --yes"
  printf 'Type the device name (%s) to continue: ' "$BASE"
  read -r reply
  [ "$reply" = "$BASE" ] || die "confirmation did not match; aborted"
fi

# ---------------------------------------------------------------------------
# Write
# ---------------------------------------------------------------------------
log "writing ISO to $DEV_REAL"
dd if="$ISO_REAL" of="$DEV_REAL" bs=4M conv=fsync status=progress \
  || die "dd failed"
sync

if ! command -v blockdev >/dev/null 2>&1 || ! blockdev --rereadpt "$DEV_REAL" 2>/dev/null; then
  warn "could not re-read the partition table; remove and replug the device"
fi

# ---------------------------------------------------------------------------
# Optional verification
# ---------------------------------------------------------------------------
if [ "$VERIFY" -eq 1 ]; then
  log "verifying: comparing sha256 of ISO with the first $ISO_SIZE bytes of $DEV_REAL"
  BACK_SHA="$(head -c "$ISO_SIZE" "$DEV_REAL" | sha256sum | awk '{print $1}')"
  if [ "$BACK_SHA" = "$ISO_SHA" ]; then
    log "verify OK: $BACK_SHA"
  else
    die "verify FAILED: ISO=$ISO_SHA back=$BACK_SHA"
  fi
fi

log "done. Remove the device safely (sync already issued)."
