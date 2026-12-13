#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# build-brave-origin.sh - trimmed Brave Origin SquashFS extension.
#
# Downloads the pinned official Brave Origin Linux amd64 archive and its
# detached .sha256 file, verifies both, keeps only ES/EN locales and installs
# the TinyAlpine launcher wrapper. Brave is a separate upstream component and
# keeps its own license; this recipe adds only GPL-3.0-or-later glue.
#
# The browser is *not* auto-started: the wrapper is on-demand, the HTTP cache
# points at a disk/USB path (never tmpfs) and an ephemeral profile mode exists
# for 2 GB machines. No archive or binary is committed to the repository.
#
# Usage: build-brave-origin.sh [--out DIR] [--scratch DIR]
#                              [--download-only] [--check] [--clean]
#
# Exit codes: 0 ok, 1 runtime/verification error, 2 usage error,
#             3 missing build tools.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
# shellcheck source=../lib/common.sh
. "$SCRIPT_DIR/../lib/common.sh"

OUT_DIR="${TINYALPINE_EXT_OUT:-/tmp/opencode/sprint3-extensions-out}"
SCRATCH="${TINYALPINE_EXT_SCRATCH:-/tmp/opencode/sprint3/brave-origin}"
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

DL_DIR="$SCRATCH/downloads"
STAGE="$SCRATCH/stage"
UNPACK="$SCRATCH/unpack"

validate_manifest() {
  local errors=0
  ta_is_sha256 "$SHA256" || { ta_warn "invalid SHA256 in manifest"; errors=$((errors + 1)); }
  ta_is_sha256 "$SUMS_SHA256" || { ta_warn "invalid SUMS_SHA256 in manifest"; errors=$((errors + 1)); }
  [ -n "$VERSION" ] && [ -n "$ASSET" ] && [ -n "$URL" ] \
    || { ta_warn "incomplete release metadata"; errors=$((errors + 1)); }
  [ "$errors" -eq 0 ]
}

check_mode() {
  echo "TinyAlpine brave-origin extension - static readiness"
  echo "  version : $VERSION"
  echo "  asset   : $ASSET"
  echo "  url     : $URL"
  echo "  sha256  : $SHA256"
  echo "  locales : $KEEP_LOCALES"
  echo "  out     : $OUT_DIR"
  echo
  echo "Required tools:"
  local missing=0 t
  for t in curl unzip tar sha256sum mksquashfs od file readelf strings; do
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
    return 0
  fi
  echo "STATUS: NOT READY ($missing missing tool(s); nothing was installed)"
  return 3
}

download_all() {
  ta_fetch "$URL" "$DL_DIR/$ASSET" "$SHA256"
  ta_fetch "$SUMS_URL" "$DL_DIR/$SUMS_ASSET" "$SUMS_SHA256"
  grep -qE "^${SHA256}[[:space:]]+\*?${ASSET}$" "$DL_DIR/$SUMS_ASSET" \
    || ta_die "$SUMS_ASSET does not list the pinned digest for $ASSET"
}

find_appdir() {
  local binary
  # The archive is flat: `brave` is the 300+ MiB ELF and `brave-origin` is a
  # tiny upstream launcher script. Prefer the real ELF, verify it is glibc.
  # BusyBox find lacks -perm symbolics and -quit, so filter by ELF header and
  # stop with head(1) instead.
  for binary in \
    "$(find "$UNPACK" -type f -name 'brave' 2>/dev/null | head -n 1 || true)" \
    "$(find "$UNPACK" -type f -name 'brave-origin' 2>/dev/null | head -n 1 || true)"; do
    [ -n "$binary" ] || continue
    if readelf -h "$binary" 2>/dev/null | grep -F 'ELF64' >/dev/null; then
      printf '%s' "$(dirname "$binary")"
      return 0
    fi
  done
  ta_die "no ELF executable named 'brave' or 'brave-origin' in $ASSET"
}

