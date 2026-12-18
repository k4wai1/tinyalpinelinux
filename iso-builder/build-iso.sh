#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# build-iso.sh - assemble the official TinyAlpine hybrid BIOS/UEFI ISO.
#
# Inputs:
#   * Linux bzImage built with kernel/build.sh (REPORT-003)
#   * core-rs init built for x86_64-unknown-linux-musl (REPORT-004)
#   * a static (or musl-linked) busybox
#   * the root SquashFS module (and optional extra *.sqfs extensions)
#
# Output: a BIOS+UEFI hybrid ISO (isolinux El Torito + GRUB EFI + isohybrid
# MBR/GPT), a .sha256 file and a manifest with input digests and sizes.
#
# Extension placement:
#   default        images are embedded in the initramfs under /ext (simple,
#                  works with the unmodified core-rs init, but consumes RAM).
#   --medium       images stay on the ISO under /ext; a tiny pre-init mounts
#                  the medium and hands over to core-rs init. Requires
#                  CONFIG_ISO9660_FS=y (or the module inside the initramfs).
#
# Kernel modules (--module FILE) are forwarded to build-initramfs.sh so the
# initramfs can carry drivers the kernel ships as =m (e.g. ATA/AHCI for a real
# -cdrom boot).
#
# Usage:
#   build-iso.sh --kernel FILE --init FILE --busybox FILE \
#                (--root FILE | --root-dir DIR) [--extension FILE]... \
#                [--module FILE]... \
#                [--medium] [--kernel-config FILE] [options]
#
# Exit codes: 0 ok, 1 verification error, 2 usage error, 3 missing tools.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
# shellcheck source=../extensions/lib/common.sh
. "$SCRIPT_DIR/../extensions/lib/common.sh"
# shellcheck source=lib/contract.sh
. "$SCRIPT_DIR/lib/contract.sh"
# shellcheck source=lib/volume-id.sh
. "$SCRIPT_DIR/lib/volume-id.sh"
# shellcheck source=lib/boot-config.sh
. "$SCRIPT_DIR/lib/boot-config.sh"

KERNEL=""
INIT_BIN=""
BUSYBOX=""
ROOT=""
ROOT_DIR=""
KERNEL_CONFIG=""
OUT_DIR="${TINYALPINE_ISO_OUT:-/tmp/opencode/sprint2-iso/iso-out}"
SCRATCH="${TINYALPINE_ISO_SCRATCH:-/tmp/opencode/sprint2-iso/iso}"
MODE="embedded"
KEEP=0
CHECK=0
CLEAN=0
ALLOW_LARGE=0
ALLOW_UNKNOWN_ISO=0
MAX_EMBED_BYTES=134217728
VOLID="TINYALPINE"
ISO_NAME=""
CMDLINE_EXTRA=""
EXTS=()
MODULES=()

SYSLINUX_DIR="${SYSLINUX_DIR:-}"
if [ -z "$SYSLINUX_DIR" ]; then
  for d in /usr/share/syslinux /usr/lib/syslinux /usr/lib/ISOLINUX /usr/share/ISOLINUX; do
    if [ -d "$d" ]; then SYSLINUX_DIR="$d"; break; fi
  done
fi
SYSLINUX_DIR="${SYSLINUX_DIR:-/usr/share/syslinux}"

usage() {
  awk 'NR == 1 {next} /^#/ {sub(/^# ?/, ""); print; next} {exit}' "${BASH_SOURCE[0]}"
}

