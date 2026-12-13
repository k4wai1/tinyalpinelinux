#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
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
ta_die()  { printf '[ext] ERROR: %s\n' "$*" >&2; exit 1; }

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
