#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# build-glibc-loader.sh - isolated, self-contained glibc loader extension.
#
# The TinyAlpine base stays 100% musl. This SquashFS image carries a private
# glibc runtime under /opt/glibc (loader + libc/libm/libpthread/libdl/librt/
# libnss/libstdc++/libgcc_s) plus the glibc-exec wrapper. Nothing from the
# image is copied into `/`; when it is mounted read-only the kernel page cache
# backs it and no process runs until a glibc binary is invoked.
#
# Sources are pinned Debian bookworm amd64 .deb files (glibc 2.36). Only the
# data members are extracted; maintainer scripts are never executed.
#
# Usage: build-glibc-loader.sh [--out DIR] [--scratch DIR]
#                              [--download-only] [--check] [--clean]
#
# Exit codes: 0 ok, 1 runtime/verification error, 2 usage error,
#             3 missing build tools.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
# shellcheck source=../lib/common.sh
. "$SCRIPT_DIR/../lib/common.sh"

OUT_DIR="${TINYALPINE_EXT_OUT:-/tmp/opencode/sprint3-extensions-out}"
SCRATCH="${TINYALPINE_EXT_SCRATCH:-/tmp/opencode/sprint3/glibc-loader}"
MODE="build"
# Optional glibc-linked probe shipped inside the image under
# /opt/glibc/bin/tiny-glibc-probe. It is a test fixture, never on the base.
PROBE=""

usage() {
  awk 'NR == 1 {next} /^#/ {sub(/^# ?/, ""); print; next} {exit}' "${BASH_SOURCE[0]}"
}

while [ $# -gt 0 ]; do
  case "$1" in
    -h|--help)        usage; exit 0 ;;
    --out)            [ $# -ge 2 ] || ta_die "--out needs a value" 2; OUT_DIR="$2"; shift ;;
    --scratch)        [ $# -ge 2 ] || ta_die "--scratch needs a value" 2; SCRATCH="$2"; shift ;;
    --probe)          [ $# -ge 2 ] || ta_die "--probe needs a value" 2; PROBE="$2"; shift ;;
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
WORK="$SCRATCH/work"

# Runtime libraries copied from the Debian packages. Missing optional members
# are skipped; the loader and libc are mandatory.
GLIBC_LIBS=(
  ld-linux-x86-64.so.2
  libc.so.6
  libm.so.6
  libmvec.so.1
  libpthread.so.0
  libdl.so.2
  librt.so.1
  libresolv.so.2
  libutil.so.1
  libanl.so.1
  libBrokenLocale.so.1
  libthread_db.so.1
  libnss_compat.so.2
  libnss_dns.so.2
  libnss_files.so.2
  libnss_hesiod.so.2
  libgcc_s.so.1
  libstdc++.so.6
)

validate_manifest() {
  local errors=0 sha url name
  while read -r sha url; do
    case "$sha" in ''|'#'*) continue ;; esac
    ta_is_sha256 "$sha" || { ta_warn "invalid sha256 for $url"; errors=$((errors + 1)); }
    case "$url" in
      https://*) ;;
      *) ta_warn "not an https URL: $url"; errors=$((errors + 1)) ;;
    esac
    name="$(basename "$url")"
    [ "$name" != "$url" ] || { ta_warn "malformed URL: $url"; errors=$((errors + 1)); }
  done < "$PACKAGES_FILE_PATH"
  [ "$errors" -eq 0 ]
}

check_mode() {
  echo "TinyAlpine glibc-loader extension - static readiness"
  echo "  glibc   : $GLIBC_VERSION ($DEBIAN_SUITE)"
  echo "  output  : $OUT_DIR"
  echo
  echo "Required tools:"
  local missing=0 t
  for t in curl tar xz ar sha256sum mksquashfs od file readelf strings; do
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

parse_packages() {
  awk '!/^#/ && NF >= 2 {print $1, $2}' "$PACKAGES_FILE_PATH"
}

download_all() {
  local sha url name
  while read -r sha url; do
    name="$(basename "$url")"
    ta_fetch "$url" "$DL_DIR/$name" "$sha"
  done < <(parse_packages)
}

# extract_deb DEB DIR
# A .deb is an `ar` archive with debian-binary, control.tar.* and data.tar.*.
# Only the data member is unpacked, so maintainer scripts never run.
extract_deb() {
  local deb="$1" dir="$2" member
  mkdir -p "$dir"
  member="$(ar t "$deb" | awk '/^data\.tar\./ {print; exit}')"
  [ -n "$member" ] || ta_die "no data.tar member in $(basename "$deb")"
  case "$member" in
    *.xz)  ar p "$deb" "$member" | tar -xJf - -C "$dir" ;;
    *.gz)  ar p "$deb" "$member" | tar -xzf - -C "$dir" ;;
    *.zst) ar p "$deb" "$member" | tar --zstd -xf - -C "$dir" ;;
    *.tar) ar p "$deb" "$member" | tar -xf - -C "$dir" ;;
    *) ta_die "unsupported data member compression: $member" ;;
  esac || ta_die "failed to extract data member of $(basename "$deb")"
}

