#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# common.sh - shared helpers for TinyAlpine SquashFS extension recipes.
#
# Source this file from an extension build script:
#
#   . "$(dirname "$0")/../lib/common.sh"
#
# All helpers are fail-closed: any download, checksum or filesystem
# verification error aborts the build. Nothing is ever written outside the
# caller-provided scratch and output directories.

# shellcheck shell=bash

: "${SOURCE_DATE_EPOCH:=1735689600}"
export SOURCE_DATE_EPOCH

ta_log()  { printf '[ext] %s\n' "$*"; }
ta_warn() { printf '[ext] WARN: %s\n' "$*" >&2; }
ta_die()  { printf '[ext] ERROR: %s\n' "$1" >&2; exit "${2:-1}"; }

ta_require() {
  local missing=() t
  for t in "$@"; do
    command -v "$t" >/dev/null 2>&1 || missing+=("$t")
  done
  if [ "${#missing[@]}" -ne 0 ]; then
    ta_die "missing required tools: ${missing[*]} (nothing was installed)"
  fi
}

ta_have() { command -v "$1" >/dev/null 2>&1; }

# ta_guard_scratch PATH
# Print the canonical form of PATH, or abort if it is unsafe to `rm -rf`.
# The path must be absolute and resolve to a strict subdirectory of /tmp,
# /var/tmp, $TMPDIR or $HOME. This stops `--clean --scratch /` and similar
# mistakes from deleting system directories.
ta_guard_scratch() {
  local p="$1" canon root ok=0
  [ -n "$p" ] || ta_die "scratch path is empty" 2
  case "$p" in
    /*) ;;
    *) ta_die "scratch path must be absolute: $p" 2 ;;
  esac
  if [ -L "$p" ]; then
    ta_die "scratch path must not be a symlink: $p" 2
  fi
  if ta_have realpath; then
    canon="$(realpath -m -- "$p" 2>/dev/null || true)"
  else
    canon="$(readlink -f -- "$p" 2>/dev/null || true)"
  fi
  [ -n "$canon" ] || ta_die "cannot resolve scratch path: $p" 2
  case "$canon" in
    /|/.) ta_die "refusing to use '$canon' as scratch (rm -rf would be catastrophic)" 2 ;;
  esac
  for root in /tmp /var/tmp "${TMPDIR:-/tmp}" "${HOME:-/nonexistent}"; do
    [ -n "$root" ] || continue
    if ta_have realpath; then
      root="$(realpath -m -- "$root" 2>/dev/null || true)"
    else
      root="$(readlink -f -- "$root" 2>/dev/null || true)"
    fi
    [ -n "$root" ] || continue
    case "$canon" in
      "$root"/*) ok=1; break ;;
    esac
  done
  [ "$ok" -eq 1 ] \
    || ta_die "scratch path is outside the allowlist (/tmp, /var/tmp, \$TMPDIR, \$HOME): $canon" 2
  if [ -e "$canon" ] && [ ! -d "$canon" ]; then
    ta_die "scratch path exists and is not a directory: $canon" 2
  fi
  printf '%s\n' "$canon"
}

# ta_reject_glibc BINARY [LABEL]
# Fail closed unless BINARY is a static executable with no glibc markers.
# A statically linked glibc binary has no NEEDED entries and may not contain
# the string "GNU C Library", so check versioned symbols and glibc paths too.
ta_reject_glibc() {
  local bin="$1" label="${2:-$(basename "$1")}" hits
  [ -f "$bin" ] || ta_die "$label: binary not found: $bin"
  if readelf -d "$bin" 2>/dev/null | grep 'NEEDED' >/dev/null; then
    ta_die "$label is dynamically linked (readelf NEEDED); need a static musl build"
  fi
  if readelf -l "$bin" 2>/dev/null | grep 'interpreter' >/dev/null; then
    ta_die "$label has an ELF interpreter; need a static musl build"
  fi
  hits="$(strings "$bin" 2>/dev/null | awk '
    /GLIBC_[0-9]|GLIBC_PRIVATE|libc\.so\.6|ld-linux-x86-64|GNU C Library/ {
      if (n < 3) print "    " $0
      n++
    }')"
  [ -z "$hits" ] || ta_die "$label contains glibc markers:
$hits"
}

# ta_check_grub_cfg FILE
# Fail if the EFI GRUB config cannot locate the kernel/initramfs on the
# ISO9660 medium. grub-mkstandalone hardcodes prefix=(memdisk)/boot/grub, so
# a plain absolute path is not enough: a search/set root step is required.
ta_check_grub_cfg() {
  local cfg="$1"
  [ -f "$cfg" ] || ta_die "GRUB config not found: $cfg"
  grep -F 'search --no-floppy' "$cfg" >/dev/null \
    || ta_die "GRUB config does not search the boot medium: $cfg"
  grep -F -- '--file /boot/bzImage' "$cfg" >/dev/null \
    || ta_die "GRUB config does not locate /boot/bzImage via search: $cfg"
  grep -F 'linux /boot/bzImage' "$cfg" >/dev/null \
    || ta_die "GRUB config does not load /boot/bzImage: $cfg"
  grep -F 'initrd /boot/initramfs.cpio.zst' "$cfg" >/dev/null \
    || ta_die "GRUB config does not load the initramfs: $cfg"
}

# ta_check_torito TORITO_TEXT
# Require at least one El Torito BIOS entry and one UEFI entry in the
# `xorriso -report_el_torito plain` output. Fail closed on either.
ta_check_torito() {
  local torito="$1" bios uefi
  bios="$(printf '%s\n' "$torito" | awk '/^El Torito boot img/ && /BIOS/ {n++} END {print n+0}')"
  uefi="$(printf '%s\n' "$torito" | awk '/^El Torito boot img/ && /UEFI/ {n++} END {print n+0}')"
  [ "${bios:-0}" -ge 1 ] || ta_die "no El Torito BIOS entry found (BIOS boot would fail)"
  [ "${uefi:-0}" -ge 1 ] || ta_die "no El Torito UEFI entry found (UEFI boot would fail)"
  ta_log "El Torito: BIOS ($bios) + UEFI ($uefi) entries present"
}

ta_sha256() {
  sha256sum "$1" | awk '{print $1}'
}

ta_is_sha256() {
  printf '%s' "$1" | grep -Eq '^[0-9a-f]{64}$'
}

# ta_fetch URL DEST SHA256
# Downloads URL to DEST unless already present, then enforces the pinned hash.
ta_fetch() {
  local url="$1" dest="$2" want="$3"
  ta_is_sha256 "$want" || ta_die "invalid pinned sha256 for $url: $want"
  mkdir -p "$(dirname "$dest")"
  if [ -f "$dest" ]; then
    local got
    got="$(ta_sha256 "$dest")"
    if [ "$got" = "$want" ]; then
      ta_log "cached OK: $(basename "$dest")"
      return 0
    fi
    ta_warn "cached file has wrong hash, re-downloading: $dest"
    rm -f "$dest"
  fi
  ta_log "downloading $url"
  if ta_have curl; then
    curl -fL --retry 3 --retry-delay 2 --max-time 1800 -o "$dest.part" "$url" \
      || { rm -f "$dest.part"; ta_die "download failed: $url"; }
  elif ta_have wget; then
    wget -O "$dest.part" "$url" \
      || { rm -f "$dest.part"; ta_die "download failed: $url"; }
  else
    ta_die "neither curl nor wget is available"
  fi
  mv "$dest.part" "$dest"
  local got
  got="$(ta_sha256 "$dest")"
  [ "$got" = "$want" ] \
    || ta_die "sha256 mismatch for $(basename "$dest") (expected $want, got $got)"
  ta_log "sha256 OK: $(basename "$dest")"
}

# ta_extract_apk APK STAGE REPO
# Alpine v2 .apk are gzip tarballs with signature/control members plus the
# data tree. Extract only the payload; never run scripts.
ta_extract_apk() {
  local apk="$1" stage="$2"
  local name
  name="$(basename "$apk")"
  tar -xzf "$apk" -C "$stage" \
    --no-same-owner --no-same-permissions \
    --exclude='.SIGN.*' --exclude='.PKGINFO' \
    2>/dev/null || ta_die "failed to extract $name"
  ta_log "extracted apk: $name"
}

# ta_mksquashfs SRC OUT
# Deterministic read-only zstd SquashFS image.
ta_mksquashfs() {
  local src="$1" out="$2" epoch="$SOURCE_DATE_EPOCH"
  [ -d "$src" ] || ta_die "staging tree not found: $src"
  [ -n "$(ls -A "$src" 2>/dev/null)" ] || ta_die "staging tree is empty: $src"
  rm -f "$out"
  ta_log "mksquashfs $(basename "$out") (zstd, single-threaded)"
  # mksquashfs refuses SOURCE_DATE_EPOCH together with -mkfs-time/-all-time,
  # so pass the timestamp only on the command line.
  (
    unset SOURCE_DATE_EPOCH
    mksquashfs "$src" "$out" \
      -noappend -comp zstd -Xcompression-level 19 -b 131072 \
      -all-root -no-xattrs -no-progress -processors 1 \
      -mkfs-time "$epoch" -all-time "$epoch" \
      >/dev/null
  ) || ta_die "mksquashfs failed for $out"
  ta_check_sqfs "$out"
}

ta_check_sqfs() {
  local img="$1" magic
  [ -f "$img" ] || ta_die "squashfs image missing: $img"
  magic="$(od -An -tx1 -N4 "$img" | tr -d ' \n')"
  [ "$magic" = "68737173" ] \
    || ta_die "not a SquashFS image (magic=$magic): $img"
}

ta_sqfs_bytes() { stat -c '%s' "$1"; }

# ta_enforce_budget OUT EXPECTED MAX NAME
ta_enforce_budget() {
  local out="$1" expected="$2" max="$3" name="$4" bytes
  bytes="$(ta_sqfs_bytes "$out")"
  printf '[ext] %s size: %s bytes (%s)\n' "$name" "$bytes" \
    "$(ta_human "$bytes")"
  printf '[ext] %s expected: %s bytes; hard cap: %s bytes\n' \
    "$name" "$expected" "$max"
  if [ "$bytes" -gt "$max" ]; then
    ta_die "$name exceeds hard size cap ($bytes > $max bytes)"
  fi
}

ta_human() {
  local bytes="$1"
  if ta_have numfmt; then
    numfmt --to=iec --suffix=B "$bytes" 2>/dev/null || printf '%sB' "$bytes"
  else
    printf '%sB' "$bytes"
  fi
}

ta_write_manifest() {
  local out="$1" name="$2" version="$3" src="$4"
  local dir
  dir="$(dirname "$out")"
  {
    echo "TINYALPINE-EXTENSION 1"
    echo "name        $name"
    echo "version     $version"
    echo "image       $(basename "$out")"
    echo "sqfs_bytes  $(ta_sqfs_bytes "$out")"
    echo "sha256      $(ta_sha256 "$out")"
    echo "compression zstd -Xcompression-level 19"
    echo "source      $src"
    echo "built_epoch $SOURCE_DATE_EPOCH"
    echo "squashfs    $(unset SOURCE_DATE_EPOCH; mksquashfs -version 2>/dev/null | awk 'NR == 1 {print}')"
  } > "$dir/$(basename "$out" .sqfs).manifest.txt"
  ( cd "$dir" && sha256sum "$(basename "$out")" > "$(basename "$out").sha256" )
}
