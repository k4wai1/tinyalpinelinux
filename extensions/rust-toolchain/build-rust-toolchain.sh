#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# build-rust-toolchain.sh - reproducible Rust toolchain SquashFS extension.
#
# Produces a read-only zstd SquashFS image containing:
#   * official rustc/cargo/rust-std 1.100.1 for x86_64-unknown-linux-musl
#   * Alpine v3.22 gcc/binutils/musl-dev headers and runtime libraries
#   * ca-certificates bundle
#
# Every tarball and .apk is verified against a pinned SHA-256. The resulting
# image is meant to be mounted as a read-only lower layer, never extracted
# into the volatile root.
#
# Usage:
#   build-rust-toolchain.sh [--out DIR] [--scratch DIR]
#                           [--download-only] [--check] [--clean]
#
# Exit codes: 0 ok, 1 runtime/verification error, 2 usage error,
#             3 missing build tools.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
# shellcheck source=../lib/common.sh
. "$SCRIPT_DIR/../lib/common.sh"

OUT_DIR="${TINYALPINE_EXT_OUT:-/tmp/opencode/sprint2-iso/extensions-out}"
SCRATCH="${TINYALPINE_EXT_SCRATCH:-/tmp/opencode/sprint2-iso/rust-toolchain}"
MODE="build"

usage() {
  awk 'NR == 1 {next} /^#/ {sub(/^# ?/, ""); print; next} {exit}' "${BASH_SOURCE[0]}"
}

while [ $# -gt 0 ]; do
  case "$1" in
    -h|--help)        usage; exit 0 ;;
    --out)            [ $# -ge 2 ] || ta_die "--out needs a value" 2; OUT_DIR="$2"; shift ;;
    --scratch)        [ $# -ge 2 ] || ta_die "--scratch needs a value" 2; SCRATCH="$2"; shift ;;
    --download-only)  MODE="download" ;;
    --check)          MODE="check" ;;
    --clean)          MODE="clean" ;;
    *) ta_die "unknown argument: $1 (try --help)" 2 ;;
  esac
  shift
done

SCRATCH="$(ta_guard_scratch "$SCRATCH")"

# shellcheck source=manifest.env
. "$SCRIPT_DIR/manifest.env"
PACKAGES_FILE_PATH="$SCRIPT_DIR/$PACKAGES_FILE"
[ -f "$PACKAGES_FILE_PATH" ] || ta_die "package manifest not found: $PACKAGES_FILE_PATH"

DL_DIR="$SCRATCH/downloads"
STAGE="$SCRATCH/stage"
UNPACK="$SCRATCH/unpack"

manifest_errors=0
manifest_problem() { ta_warn "$*"; manifest_errors=$((manifest_errors + 1)); }

validate_manifest() {
  local var file url sum
  for var in RUSTC CARGO STD; do
    eval "file=\${${var}_FILE:-}"; eval "url=\${${var}_URL:-}"; eval "sum=\${${var}_SHA256:-}"
    [ -n "$file" ] || manifest_problem "missing ${var}_FILE"
    [ -n "$url" ]  || manifest_problem "missing ${var}_URL"
    ta_is_sha256 "$sum" || manifest_problem "invalid ${var}_SHA256: ${sum:-<empty>}"
  done
  [ -n "${VERSION:-}" ] || manifest_problem "missing VERSION"
  [ "$TARGET" = "x86_64-unknown-linux-musl" ] \
    || manifest_problem "unexpected TARGET: $TARGET"
  local sha name repo bytes
  while read -r sha name repo bytes; do
    case "$sha" in ''|'#'*) continue ;; esac
    ta_is_sha256 "$sha" || manifest_problem "invalid apk sha256 for $name: $sha"
    [ -n "$name" ] && [ -n "$repo" ] && [ -n "$bytes" ] \
      || manifest_problem "malformed packages.txt line: $sha $name $repo $bytes"
  done < "$PACKAGES_FILE_PATH"
  [ "$manifest_errors" -eq 0 ] || return 1
}

check_mode() {
  echo "TinyAlpine rust-toolchain extension - static readiness"
  echo "  version : $VERSION"
  echo "  target  : $TARGET"
  echo "  alpine  : $ALPINE_BRANCH"
  echo "  out     : $OUT_DIR"
  echo "  scratch : $SCRATCH"
  echo
  echo "Pinned inputs:"
  printf '  %-22s %s\n' "$RUSTC_FILE" "$RUSTC_SHA256"
  printf '  %-22s %s\n' "$CARGO_FILE" "$CARGO_SHA256"
  printf '  %-22s %s\n' "$STD_FILE" "$STD_SHA256"
  printf '  %-22s %s package(s)\n' "$PACKAGES_FILE" "$(grep -vc '^#' "$PACKAGES_FILE_PATH")"
  echo
  echo "Required tools:"
  local missing=0 t
  for t in curl tar xz sha256sum mksquashfs od; do
    if ta_have "$t"; then
      printf '  %-12s OK   %s\n' "$t" "$(command -v "$t")"
    else
      printf '  %-12s MISSING\n' "$t"; missing=$((missing + 1))
    fi
  done
  echo
  if validate_manifest; then
    echo "MANIFEST: OK"
  else
    echo "MANIFEST: INVALID ($manifest_errors issue(s))"
    return 1
  fi
  if [ "$missing" -eq 0 ]; then
    echo "STATUS: READY (nothing was downloaded or installed)"
    return 0
  fi
  echo "STATUS: NOT READY ($missing missing tool(s); nothing was installed)"
  return 3
}