while [ $# -gt 0 ]; do
  case "$1" in
    -h|--help)        usage; exit 0 ;;
    -k|--kernel)      [ $# -ge 2 ] || ta_die "--kernel needs a value" 2; KERNEL="$2"; shift ;;
    -i|--init)        [ $# -ge 2 ] || ta_die "--init needs a value" 2; INIT_BIN="$2"; shift ;;
    -b|--busybox)     [ $# -ge 2 ] || ta_die "--busybox needs a value" 2; BUSYBOX="$2"; shift ;;
    -r|--root)        [ $# -ge 2 ] || ta_die "--root needs a value" 2; ROOT="$2"; shift ;;
    --root-dir)       [ $# -ge 2 ] || ta_die "--root-dir needs a value" 2; ROOT_DIR="$2"; shift ;;
    -e|--extension)   [ $# -ge 2 ] || ta_die "--extension needs a value" 2; EXTS+=("$2"); shift ;;
    -m|--module)      [ $# -ge 2 ] || ta_die "--module needs a value" 2; MODULES+=("$2"); shift ;;
    --kernel-config)  [ $# -ge 2 ] || ta_die "--kernel-config needs a value" 2; KERNEL_CONFIG="$2"; shift ;;
    -o|--out)         [ $# -ge 2 ] || ta_die "--out needs a value" 2; OUT_DIR="$2"; shift ;;
    --scratch)        [ $# -ge 2 ] || ta_die "--scratch needs a value" 2; SCRATCH="$2"; shift ;;
    --medium)         MODE="medium" ;;
    --check)          CHECK=1 ;;
    --allow-large-embed)   ALLOW_LARGE=1 ;;
    --allow-unknown-iso9660) ALLOW_UNKNOWN_ISO=1 ;;
    --max-embed-bytes)     [ $# -ge 2 ] || ta_die "--max-embed-bytes needs a value" 2; MAX_EMBED_BYTES="$2"; shift ;;
    --volume-id)      [ $# -ge 2 ] || ta_die "--volume-id needs a value" 2; VOLID="$2"; shift ;;
    --iso-name)       [ $# -ge 2 ] || ta_die "--iso-name needs a value" 2; ISO_NAME="$2"; shift ;;
    --cmdline-extra)  [ $# -ge 2 ] || ta_die "--cmdline-extra needs a value" 2; CMDLINE_EXTRA="$2"; shift ;;
    --keep)           KEEP=1 ;;
    --clean)          CLEAN=1 ;;
    *) ta_die "unknown argument: $1 (try --help)" 2 ;;
  esac
  shift
done

SCRATCH="$(ta_guard_scratch "$SCRATCH")"
ta_volid_validate "$VOLID" \
  || ta_die "invalid --volume-id '$VOLID' (1-32 printable ASCII chars, no '/', no leading '-')" 2
VOLID_SLUG="$(ta_volid_slug "$VOLID")"
if [ "$CLEAN" -eq 1 ]; then
  rm -rf "$SCRATCH"
  ta_log "removed $SCRATCH"
  exit 0
fi

