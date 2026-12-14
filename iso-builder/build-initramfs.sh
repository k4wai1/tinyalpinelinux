#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# build-initramfs.sh - assemble a zstd cpio initramfs for TinyAlpine.
#
# The kernel (REPORT-003) only enables CONFIG_RD_ZSTD, so the archive is
# always compressed with zstd. The core-rs init (REPORT-004) is placed at
# /init. Busybox and the musl loader are included for the emergency shell
# and for the optional medium-mount pre-init.
#
# Two layouts are supported:
#   embedded (default) : root/ext *.sqfs images are copied to /ext so the
#                        unmodified core-rs init can mount them.
#   media              : only a pre-init wrapper is installed; it mounts the
#                        boot medium and bind-mounts /media/ext to /ext.
#
# Kernel modules (--module FILE) are unpacked (zstd) into /lib/modules/tinyalpine
# inside the initramfs; init-media.sh insmods them repeatedly until their
# dependencies resolve. This is how the ATA/AHCI modules (=m in the Sprint 4
# kernel) become available for a real -cdrom boot.
#
# Usage:
#   build-initramfs.sh --init FILE --busybox FILE [--extension FILE]...
#                      [--module FILE]... [--media] --out FILE [--allow-glibc]
#
# Exit codes: 0 ok, 1 verification error, 2 usage error, 3 missing tools.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
# shellcheck source=../extensions/lib/common.sh
. "$SCRIPT_DIR/../extensions/lib/common.sh"
# shellcheck source=lib/contract.sh
. "$SCRIPT_DIR/lib/contract.sh"

INIT_BIN=""
BUSYBOX=""
OUT=""
MEDIA=0
ALLOW_GLIBC=0
EXTS=()
MODULES=()

usage() {
  awk 'NR == 1 {next} /^#/ {sub(/^# ?/, ""); print; next} {exit}' "${BASH_SOURCE[0]}"
}

while [ $# -gt 0 ]; do
  case "$1" in
    -h|--help)       usage; exit 0 ;;
    --init)          [ $# -ge 2 ] || ta_die "--init needs a value" 2; INIT_BIN="$2"; shift ;;
    --busybox)       [ $# -ge 2 ] || ta_die "--busybox needs a value" 2; BUSYBOX="$2"; shift ;;
    --extension)     [ $# -ge 2 ] || ta_die "--extension needs a value" 2; EXTS+=("$2"); shift ;;
    --module)        [ $# -ge 2 ] || ta_die "--module needs a value" 2; MODULES+=("$2"); shift ;;
    --media)         MEDIA=1 ;;
    --allow-glibc)   ALLOW_GLIBC=1 ;;
    --out)           [ $# -ge 2 ] || ta_die "--out needs a value" 2; OUT="$2"; shift ;;
    *) ta_die "unknown argument: $1 (try --help)" 2 ;;
  esac
  shift
done

[ -n "$INIT_BIN" ] || ta_die "--init is required" 2
[ -n "$BUSYBOX" ] || ta_die "--busybox is required" 2
[ -n "$OUT" ] || ta_die "--out is required" 2
[ -f "$INIT_BIN" ] || ta_die "init binary not found: $INIT_BIN"
[ -x "$BUSYBOX" ] || ta_die "busybox is not executable: $BUSYBOX"

ta_require cpio zstd od sha256sum file
if [ "$MEDIA" -eq 0 ] && [ "${#EXTS[@]}" -eq 0 ]; then
  ta_die "embedded layout needs at least one --extension (the root SquashFS)" 2
fi
if [ "$MEDIA" -eq 1 ] && [ "${#EXTS[@]}" -ne 0 ]; then
  ta_warn "--extension is ignored in media layout (images go on the ISO)"
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/tinyalpine-initramfs.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
STAGE="$WORK/root"
CPIO="$WORK/initramfs.cpio"
mkdir -p "$STAGE"/{bin,sbin,etc,proc,sys,dev,run,tmp,media,ext,newroot,usr/lib/tinyalpine}

copy_lib() {
  local lib="$1" target="$STAGE$1"
  [ -e "$lib" ] || return 0
  if [ -e "$target" ]; then return 0; fi
  mkdir -p "$(dirname "$target")"
  cp -aL "$lib" "$target"
  ta_log "lib: $lib"
}

collect_libs() {
  local bin="$1" out lib
  out="$(ldd "$bin" 2>&1 || true)"
  case "$out" in
    *"not a dynamic executable"*|*"statically linked"*) return 0 ;;
  esac
  case "$out" in
    *GLIBC*|*libc.so.6*|*ld-linux*)
      if [ "$ALLOW_GLIBC" -eq 0 ]; then
        ta_die "glibc dependency detected for $bin; TinyAlpine forbids glibc"
      fi
      ;;
  esac
  printf '%s\n' "$out" | awk '{for (i = 1; i <= NF; i++) if ($i ~ /^\//) print $i}' \
    | while read -r lib; do copy_lib "$lib"; done
}

install_busybox() {
  local bb="$STAGE/bin/busybox" applet
  install -m 0755 "$BUSYBOX" "$bb"
  collect_libs "$BUSYBOX"
  for applet in sh mount umount mkdir sleep echo cat ls chmod ln mknod \
                test "[" "[[" true false poweroff reboot switch_root \
                insmod modprobe lsmod findfs blkid losetup dd sync rm wc ls; do
    ln -sf busybox "$STAGE/bin/$applet"
  done
  [ -e "$STAGE/bin/sh" ] || ta_die "busybox sh applet not linked"
}

