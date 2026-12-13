#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
#
# build-opencode.sh - reproducible OpenCode SquashFS extension.
#
# Packages the pinned upstream musl build of OpenCode together with a CA
# bundle. The release byte stream and SHA256SUMS manifest are both verified.
# Upstream ships a dynamically linked musl binary; the recipe accepts only an
# ELF interpreter whose path contains ld-musl and rejects glibc.
#
# Usage: build-opencode.sh [--out DIR] [--scratch DIR]
#                          [--download-only] [--check] [--clean]
#
# Exit codes: 0 ok, 1 runtime/verification error, 2 usage error,
#             3 missing build tools.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
# shellcheck source=../lib/common.sh
. "$SCRIPT_DIR/../lib/common.sh"

OUT_DIR="${TINYALPINE_EXT_OUT:-/tmp/opencode/sprint2-iso/extensions-out}"
SCRATCH="${TINYALPINE_EXT_SCRATCH:-/tmp/opencode/sprint2-iso/opencode}"
MODE="build"

usage() {
  awk 'NR == 1 {next} /^#/ {sub(/^# ?/, ""); print; next} {exit}' "${BASH_SOURCE[0]}"
}

while [ $# -gt 0 ]; do
  case "$1" in
    -h|--help)        usage; exit 0 ;;
    --out)            [ $# -ge 2 ] || ta_die "--out needs a value"; OUT_DIR="$2"; shift ;;
    --scratch)        [ $# -ge 2 ] || ta_die "--scratch needs a value"; SCRATCH="$2"; shift ;;
    --download-only)  MODE="download" ;;
    --check)          MODE="check" ;;
    --clean)          MODE="clean" ;;
    *) ta_die "unknown argument: $1 (try --help)" ;;
  esac
  shift
done

# shellcheck source=manifest.env
. "$SCRIPT_DIR/manifest.env"
PACKAGES_FILE_PATH="$SCRIPT_DIR/$PACKAGES_FILE"
[ -f "$PACKAGES_FILE_PATH" ] || ta_die "package manifest not found: $PACKAGES_FILE_PATH"

DL_DIR="$SCRATCH/downloads"
STAGE="$SCRATCH/stage"
UNPACK="$SCRATCH/unpack"

validate_manifest() {
  local errors=0 sha name repo _bytes
  ta_is_sha256 "$SHA256" || { ta_warn "invalid SHA256 in manifest"; errors=$((errors + 1)); }
  ta_is_sha256 "$SUMS_SHA256" || { ta_warn "invalid SUMS_SHA256 in manifest"; errors=$((errors + 1)); }
  [ -n "$VERSION" ] && [ -n "$ASSET" ] && [ -n "$URL" ] \
    || { ta_warn "incomplete release metadata"; errors=$((errors + 1)); }
  while read -r sha name repo _bytes; do
    case "$sha" in ''|'#'*) continue ;; esac
    ta_is_sha256 "$sha" || { ta_warn "invalid apk sha256 for $name"; errors=$((errors + 1)); }
  done < "$PACKAGES_FILE_PATH"
  [ "$errors" -eq 0 ]
}

check_mode() {
  echo "TinyAlpine opencode extension - static readiness"
  echo "  version : $VERSION"
  echo "  asset   : $ASSET"
  echo "  url     : $URL"
  echo "  sha256  : $SHA256"
  echo "  alpine  : $ALPINE_BRANCH"
  echo "  out     : $OUT_DIR"
  echo
  echo "Required tools:"
  local missing=0 t
  for t in curl tar sha256sum mksquashfs od readelf strings file; do
    if ta_have "$t"; then
      printf '  %-12s OK   %s\n' "$t" "$(command -v "$t")"
    else
      printf '  %-12s MISSING\n' "$t"; missing=$((missing + 1))
    fi
  done
  echo
  if validate_manifest; then echo "MANIFEST: OK"; else echo "MANIFEST: INVALID"; return 1; fi
  if [ "$missing" -eq 0 ]; then
    echo "STATUS: READY (nothing was downloaded or installed)"
  else
    echo "STATUS: NOT READY ($missing missing tool(s); nothing was installed)"
  fi
  return 0
}

parse_packages() {
  awk '!/^#/ && NF == 4 {print $1, $2, $3, $4}' "$PACKAGES_FILE_PATH"
}