trim_locales() {
  local locdir="$1" pak base kept=0
  [ -d "$locdir" ] || { ta_warn "no locales directory in the archive"; return 0; }
  for pak in "$locdir"/*.pak; do
    [ -e "$pak" ] || continue
    base="$(basename "$pak" .pak)"
    case " $KEEP_LOCALES " in
      *" $base "*) kept=$((kept + 1)) ;;
      *) rm -f "$pak" ;;
    esac
  done
  ta_log "kept $kept locale pack(s): $(ls "$locdir" 2>/dev/null | tr '\n' ' ')"
  [ "$kept" -gt 0 ] || ta_warn "no requested locale packs were present"

  local linked
  for linked in "$locdir"/*.info; do
    [ -e "$linked" ] || continue
    base="$(basename "$linked" .info)"
    case " $KEEP_LOCALES " in
      *" $base "*) ;;
      *) rm -f "$linked" ;;
    esac
  done

  # The bundled Brave extension uses underscore locale directory names.
  local extdir="$STAGE/opt/brave-origin/resources/brave_extension/_locales" d
  if [ -d "$extdir" ]; then
    for d in "$extdir"/*; do
      [ -d "$d" ] || continue
      base="$(basename "$d")"
      case " en_US en_GB es es_419 " in
        *" $base "*) ;;
        *) rm -rf "$d" ;;
      esac
    done
  fi
}

copy_licenses() {
  local appdir="$1" lic dest count=0
  dest="$STAGE/usr/share/licenses/brave-origin"
  mkdir -p "$dest"
  while IFS= read -r lic; do
    [ -n "$lic" ] || continue
    count=$((count + 1))
    cp "$lic" "$dest/upstream-${count}-$(basename "$lic")"
  done < <(find "$appdir" -maxdepth 2 -type f \
    \( -iname 'LICENSE*' -o -iname 'COPYING*' -o -iname 'NOTICE*' \) -print 2>/dev/null)
  if [ "$count" -eq 0 ]; then
    ta_warn "upstream archive carried no LICENSE file; the separate component is documented only"
  else
    ta_log "copied $count upstream license/notice file(s)"
  fi
}

build_image() {
  ta_require unzip tar sha256sum mksquashfs od file readelf strings
  download_all
  if [ "$MODE" = "download" ]; then
    ta_log "download-only requested; stopping"
    exit 0
  fi

  rm -rf "$STAGE" "$UNPACK"
  mkdir -p "$STAGE" "$UNPACK" "$OUT_DIR"
  unzip -q "$DL_DIR/$ASSET" -d "$UNPACK" || ta_die "failed to unzip $ASSET"

  local appdir binary interp
  appdir="$(find_appdir)"
  if [ -x "$appdir/brave" ] && readelf -h "$appdir/brave" 2>/dev/null | grep -F 'ELF64' >/dev/null; then
    binary="$appdir/brave"
  else
    binary="$appdir/brave-origin"
  fi

  interp="$(readelf -l "$binary" 2>/dev/null | sed -n 's/.*interpreter: \(.*\)]/\1/p' || true)"
  case "$interp" in
    *ld-linux-x86-64.so.2*) ta_log "upstream interpreter: $interp" ;;
    *) ta_die "$binary is not a glibc binary (interpreter: ${interp:-none})" ;;
  esac

  mkdir -p "$STAGE/opt/brave-origin"
  cp -a "$appdir/." "$STAGE/opt/brave-origin/"
  trim_locales "$STAGE/opt/brave-origin/locales"
  chmod 0755 "$binary"

  cp -a "$SCRIPT_DIR/rootfs/." "$STAGE/"
  chmod 0755 "$STAGE/usr/bin/brave-origin"
  sh -n "$STAGE/usr/bin/brave-origin" || ta_die "brave-origin wrapper has a shell syntax error"

  copy_licenses "$appdir"

  local needed
  needed="$STAGE/etc/tinyalpine/extensions/brave-origin.needed.txt"
  mkdir -p "$(dirname "$needed")"
  {
    echo "# SPDX-License-Identifier: GPL-3.0-or-later"
    echo "# NEEDED entries of the upstream brave-origin binary. The isolated"
    echo "# glibc loader provides libc/libm/libpthread/libdl/librt/libnss and"
    echo "# libstdc++/libgcc_s; other entries must come from this extension or"
    echo "# additional pinned libraries."
    readelf -d "$binary" 2>/dev/null | sed -n 's/.*Shared library: \[\(.*\)\]/\1/p'
  } > "$needed"

  {
    echo "# SPDX-License-Identifier: GPL-3.0-or-later"
    echo "TINYALPINE-EXTENSION brave-origin"
    echo "version=$VERSION"
    echo "asset=$ASSET"
    echo "asset_sha256=$SHA256"
    echo "upstream=$URL"
    echo "locales=$KEEP_LOCALES"
    echo "interpreter=$interp"
    echo "binary_bytes=$(stat -c '%s' "$binary")"
    echo "built_epoch=$SOURCE_DATE_EPOCH"
  } > "$STAGE/etc/tinyalpine/extensions/brave-origin.version.env"

  local out="$OUT_DIR/tinyalpine-brave-origin-${VERSION}.sqfs"
  ta_mksquashfs "$STAGE" "$out"
  ta_enforce_budget "$out" "$EXPECTED_SQFS_BYTES" "$MAX_SQFS_BYTES" "brave-origin"
  ta_write_manifest "$out" "brave-origin" "$VERSION" "$URL"
  ta_log "binary bytes: $(stat -c '%s' "$binary")"
  ta_log "done: $out"
}

case "$MODE" in
  clean)  rm -rf "$SCRATCH"; ta_log "removed $SCRATCH"; exit 0 ;;
  check)  check_mode; exit $? ;;
esac

build_image