install_init() {
  if [ "$MEDIA" -eq 1 ]; then
    install -m 0755 "$INIT_BIN" "$STAGE/usr/lib/tinyalpine/init"
    install -m 0755 "$SCRIPT_DIR/initramfs/init-media.sh" "$STAGE/init"
  else
    install -m 0755 "$INIT_BIN" "$STAGE/init"
  fi
  collect_libs "$INIT_BIN"
}

install_extensions() {
  local ext name
  for ext in "${EXTS[@]}"; do
    [ -f "$ext" ] || ta_die "extension not found: $ext"
    ta_check_sqfs "$ext"
    name="$(basename "$ext")"
    case "$name" in
      *[[:space:]]*) ta_die "extension name contains whitespace: $name" ;;
    esac
    if [ -e "$STAGE/ext/$name" ]; then ta_die "duplicate extension name: $name"; fi
    cp -a "$ext" "$STAGE/ext/$name"
    ta_log "embedded extension: $name ($(ta_sqfs_bytes "$ext") bytes)"
  done
}

# install_modules MODULE...
# Unpack each module (zstd-compressed .ko.zst or plain .ko) into
# /lib/modules/tinyalpine inside the initramfs. The flat directory is on
# purpose: init-media.sh uses insmod with explicit paths, not modprobe, so
# modules.dep and the kernel version directory are not required.
install_modules() {
  local module name target
  for module in "${MODULES[@]}"; do
    [ -f "$module" ] || ta_die "kernel module not found: $module"
    name="$(basename "$module")"
    case "$name" in
      *.ko.zst) name="${name%.zst}" ;;
      *.ko) ;;
      *) ta_die "not a kernel module (.ko/.ko.zst): $module" ;;
    esac
    case "$name" in
      *[[:space:]]*) ta_die "module name contains whitespace: $name" ;;
    esac
    target="$STAGE/lib/modules/tinyalpine/$name"
    mkdir -p "$(dirname "$target")"
    if [ -e "$target" ]; then ta_die "duplicate module name: $name"; fi
    case "$module" in
      *.zst) zstd -dc "$module" > "$target" || ta_die "cannot decompress $module" ;;
      *)     cp -a "$module" "$target" ;;
    esac
    [ -s "$target" ] || ta_die "empty module: $target"
    ta_log "module: $name ($(stat -c '%s' "$target") bytes)"
  done
}

reproducible_times() {
  local epoch="$SOURCE_DATE_EPOCH"
  find "$STAGE" -exec touch -h -d "@$epoch" {} + 2>/dev/null || \
    find "$STAGE" -exec touch -d "@$epoch" {} + 2>/dev/null || \
    find "$STAGE" -exec touch -h -t 202501010000.00 {} + 2>/dev/null || \
    find "$STAGE" -exec touch -t 202501010000.00 {} +
}

make_cpio() {
  local reproducible=0 help
  help="$(cpio --help 2>/dev/null || true)"
  case "$help" in *--reproducible*) reproducible=1 ;; esac
  (
    cd "$STAGE"
    if [ "$reproducible" -eq 1 ]; then
      find . -mindepth 1 -print0 | LC_ALL=C sort -z | \
        cpio --null -o -H newc --owner=0:0 --reproducible 2>/dev/null
    else
      find . -mindepth 1 -print0 | LC_ALL=C sort -z | \
        cpio --null -o -H newc --owner=0:0 2>/dev/null
    fi
  ) > "$CPIO" || ta_die "cpio archive creation failed"
}

verify_archive() {
  local magic
  magic="$(od -An -tx1 -N4 "$OUT" | tr -d ' \n')"
  [ "$magic" = "28b52ffd" ] || ta_die "output is not zstd compressed (magic=$magic)"
  zstd -dc "$OUT" 2>/dev/null | cpio -it --quiet 2>/dev/null > "$WORK/listing" \
    || ta_die "cannot list resulting cpio archive"
  grep -qxE '(\./)?init' "$WORK/listing" || ta_die "init missing from archive"
  grep -qxE '(\./)?bin/busybox' "$WORK/listing" || ta_die "busybox missing from archive"
  if [ "$MEDIA" -eq 0 ]; then
    local ext basename
    for ext in "${EXTS[@]}"; do
      basename="$(basename "$ext")"
      grep -qxE "(\./)?ext/$basename" "$WORK/listing" \
        || ta_die "extension missing from archive: $basename"
    done
  fi
  if [ "${#MODULES[@]}" -ne 0 ]; then
    local mod name
    for mod in "${MODULES[@]}"; do
      name="$(basename "$mod")"
      case "$name" in *.ko.zst) name="${name%.zst}" ;; esac
      grep -qxE "(\./)?lib/modules/tinyalpine/$name" "$WORK/listing" \
        || ta_die "kernel module missing from archive: $name"
    done
  fi
}

install_busybox
install_init
install_extensions
install_modules
reproducible_times
make_cpio

mkdir -p "$(dirname "$OUT")"
ta_log "compressing initramfs (zstd -19 -T1)"
zstd -19 -T1 -q -f -o "$OUT" "$CPIO" || ta_die "zstd compression failed"
verify_archive

printf '[initramfs] layout : %s\n' "$([ "$MEDIA" -eq 1 ] && echo media || echo embedded)"
printf '[initramfs] bytes  : %s (%s)\n' "$(stat -c '%s' "$OUT")" "$(ta_human "$(stat -c '%s' "$OUT")")"
printf '[initramfs] sha256 : %s\n' "$(ta_sha256 "$OUT")"
printf '[initramfs] entries: %s\n' "$(wc -l < "$WORK/listing")"