parse_packages() {
  awk '!/^#/ && NF == 4 {print $1, $2, $3, $4}' "$PACKAGES_FILE_PATH"
}

download_all() {
  ta_fetch "$RUSTC_URL" "$DL_DIR/$RUSTC_FILE" "$RUSTC_SHA256"
  ta_fetch "$CARGO_URL" "$DL_DIR/$CARGO_FILE" "$CARGO_SHA256"
  ta_fetch "$STD_URL"   "$DL_DIR/$STD_FILE"   "$STD_SHA256"
  local sha name repo bytes
  while read -r sha name repo bytes; do
    ta_fetch "$APK_REPO/$repo/x86_64/$name" "$DL_DIR/$name" "$sha"
  done < <(parse_packages)
}

install_component() {
  local file="$1" dir sum
  dir="$UNPACK/${file%-x86_64-unknown-linux-musl.tar.xz}"
  rm -rf "$dir"; mkdir -p "$dir"
  ta_log "extracting $file"
  tar -xJf "$DL_DIR/$file" -C "$dir" || ta_die "failed to extract $file"
  local installer
  installer="$(find "$dir" -maxdepth 2 -name install.sh -print -quit)"
  [ -n "$installer" ] || ta_die "install.sh not found in $file"
  DESTDIR="$STAGE" bash "$installer" --prefix=/usr --disable-ldconfig \
    >/dev/null || ta_die "installer failed for $file"
  sum="$(ta_sha256 "$DL_DIR/$file")"
  mkdir -p "$STAGE/usr/lib/rustlib"
  printf '%s  %s\n' "$sum" "$file" >> "$STAGE/usr/lib/rustlib/.tinyalpine-toolchain-sha256"
}

write_metadata() {
  local meta="$STAGE/etc/tinyalpine/extensions"
  mkdir -p "$meta"
  {
    echo "# SPDX-License-Identifier: GPL-3.0-or-later"
    echo "TINYALPINE-EXTENSION rust-toolchain"
    echo "version=$VERSION"
    echo "target=$TARGET"
    echo "alpine_branch=$ALPINE_BRANCH"
    echo "rustc_sha256=$RUSTC_SHA256"
    echo "cargo_sha256=$CARGO_SHA256"
    echo "rust_std_sha256=$STD_SHA256"
    echo "built_epoch=$SOURCE_DATE_EPOCH"
  } > "$meta/rust-toolchain.env"
  {
    echo "TINYALPINE Rust toolchain $VERSION ($TARGET)"
    echo
    echo "Upstream tarballs:"
    echo "  $RUSTC_FILE  $RUSTC_SHA256"
    echo "  $CARGO_FILE  $CARGO_SHA256"
    echo "  $STD_FILE    $STD_SHA256"
    echo
    echo "Alpine $ALPINE_BRANCH packages (sha256):"
    parse_packages | while read -r sha name repo bytes; do
      echo "  $sha  $name"
    done
  } > "$meta/rust-toolchain.packages.txt"
}

verify_toolchain() {
  local rustc="$STAGE/usr/bin/rustc"
  [ -x "$rustc" ] || ta_die "rustc missing after install: $rustc"
  if "$rustc" --version >/dev/null 2>&1; then
    ta_log "rustc reports: $("$rustc" --version)"
    if "$rustc" --print target-list 2>/dev/null | grep -x "$TARGET" >/dev/null; then
      ta_log "target present: $TARGET"
    else
      ta_die "rustc does not advertise target $TARGET"
    fi
  else
    ta_warn "cannot execute rustc on this build host; skipped runtime probe"
  fi
  [ -x "$STAGE/usr/bin/cargo" ] || ta_die "cargo missing after install"
}

build_image() {
  ta_require mksquashfs tar xz sha256sum od
  download_all
  if [ "$MODE" = "download" ]; then
    ta_log "download-only requested; stopping"
    exit 0
  fi

  rm -rf "$STAGE" "$UNPACK"
  mkdir -p "$STAGE" "$UNPACK" "$OUT_DIR"
  install_component "$RUSTC_FILE"
  install_component "$CARGO_FILE"
  install_component "$STD_FILE"

  local sha name repo bytes
  while read -r sha name repo bytes; do
    ta_extract_apk "$DL_DIR/$name" "$STAGE" "$repo"
  done < <(parse_packages)
  write_metadata
  verify_toolchain

  local out="$OUT_DIR/tinyalpine-rust-${VERSION}-${TARGET}.sqfs"
  ta_mksquashfs "$STAGE" "$out"
  ta_enforce_budget "$out" "$EXPECTED_SQFS_BYTES" "$MAX_SQFS_BYTES" "rust-toolchain"
  ta_write_manifest "$out" "rust-toolchain" "$VERSION" "offline build"
  ta_log "done: $out"
}

case "$MODE" in
  clean)  rm -rf "$SCRATCH"; ta_log "removed $SCRATCH"; exit 0 ;;
  check)  check_mode; exit $? ;;
esac

build_image