WORK="$SCRATCH/work"
ISODIR="$WORK/iso"
if [ -n "$ISO_NAME" ]; then
  case "$ISO_NAME" in
    ""|*/*|..|.|-*|*[[:space:]]*) ta_die "invalid --iso-name '$ISO_NAME' (no '/', no '..', no whitespace, no leading '-')" 2 ;;
  esac
  case "$ISO_NAME" in
    *.iso) ;;
    *) ISO_NAME="$ISO_NAME.iso" ;;
  esac
  OUT="$OUT_DIR/$ISO_NAME"
else
  OUT="$OUT_DIR/tinyalpine-${VOLID_SLUG}.iso"
fi
CMDLINE=""

tool_paths() {
  ISOHDPFX="$SYSLINUX_DIR/isohdpfx.bin"
  ISOLINUX_BIN="$SYSLINUX_DIR/isolinux.bin"
  LDLINUX_C32="$SYSLINUX_DIR/ldlinux.c32"
}

require_tools() {
  ta_require xorriso cpio zstd od sha256sum file readelf \
             grub-mkstandalone mkfs.fat mmd mcopy mdir
  if [ "$MODE" = "embedded" ] || [ -n "$ROOT_DIR" ]; then
    ta_require mksquashfs
  fi
  tool_paths
  [ -f "$ISOHDPFX" ] || ta_die "missing syslinux isohdpfx.bin under $SYSLINUX_DIR"
  [ -f "$ISOLINUX_BIN" ] || ta_die "missing syslinux isolinux.bin under $SYSLINUX_DIR"
  [ -f "$LDLINUX_C32" ] || ta_die "missing syslinux ldlinux.c32 under $SYSLINUX_DIR"
}

check_kernel() {
  local boot hdrs
  [ -f "$KERNEL" ] || ta_die "kernel not found: $KERNEL"
  boot="$(od -An -tx1 -j 510 -N 2 "$KERNEL" | tr -d ' \n')"
  hdrs="$(od -An -tx1 -j 514 -N 4 "$KERNEL" | tr -d ' \n')"
  [ "$boot" = "55aa" ] || ta_die "not a bootable x86 image (0x55aa missing): $KERNEL"
  [ "$hdrs" = "48647253" ] || ta_die "bzImage header 'HdrS' missing at 0x202: $KERNEL"
  ta_log "kernel OK: $(basename "$KERNEL") ($(stat -c '%s' "$KERNEL") bytes)"
}

check_init() {
  [ -f "$INIT_BIN" ] || ta_die "init binary not found: $INIT_BIN"
  file "$INIT_BIN" | grep 'ELF 64-bit' >/dev/null || ta_die "init is not a 64-bit ELF"
  readelf -h "$INIT_BIN" 2>/dev/null | grep 'Advanced Micro Devices X86-64' >/dev/null \
    || ta_die "init is not an x86-64 ELF"
  [ -x "$INIT_BIN" ] || ta_die "init is not executable"
}

check_busybox() {
  [ -f "$BUSYBOX" ] || ta_die "busybox not found: $BUSYBOX"
  [ -x "$BUSYBOX" ] || ta_die "busybox is not executable"
  "$BUSYBOX" true >/dev/null 2>&1 || ta_die "busybox cannot run on this host"
}

check_kernel_config() {
  [ -n "$KERNEL_CONFIG" ] || return 0
  [ -f "$KERNEL_CONFIG" ] || ta_die "kernel config not found: $KERNEL_CONFIG"
  local key
  for key in CONFIG_SQUASHFS=y CONFIG_OVERLAY_FS=y CONFIG_BLK_DEV_LOOP=y \
             CONFIG_ZRAM=y CONFIG_RD_ZSTD=y CONFIG_TMPFS=y CONFIG_DEVTMPFS=y; do
    grep -qxF "$key" "$KERNEL_CONFIG" \
      || ta_die "kernel config missing invariant: $key"
  done
  if [ "$MODE" = "medium" ]; then
    if grep -qxF 'CONFIG_ISO9660_FS=y' "$KERNEL_CONFIG"; then
      ta_log "kernel config: ISO9660 built in (medium mode OK)"
    elif grep -qxF 'CONFIG_ISO9660_FS=m' "$KERNEL_CONFIG" && [ "$ALLOW_UNKNOWN_ISO" -eq 1 ]; then
      ta_warn "ISO9660 is a module and is not included; medium mount may fail"
    else
      ta_die "medium mode needs CONFIG_ISO9660_FS=y (or --allow-unknown-iso9660 for a module)"
    fi
  fi
}

prepare_root() {
  if [ -n "$ROOT" ] && [ -n "$ROOT_DIR" ]; then
    ta_die "use either --root or --root-dir, not both" 2
  fi
  if [ -z "$ROOT" ] && [ -z "$ROOT_DIR" ]; then
    ta_die "one of --root or --root-dir is required" 2
  fi
  if [ -n "$ROOT_DIR" ]; then
    [ -d "$ROOT_DIR" ] || ta_die "root directory not found: $ROOT_DIR"
    ROOT="$WORK/root.sqfs"
    ta_mksquashfs "$ROOT_DIR" "$ROOT"
  fi
  ta_check_sqfs "$ROOT"
  ta_log "root squashfs OK: $(basename "$ROOT") ($(ta_sqfs_bytes "$ROOT") bytes)"
}

check_media_support() {
  [ "$MODE" = "medium" ] || return 0
  if [ -z "$KERNEL_CONFIG" ]; then
    if [ "$ALLOW_UNKNOWN_ISO" -eq 0 ]; then
      ta_die "medium mode requires --kernel-config with CONFIG_ISO9660_FS=y (or --allow-unknown-iso9660)"
    fi
    ta_warn "medium mode without kernel config: ISO9660 support is unverified"
  fi
}

build_initramfs() {
  local args=(--init "$INIT_BIN" --busybox "$BUSYBOX" --out "$WORK/initramfs.cpio.zst")
  if [ "$MODE" = "medium" ]; then
    args+=(--media)
  else
    args+=(--extension "$ROOT")
    local ext total
    total="$(ta_sqfs_bytes "$ROOT")"
    for ext in "${EXTS[@]}"; do
      [ -f "$ext" ] || ta_die "extension not found: $ext"
      ta_check_sqfs "$ext"
      total=$((total + $(ta_sqfs_bytes "$ext")))
      args+=(--extension "$ext")
    done
    if [ "$total" -gt "$MAX_EMBED_BYTES" ] && [ "$ALLOW_LARGE" -eq 0 ]; then
      ta_die "embedded extensions total $total bytes > $MAX_EMBED_BYTES; use --medium (needs ISO9660=y) or --allow-large-embed"
    fi
  fi
  local module
  for module in "${MODULES[@]}"; do
    args+=(--module "$module")
  done
  ta_log "building initramfs ($MODE layout)"
  SOURCE_DATE_EPOCH="$SOURCE_DATE_EPOCH" bash "$SCRIPT_DIR/build-initramfs.sh" "${args[@]}"
}

build_cmdline() {
  local images=("$ROOT")
  local img list=""
  for img in "${EXTS[@]}"; do images+=("$img"); done
  for img in "${images[@]}"; do
    list+=" tinyalpine.ext=/ext/$(basename "$img")"
  done
  # Free-form kernel command line additions (e.g. tinyalpine.mode=server).
  case "$CMDLINE_EXTRA" in
    *'
'*) ta_die "--cmdline-extra must be a single line" 2 ;;
  esac
  CMDLINE="console=tty0 console=ttyS0,115200 loglevel=4 panic=-1 zswap.enabled=0 printk.devkmsg=on${list}"
  if [ -n "$CMDLINE_EXTRA" ]; then
    CMDLINE="$CMDLINE $CMDLINE_EXTRA"
  fi
  ta_log "cmdline:$CMDLINE"
}

write_boot_configs() {
  mkdir -p "$ISODIR/boot/grub" "$ISODIR/isolinux" "$ISODIR/EFI/BOOT"
  cp "$KERNEL" "$ISODIR/boot/bzImage"
  cp "$WORK/initramfs.cpio.zst" "$ISODIR/boot/initramfs.cpio.zst"
  cp "$ISOLINUX_BIN" "$ISODIR/isolinux/isolinux.bin"
  cp "$LDLINUX_C32" "$ISODIR/isolinux/ldlinux.c32"

  ta_write_isolinux_cfg "$ISODIR/isolinux/isolinux.cfg" "$CMDLINE"
  ta_write_grub_cfg "$ISODIR/boot/grub/grub.cfg" "$VOLID" "$CMDLINE"
  [ -f "$ISODIR/boot/grub/grub.cfg" ] || ta_die "failed to write grub.cfg"
}

build_efi_image() {
  local efi="$WORK/BOOTX64.EFI"
  local efi_img="$ISODIR/boot/efi.img"
  local grub_cfg="$ISODIR/boot/grub/grub.cfg"
  local modules="normal linux echo test search search_label search_fs_file \
part_gpt part_msdos iso9660 fat configfile all_video"
  ta_check_grub_cfg "$grub_cfg"
  ta_log "building GRUB EFI standalone"
  grub-mkstandalone --format=x86_64-efi --output="$efi" \
    --modules="$modules" --locales="" --themes="" --fonts="" \
    "boot/grub/grub.cfg=$grub_cfg" >/dev/null \
    || ta_die "grub-mkstandalone failed"
  [ -s "$efi" ] || ta_die "GRUB EFI image is empty"
  [ "$(od -An -tx1 -N2 "$efi" | tr -d ' \n')" = "4d5a" ] \
    || ta_die "GRUB EFI image is not an MZ executable"

  local efi_size total fat
  efi_size="$(stat -c '%s' "$efi")"
  total=$((efi_size + 1048576))
  total=$(((total + 1048575) / 1048576 * 1048576))
  [ "$total" -lt 4194304 ] && total=4194304 || true
  if [ "$total" -gt 33554432 ]; then fat=32; else fat=16; fi
  if [ "$total" -le 16777216 ]; then fat=12; fi
  rm -f "$efi_img"
  truncate -s "$total" "$efi_img"
  mkfs.fat -F "$fat" -n TINYALPINE -i 54504c4e --invariant "$efi_img" >/dev/null \
    || ta_die "mkfs.fat failed for EFI image"
  mmd -i "$efi_img" ::/EFI ::/EFI/BOOT >/dev/null || ta_die "mmd failed"
  mcopy -i "$efi_img" -o "$efi" ::/EFI/BOOT/BOOTX64.EFI >/dev/null \
    || ta_die "mcopy failed"
  mdir -i "$efi_img" ::/EFI/BOOT/BOOTX64.EFI >/dev/null \
    || ta_die "EFI image verification failed"
  ta_log "EFI FAT image: $total bytes (FAT$fat)"
}

stage_medium_extensions() {
  [ "$MODE" = "medium" ] || return 0
  mkdir -p "$ISODIR/ext"
  cp "$ROOT" "$ISODIR/ext/$(basename "$ROOT")"
  local ext
  for ext in "${EXTS[@]}"; do
    cp "$ext" "$ISODIR/ext/$(basename "$ext")"
  done
}

normalize_iso_times() {
  find "$ISODIR" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} + 2>/dev/null || \
    find "$ISODIR" -exec touch -d "@$SOURCE_DATE_EPOCH" {} + 2>/dev/null || \
    find "$ISODIR" -exec touch -h -t 202501010000.00 {} + 2>/dev/null || \
    find "$ISODIR" -exec touch -t 202501010000.00 {} +
}

build_hybrid_iso() {
  mkdir -p "$OUT_DIR"
  rm -f "$OUT"
  ta_log "running xorriso (isohybrid MBR + El Torito BIOS/UEFI)"
  xorriso -as mkisofs \
    -iso-level 3 -rock -joliet -joliet-long -full-iso9660-filenames \
    -volid "$VOLID" \
    -isohybrid-mbr "$ISOHDPFX" \
    -c isolinux/boot.cat \
    -b isolinux/isolinux.bin -no-emul-boot -boot-load-size 4 -boot-info-table \
    -eltorito-alt-boot -e boot/efi.img -no-emul-boot \
    -isohybrid-gpt-basdat \
    -o "$OUT" "$ISODIR" >/dev/null 2>&1 \
    || ta_die "xorriso failed"
}

verify_iso() {
  local sig mbr torito f
  [ -s "$OUT" ] || ta_die "ISO was not produced: $OUT"
  sig="$(od -An -c -j 32769 -N5 "$OUT" | tr -d ' \n')"
  [ "$sig" = "CD001" ] || ta_die "ISO9660 signature missing at 0x8001"
  mbr="$(od -An -tx1 -j 510 -N2 "$OUT" | tr -d ' \n')"
  [ "$mbr" = "55aa" ] || ta_die "hybrid MBR boot signature missing"
  for f in /boot/bzImage /boot/initramfs.cpio.zst /boot/grub/grub.cfg \
           /boot/efi.img; do
    if ! xorriso -indev "$OUT" -find "$f" -exec echo 2>/dev/null \
         | grep -F "$f" >/dev/null; then
      ta_die "ISO is missing required file: $f"
    fi
  done
  rm -f "$WORK/verify-grub.cfg" "$WORK/verify-efi.img"
  xorriso -osirrox on -indev "$OUT" -extract /boot/grub/grub.cfg \
    "$WORK/verify-grub.cfg" >/dev/null 2>&1 \
    || ta_die "cannot extract grub.cfg from the ISO"
  ta_check_grub_cfg "$WORK/verify-grub.cfg"
  xorriso -osirrox on -indev "$OUT" -extract /boot/efi.img \
    "$WORK/verify-efi.img" >/dev/null 2>&1 \
    || ta_die "cannot extract efi.img from the ISO"
  mdir -i "$WORK/verify-efi.img" ::/EFI/BOOT/BOOTX64.EFI >/dev/null 2>&1 \
    || ta_die "efi.img does not contain EFI/BOOT/BOOTX64.EFI"
  torito="$(xorriso -indev "$OUT" -report_el_torito plain 2>/dev/null || true)"
  ta_check_torito "$torito"
  ( cd "$OUT_DIR" && sha256sum "$(basename "$OUT")" > "$(basename "$OUT").sha256" )
}

write_manifest() {
  local manifest
  manifest="$OUT_DIR/$(basename "$OUT" .iso).manifest.txt"
  {
    echo "TINYALPINE-ISO 1"
    echo "iso          $(basename "$OUT")"
    echo "iso_bytes    $(stat -c '%s' "$OUT")"
    echo "iso_sha256   $(ta_sha256 "$OUT")"
    echo "volume_id    $VOLID"
    echo "mode         $MODE"
    echo "cmdline      $CMDLINE"
    echo "built_epoch  $SOURCE_DATE_EPOCH"
    echo "kernel       $(basename "$KERNEL") $(ta_sha256 "$KERNEL") $(stat -c '%s' "$KERNEL")"
    echo "init         $(basename "$INIT_BIN") $(ta_sha256 "$INIT_BIN") $(stat -c '%s' "$INIT_BIN")"
    echo "busybox      $(basename "$BUSYBOX") $(ta_sha256 "$BUSYBOX") $(stat -c '%s' "$BUSYBOX")"
    echo "root         $(basename "$ROOT") $(ta_sha256 "$ROOT") $(ta_sqfs_bytes "$ROOT")"
    local ext module
    for ext in "${EXTS[@]}"; do
      echo "extension    $(basename "$ext") $(ta_sha256 "$ext") $(ta_sqfs_bytes "$ext")"
    done
    for module in "${MODULES[@]}"; do
      echo "module       $(basename "$module") $(ta_sha256 "$module") $(stat -c '%s' "$module")"
    done
    echo "xorriso      $(xorriso -version 2>&1 | awk 'NR == 1 {print}')"
    if ta_have mksquashfs; then
      echo "mksquashfs   $(mksquashfs -version 2>/dev/null | awk 'NR == 1 {print}')"
    else
      echo "mksquashfs   unavailable (not needed when --root is prebuilt)"
    fi
    echo "grub         $(grub-mkstandalone --version 2>/dev/null | head -1)"
  } > "$manifest"
  ta_log "manifest: $manifest"
}

size_report() {
  local ext bytes
  echo
  echo "TinyAlpine ISO size report"
  for pair in "kernel:$KERNEL" "initramfs:$WORK/initramfs.cpio.zst" "root:$ROOT"; do
    bytes="$(stat -c '%s' "${pair#*:}")"
    printf '  %-28s %12s B  %s\n' "${pair%%:*}" "$bytes" "$(ta_human "$bytes")"
  done
  for ext in "${EXTS[@]}"; do
    bytes="$(stat -c '%s' "$ext")"
    printf '  %-28s %12s B  %s\n' "ext $(basename "$ext")" "$bytes" "$(ta_human "$bytes")"
  done
  bytes="$(stat -c '%s' "$ISODIR/boot/efi.img")"
  printf '  %-28s %12s B  %s\n' "EFI image" "$bytes" "$(ta_human "$bytes")"
  bytes="$(stat -c '%s' "$OUT")"
  printf '  %-28s %12s B  %s\n' "ISO total" "$bytes" "$(ta_human "$bytes")"
  printf '  %-28s %12s\n' "ISO sha256" "$(ta_sha256 "$OUT")"
}

check_mode() {
  echo "TinyAlpine ISO builder - static readiness"
  echo "  syslinux : $SYSLINUX_DIR"
  echo "  out      : $OUT_DIR"
  echo "  mode     : $MODE"
  echo
  local missing_count=0 t
  for t in xorriso cpio zstd od sha256sum file readelf grub-mkstandalone \
           mkfs.fat mmd mcopy mdir mksquashfs; do
    if ta_have "$t"; then
      printf '  %-18s OK   %s\n' "$t" "$(command -v "$t")"
    else
      printf '  %-18s MISSING\n' "$t"; missing_count=$((missing_count + 1))
    fi
  done
  tool_paths
  for t in "$ISOHDPFX" "$ISOLINUX_BIN" "$LDLINUX_C32"; do
    if [ -f "$t" ]; then printf '  %-18s OK   %s\n' "syslinux-file" "$t";
    else printf '  %-18s MISSING %s\n' "syslinux-file" "$t"; missing_count=$((missing_count + 1)); fi
  done
  echo
  if [ "$missing_count" -eq 0 ]; then
    echo "STATUS: READY (nothing was installed)"
  else
    echo "STATUS: NOT READY ($missing_count missing item(s); nothing was installed)"
  fi
  if [ -n "$KERNEL" ]; then check_kernel; fi
  if [ -n "$INIT_BIN" ]; then check_init; fi
  if [ -n "$BUSYBOX" ]; then check_busybox; fi
  [ "$missing_count" -eq 0 ] || return 3
  return 0
}

# A bare --check without paths is useful; with paths it validates them.
if [ "$CHECK" -eq 1 ] || { [ -z "$KERNEL" ] && [ -z "$INIT_BIN" ]; }; then
  check_mode
  exit $?
fi

[ -n "$KERNEL" ] || ta_die "--kernel is required" 2
[ -n "$INIT_BIN" ] || ta_die "--init is required" 2
[ -n "$BUSYBOX" ] || ta_die "--busybox is required" 2

require_tools
check_kernel
check_init
check_busybox

rm -rf "$WORK"
mkdir -p "$ISODIR" "$OUT_DIR"
trap '[ "$KEEP" -eq 1 ] || rm -rf "$WORK"' EXIT

prepare_root
if [ -n "$KERNEL_CONFIG" ]; then check_kernel_config; fi
check_media_support

build_initramfs
build_cmdline
write_boot_configs
build_efi_image
stage_medium_extensions
normalize_iso_times
build_hybrid_iso
verify_iso
write_manifest
size_report
ta_log "done: $OUT"