download_all() {
  ta_fetch "$URL" "$DL_DIR/$ASSET" "$SHA256"
  ta_fetch "$SUMS_URL" "$DL_DIR/SHA256SUMS" "$SUMS_SHA256"
  grep -qE "^${SHA256}[[:space:]]+${ASSET}$" "$DL_DIR/SHA256SUMS" \
    || ta_die "SHA256SUMS does not list the pinned $ASSET digest"
  local sha name repo _bytes
  while read -r sha name repo _bytes; do
    ta_fetch "$APK_REPO/$repo/x86_64/$name" "$DL_DIR/$name" "$sha"
  done < <(parse_packages)
}

find_binary() {
  local dir="$1" candidate
  candidate="$(find "$dir" -type f -name opencode -perm -u+x -print -quit 2>/dev/null || true)"
  [ -n "$candidate" ] || ta_die "no executable named 'opencode' in $ASSET"
  printf '%s' "$candidate"
}

install_binary() {
  local binary="$1" dst="$STAGE/usr/bin/opencode" interp
  mkdir -p "$STAGE/usr/bin"
  install -m 0755 "$binary" "$dst"
  interp="$(readelf -l "$dst" 2>/dev/null | sed -n 's/.*interpreter: \(.*\)]/\1/p' || true)"
  if [ -n "$interp" ]; then
    case "$interp" in
      *ld-musl*)
        ta_warn "upstream binary is dynamically linked against musl ($interp)"
        ta_warn "the TinyAlpine base must provide /lib/ld-musl-x86_64.so.1"
        ;;
      *)
        ta_die "opencode binary uses a non-musl interpreter: $interp"
        ;;
    esac
  else
    ta_log "opencode binary is statically linked"
  fi
  if [ -z "$interp" ]; then
    if strings "$dst" 2>/dev/null | grep -F 'GNU C Library' >/dev/null; then
      ta_die "opencode binary references glibc"
    fi
  fi
  ta_log "opencode binary: $(stat -c '%s' "$dst") bytes"
}

build_image() {
  ta_require mksquashfs tar sha256sum od readelf strings file
  download_all
  if [ "$MODE" = "download" ]; then
    ta_log "download-only requested; stopping"
    exit 0
  fi

  rm -rf "$STAGE" "$UNPACK"
  mkdir -p "$STAGE" "$UNPACK" "$OUT_DIR"
  tar -xzf "$DL_DIR/$ASSET" -C "$UNPACK" --no-same-owner \
    || ta_die "failed to extract $ASSET"

  local binary
  binary="$(find_binary "$UNPACK")"
  install_binary "$binary"

  local lic
  lic="$(find "$UNPACK" -maxdepth 3 -type f \( -iname 'LICENSE*' -o -iname 'COPYING*' \) -print -quit 2>/dev/null || true)"
  if [ -n "$lic" ]; then
    mkdir -p "$STAGE/usr/share/licenses/opencode"
    cp "$lic" "$STAGE/usr/share/licenses/opencode/"
  else
    ta_warn "upstream archive carries no LICENSE file; only the binary is packaged"
  fi

  local sha name repo _bytes
  while read -r sha name repo _bytes; do
    ta_extract_apk "$DL_DIR/$name" "$STAGE" "$repo"
  done < <(parse_packages)

  local meta="$STAGE/etc/tinyalpine/extensions"
  mkdir -p "$meta"
  {
    echo "# SPDX-License-Identifier: GPL-2.0-only"
    echo "TINYALPINE-EXTENSION opencode"
    echo "version=$VERSION"
    echo "asset=$ASSET"
    echo "asset_sha256=$SHA256"
    echo "upstream=$URL"
    echo "built_epoch=$SOURCE_DATE_EPOCH"
  } > "$meta/opencode.env"

  local out="$OUT_DIR/tinyalpine-opencode-${VERSION}.sqfs"
  ta_mksquashfs "$STAGE" "$out"
  ta_enforce_budget "$out" "$EXPECTED_SQFS_BYTES" "$MAX_SQFS_BYTES" "opencode"
  ta_write_manifest "$out" "opencode" "$VERSION" "$URL"
  ta_log "done: $out"
}

case "$MODE" in
  clean)  rm -rf "$SCRATCH"; ta_log "removed $SCRATCH"; exit 0 ;;
  check)  check_mode; exit $? ;;
esac

build_image
