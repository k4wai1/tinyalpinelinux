#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# audit-tinycore.sh - Reproducible size/compression/module audit of Tiny Core
# CorePure64 releases for the TinyAlpine project (Domain A / kernel).
#
# This script downloads the official x86_64 CorePure64 ISOs and their
# distribution files from tinycorelinux.net into a scratch directory,
# verifies the published MD5 checksums, extracts the boot payloads and
# emits comparable metrics (bytes, compression, module counts).
#
# Nothing large is ever written into the repository: only the scratch
# directory holds ISOs/vmlinuz/modules/rootfs. Commit only this script and
# the generated report, never binaries.
#
# Usage:
#   ./audit-tinycore.sh [SCRATCH_DIR]
#
# Defaults: SCRATCH_DIR=/tmp/opencode/tinycore-audit
# Optional env:
#   TC_MIRROR   base mirror (default http://tinycorelinux.net)
#   PYTHON      python interpreter with pycdlib available
#
# Exit codes: 0 ok, non-zero on download/verify/extraction failure.

set -euo pipefail

# ---- Release matrix: version-series -> exact release -----------------------
# Discovered from <mirror>/<series>/x86_64/release/ on 2026-12.
declare -A RELEASE=(
  [16]=16.2
  [17]=17.1
)
SERIES_LIST=(16 17)

SCRATCH="${1:-/tmp/opencode/tinycore-audit}"
MIRROR="${TC_MIRROR:-http://tinycorelinux.net}"
PYTHON="${PYTHON:-python3}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

log()  { printf '[audit] %s\n' "$*"; }
fail() { printf '[audit] ERROR: %s\n' "$*" >&2; exit 1; }

mkdir -p "$SCRATCH"

command -v curl >/dev/null || fail "curl is required"
command -v file >/dev/null || fail "file is required"
command -v md5sum >/dev/null || fail "md5sum is required"

# ---- Compression signature helper (no binwalk/xxd dependency) ---------------
# Prints a label for the 4-byte magic of a file using `od`.
magic_of() {
  od -An -tx1 -N6 "$1" 2>/dev/null | tr -d ' \n'
}

describe_compression() {
  local f="$1" m
  m="$(magic_of "$f")"
  case "$m" in
    4d5a*)            echo "bzImage(PE/MZ stub)" ;;
    1f8b*)            echo "gzip" ;;
    fd377a585a00*)    echo "xz" ;;
    28b52ffd*)        echo "zstd" ;;
    bz*)              echo "bzip2" ;;
    *)                echo "unknown($m)" ;;
  esac
}

size_of() { stat -c '%s' "$1"; }

# Report a single boot payload with its byte size and compression.
report_artifact() {
  local label="$1" path="$2"
  local sz comp
  sz="$(size_of "$path")"
  comp="$(describe_compression "$path")"
  printf '  %-16s %12d bytes  %s\n' "$label" "$sz" "$comp"
}

# ===========================================================================
for s in "${SERIES_LIST[@]}"; do
  rel="${RELEASE[$s]}"
  iso_name="CorePure64-${rel}.iso"
  base="${MIRROR}/${s}.x/x86_64/release"
  dist="${base}/distribution_files"
  out="${SCRATCH}/series${s}"
  mkdir -p "$out/dist"

  log "series ${s}.x -> CorePure64-${rel}"

  # --- ISO download + checksum verification --------------------------------
  if [ ! -f "$out/$iso_name" ]; then
    log "downloading $iso_name"
    curl -fsSL --max-time 600 -o "$out/$iso_name" "$base/$iso_name" \
      || fail "could not download $iso_name"
  fi
  exp_md5="$(curl -fsSL --max-time 60 "$base/${iso_name}.md5.txt" | awk '{print $1}')"
  act_md5="$(md5sum "$out/$iso_name" | awk '{print $1}')"
  [ -n "$exp_md5" ] || fail "missing published md5 for $iso_name"
  [ "$exp_md5" = "$act_md5" ] || fail "$iso_name md5 mismatch ($exp_md5 != $act_md5)"
  log "ISO md5 OK: $act_md5"

  # --- Distribution payloads (separate modules/rootfs/vmlinuz) -------------
  for f in vmlinuz64 modules64.gz rootfs64.gz; do
    if [ ! -f "$out/dist/$f" ]; then
      curl -fsSL --max-time 600 -o "$out/dist/$f" "$dist/$f" \
        || fail "could not download $f"
    fi
    exp="$(curl -fsSL --max-time 60 "$dist/$f.md5.txt" | awk '{print $1}')"
    act="$(md5sum "$out/dist/$f" | awk '{print $1}')"
    [ "$exp" = "$act" ] || fail "$f md5 mismatch"
  done
  log "distribution_files md5 OK"

  # --- Extract ISO ---------------------------------------------------------
  rm -rf "$out/iso"
  "$PYTHON" "$SCRIPT_DIR/extract-iso.py" "$out/$iso_name" "$out/iso" >/dev/null \
    || fail "ISO extraction failed for $iso_name"

  # --- Metrics -------------------------------------------------------------
  echo
  echo "=== CorePure64 ${rel} (series ${s}.x) ==="
  echo "ISO             : $(size_of "$out/$iso_name") bytes"
  report_artifact "vmlinuz64"  "$out/dist/vmlinuz64"
  report_artifact "modules64.gz" "$out/dist/modules64.gz"
  report_artifact "rootfs64.gz"  "$out/dist/rootfs64.gz"
  report_artifact "corepure64.gz" "$out/iso/boot/corepure64.gz"

  # Uncompressed rootfs content + module inventory.
  rm -rf "$out/rootfs" "$out/modules"
  mkdir -p "$out/rootfs" "$out/modules"
  # Device nodes cannot be created without root; tolerate cpio's mknod
  # failures (exit 2) since we only need the file inventory and sizes.
  ( cd "$out/rootfs"  && gzip -dc ../dist/rootfs64.gz  | cpio -idmu --no-absolute-filenames 2>/dev/null || true )
  ( cd "$out/modules" && gzip -dc ../dist/modules64.gz | cpio -idmu --no-absolute-filenames 2>/dev/null || true )

  rootfs_files=$(find "$out/rootfs" -type f | wc -l)
  rootfs_bytes=$(du -sb "$out/rootfs" | cut -f1)
  ko_count=$(find "$out/modules" -type f -name '*.ko*' | wc -l)
  mod_files=$(find "$out/modules" -type f | wc -l)
  mod_bytes=$(du -sb "$out/modules" | cut -f1)
  kver=$(find "$out/modules/lib/modules" -mindepth 1 -maxdepth 1 -type d -printf '%f\n' 2>/dev/null | head -1)

  echo "kernel release  : ${kver:-unknown}"
  echo "rootfs files    : $rootfs_files  (uncompressed $rootfs_bytes bytes)"
  echo "module files    : $mod_files  (uncompressed $mod_bytes bytes)"
  echo "kernel modules  : $ko_count  (*.ko.gz)"
  echo
done

log "done. Metrics printed above; no binaries were written to the repository."