# copy_lib NAME
# Search both /lib and /usr/lib multiarch directories inside the extracted
# package roots and copy the real file plus any matching symlinks.
copy_lib() {
  local name="$1" dir src copied=0
  for dir in "$WORK/root/lib/x86_64-linux-gnu" "$WORK/root/usr/lib/x86_64-linux-gnu"; do
    [ -d "$dir" ] || continue
    for src in "$dir/$name"*; do
      [ -e "$src" ] || continue
      # Only exact names plus version suffixes; avoid pulling unrelated libs.
      case "$(basename "$src")" in
        "$name"|"$name".*) ;;
        *) continue ;;
      esac
      cp -a "$src" "$STAGE/opt/glibc/lib/"
      copied=1
    done
  done
  [ "$copied" -eq 1 ] || ta_warn "optional library not found: $name"
}

build_image() {
  ta_require ar tar xz sha256sum mksquashfs od file readelf strings
  download_all
  if [ "$MODE" = "download" ]; then
    ta_log "download-only requested; stopping"
    exit 0
  fi

  rm -rf "$STAGE" "$WORK"
  mkdir -p "$STAGE/opt/glibc/lib" "$STAGE/usr/share/licenses/glibc" \
    "$WORK/extract" "$OUT_DIR"

  local sha url name dir
  while read -r sha url; do
    name="$(basename "$url")"
    dir="$WORK/extract/${name%%_*}"
    extract_deb "$DL_DIR/$name" "$dir"
    # Merge the data trees so library searches see every package.
    mkdir -p "$WORK/root"
    cp -a "$dir/." "$WORK/root/"
    if [ -f "$dir/usr/share/doc/${name%%_*}/copyright" ]; then
      cp "$dir/usr/share/doc/${name%%_*}/copyright" \
        "$STAGE/usr/share/licenses/glibc/${name%%_*}.copyright"
    fi
  done < <(parse_packages)

  local lib
  for lib in "${GLIBC_LIBS[@]}"; do
    copy_lib "$lib"
  done

  local loader="$STAGE/opt/glibc/lib/ld-linux-x86-64.so.2"
  [ -x "$loader" ] || [ -f "$loader" ] || ta_die "glibc loader was not extracted"
  chmod 0755 "$loader"
  file "$loader" | grep -F 'ELF 64-bit' >/dev/null \
    || ta_die "loader is not a 64-bit ELF: $(file "$loader")"
  strings "$loader" | grep -E 'GLIBC_[0-9]' >/dev/null \
    || ta_die "loader does not look like glibc (no GLIBC_x.y version strings)"
  for lib in libc.so.6 libm.so.6 libpthread.so.0 libdl.so.2; do
    [ -e "$STAGE/opt/glibc/lib/$lib" ] || ta_die "mandatory glibc library missing: $lib"
  done

  cp -a "$SCRIPT_DIR/rootfs/." "$STAGE/"
  chmod 0755 "$STAGE/usr/bin/glibc-exec"
  sh -n "$STAGE/usr/bin/glibc-exec" || ta_die "glibc-exec has a shell syntax error"

  if [ -n "$PROBE" ]; then
    [ -f "$PROBE" ] || ta_die "probe binary not found: $PROBE"
    readelf -l "$PROBE" 2>/dev/null | grep -q 'interpreter' \
      || ta_die "probe is not a dynamically linked glibc binary: $PROBE"
    strings "$PROBE" | grep -qE 'GLIBC_[0-9]' \
      || ta_die "probe has no GLIBC_* symbols: $PROBE"
    mkdir -p "$STAGE/opt/glibc/bin"
    cp -a "$PROBE" "$STAGE/opt/glibc/bin/tiny-glibc-probe"
    chmod 0755 "$STAGE/opt/glibc/bin/tiny-glibc-probe"
    ta_log "glibc probe: /opt/glibc/bin/tiny-glibc-probe"
  fi

  {
    echo "# SPDX-License-Identifier: GPL-3.0-or-later"
    echo "TINYALPINE-EXTENSION glibc-loader"
    echo "glibc_version=$GLIBC_VERSION"
    echo "debian_suite=$DEBIAN_SUITE"
    echo "loader_sha256=$(ta_sha256 "$loader")"
    echo "loader_bytes=$(stat -c '%s' "$loader")"
    echo "libdir=/opt/glibc/lib"
    echo "wrapper=/usr/bin/glibc-exec"
    echo "built_epoch=$SOURCE_DATE_EPOCH"
  } > "$STAGE/etc/tinyalpine/extensions/glibc-loader.version.env"

  local out="$OUT_DIR/tinyalpine-glibc-${GLIBC_VERSION%%-*}.sqfs"
  ta_mksquashfs "$STAGE" "$out"
  ta_enforce_budget "$out" "$EXPECTED_SQFS_BYTES" "$MAX_SQFS_BYTES" "glibc-loader"
  ta_write_manifest "$out" "glibc-loader" "$GLIBC_VERSION" \
    "Debian $DEBIAN_SUITE amd64 (glibc $GLIBC_VERSION)"
  printf '[ext] loader bytes: %s\n' "$(stat -c '%s' "$loader")"
  ta_log "done: $out"
}

case "$MODE" in
  clean)  rm -rf "$SCRATCH"; ta_log "removed $SCRATCH"; exit 0 ;;
  check)  check_mode; exit $? ;;
esac

build_image
