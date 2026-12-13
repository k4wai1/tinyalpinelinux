#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
#
# build-docker.sh - reproducible Docker SquashFS extension with lazy startup.
#
# The image contains docker-cli, dockerd (docker-engine), containerd, runc,
# docker-cli-buildx and a tiny static C supervisor. The supervisor binds
# /run/docker.sock at boot and spawns dockerd only on the first connection.
#
# Build on a musl host/container (for example the pinned alpine:3.22 image):
#   docker run --rm -v "$PWD:/src" -w /src alpine:3.22 sh -c \
#     'apk add --no-cache bash curl squashfs-tools gcc musl-dev && \
#      extensions/docker/build-docker.sh'
#
# Usage: build-docker.sh [--out DIR] [--scratch DIR]
#                        [--download-only] [--check] [--clean]
#
# Exit codes: 0 ok, 1 runtime/verification error, 2 usage error,
#             3 missing build tools.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
# shellcheck source=../lib/common.sh
. "$SCRIPT_DIR/../lib/common.sh"

OUT_DIR="${TINYALPINE_EXT_OUT:-/tmp/opencode/sprint2-iso/extensions-out}"
SCRATCH="${TINYALPINE_EXT_SCRATCH:-/tmp/opencode/sprint2-iso/docker}"
MODE="build"
CC="${CC:-cc}"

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

validate_manifest() {
  local errors=0 sha name repo bytes
  while read -r sha name repo bytes; do
    case "$sha" in ''|'#'*) continue ;; esac
    ta_is_sha256 "$sha" || { ta_warn "invalid sha256 for $name"; errors=$((errors + 1)); }
    [ -n "$repo" ] && [ -n "$bytes" ] \
      || { ta_warn "malformed line for $name"; errors=$((errors + 1)); }
  done < "$PACKAGES_FILE_PATH"
  [ "$errors" -eq 0 ]
}

check_mode() {
  echo "TinyAlpine docker extension - static readiness"
  echo "  docker      : $DOCKER_VERSION"
  echo "  containerd  : $CONTAINERD_VERSION"
  echo "  runc        : $RUNC_VERSION"
  echo "  alpine      : $ALPINE_BRANCH"
  echo "  packages    : $(grep -vc '^#' "$PACKAGES_FILE_PATH")"
  echo "  compiler    : $CC"
  echo
  echo "Required tools:"
  local missing=0 t
  for t in curl tar sha256sum mksquashfs od "$CC" readelf strings; do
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
  local sha name repo bytes
  while read -r sha name repo bytes; do
    ta_fetch "$APK_REPO/$repo/x86_64/$name" "$DL_DIR/$name" "$sha"
  done < <(parse_packages)
}

build_supervisor() {
  local src="$SCRIPT_DIR/supervisor/tiny-docker-activate.c"
  local dst="$STAGE/usr/libexec/tinyalpine/tiny-docker-activate"
  mkdir -p "$(dirname "$dst")"
  ta_log "compiling tiny-docker-activate ($CC -static)"
  "$CC" -static -O2 -s -Wall -Wextra -o "$dst" "$src" \
    || ta_die "supervisor compilation failed (need a musl/gcc toolchain)"
  chmod 0755 "$dst"

  if readelf -d "$dst" 2>/dev/null | grep 'NEEDED' >/dev/null; then
    ta_die "supervisor is dynamically linked; refusing to ship glibc/musl dependency"
  fi
  if strings "$dst" 2>/dev/null | grep -F 'GNU C Library' >/dev/null; then
    ta_die "supervisor was built against glibc; use a musl toolchain (Alpine)"
  fi
  if ! file "$dst" 2>/dev/null | grep -F 'statically linked' >/dev/null; then
    ta_warn "file(1) does not report 'statically linked'; readelf found no NEEDED"
  fi
  ta_log "supervisor: $(stat -c '%s' "$dst") bytes, static"
}

write_metadata() {
  local meta="$STAGE/etc/tinyalpine/extensions"
  mkdir -p "$meta"
  chmod 0755 "$STAGE/etc/local.d/50-docker-activate.start" \
    "$STAGE/usr/lib/tinyalpine/extensions/docker/activate.sh" 2>/dev/null || true
  {
    echo "# SPDX-License-Identifier: GPL-2.0-only"
    echo "TINYALPINE-EXTENSION docker"
    echo "docker_version=$DOCKER_VERSION"
    echo "containerd_version=$CONTAINERD_VERSION"
    echo "runc_version=$RUNC_VERSION"
    echo "alpine_branch=$ALPINE_BRANCH"
    echo "lazy_socket=/run/docker.sock"
    echo "built_epoch=$SOURCE_DATE_EPOCH"
  } > "$meta/docker.version.env"
  {
    echo "TINYALPINE Docker extension $DOCKER_VERSION"
    echo "containerd $CONTAINERD_VERSION, runc $RUNC_VERSION"
    echo "Alpine $ALPINE_BRANCH packages (sha256):"
    parse_packages | while read -r sha name repo bytes; do
      echo "  $sha  $name"
    done
  } > "$meta/docker.packages.txt"
}

build_image() {
  ta_require mksquashfs tar sha256sum od file readelf strings "$CC"
  download_all
  if [ "$MODE" = "download" ]; then
    ta_log "download-only requested; stopping"
    exit 0
  fi

  rm -rf "$STAGE"
  mkdir -p "$STAGE" "$OUT_DIR"

  local sha name repo bytes
  while read -r sha name repo bytes; do
    ta_extract_apk "$DL_DIR/$name" "$STAGE" "$repo"
  done < <(parse_packages)

  cp -a "$SCRIPT_DIR/rootfs/." "$STAGE/"
  build_supervisor
  write_metadata

  local out="$OUT_DIR/tinyalpine-docker-${DOCKER_VERSION}.sqfs"
  ta_mksquashfs "$STAGE" "$out"
  ta_enforce_budget "$out" "$EXPECTED_SQFS_BYTES" "$MAX_SQFS_BYTES" "docker"
  ta_write_manifest "$out" "docker" "$DOCKER_VERSION" "Alpine $ALPINE_BRANCH"
  ta_log "done: $out"
}

case "$MODE" in
  clean)  rm -rf "$SCRATCH"; ta_log "removed $SCRATCH"; exit 0 ;;
  check)  check_mode; exit $? ;;
esac

build_image
