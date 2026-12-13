#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# glibc-loader-smoke.sh - prove that the isolated glibc extension runs a glibc
# binary inside an Alpine/musl container without touching the base.
#
# Usage: glibc-loader-smoke.sh [IMAGE.sqfs]
#
# Compiles a tiny dynamic glibc probe on the host (cc required), unpacks the
# pinned image with unsquashfs in alpine:3.22, then executes the probe through
# /opt/glibc/lib/ld-linux-x86-64.so.2. The container's own userland stays musl.
#
# Exit codes: 0 ok, 1 failure, 2 usage/environment error.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
# shellcheck source=../lib/common.sh
. "$SCRIPT_DIR/../lib/common.sh"

IMG="${1:-${TINYALPINE_EXT_OUT:-/tmp/opencode/sprint3-extensions-out}/tinyalpine-glibc-2.36.sqfs}"
[ -f "$IMG" ] || ta_die "glibc image not found: $IMG (build it first or pass a path)" 2
ta_have docker || ta_die "docker is required for the musl isolation test" 2
ta_have cc || ta_die "a host C compiler is required for the probe" 2

TMP="$(mktemp -d "${TMPDIR:-/tmp}/tinyalpine-glibc-smoke.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

cat > "$TMP/probe.c" <<'EOF'
#include <stdio.h>
int main(void) {
    puts("GLIBC-IN-MUSL-OK");
    return 0;
}
EOF

cc -O2 -Wl,--build-id=none -o "$TMP/probe" "$TMP/probe.c"
ta_log "probe: $(file -b "$TMP/probe")"

# The probe needs glibc symbols no newer than Debian bookworm's 2.36.
maxver="$(readelf --version-info "$TMP/probe" 2>/dev/null \
  | grep -o 'GLIBC_[0-9.]*' | sed 's/^GLIBC_//' | sort -Vu | tail -1)"
if [ -n "$maxver" ] \
   && [ "$(printf '%s\n2.36\n' "$maxver" | sort -V | tail -1)" != "2.36" ]; then
  ta_warn "host compiler emitted GLIBC_$maxver (> 2.36); probe may not load"
fi

docker run --rm \
  -v "$IMG:/glibc.sqfs:ro" \
  -v "$TMP/probe:/probe:ro" \
  alpine:3.22 sh -c '
    set -e
    apk add --no-cache squashfs-tools >/dev/null
    rm -rf /ext
    unsquashfs -q -d /ext /glibc.sqfs
    test -x /ext/opt/glibc/lib/ld-linux-x86-64.so.2
    # Exercise the shipped wrapper, not just the raw loader: it must resolve
    # its own extension root (/ext) and find /ext/opt/glibc/lib.
    out=$(/ext/usr/bin/glibc-exec /probe)
    echo "$out"
    [ "$out" = GLIBC-IN-MUSL-OK ]
    # Also exercise PATH lookup, where $0 has no slash.
    out2=$(PATH="/ext/usr/bin:$PATH" glibc-exec /probe)
    [ "$out2" = GLIBC-IN-MUSL-OK ]
  ' || ta_die "glibc probe failed inside alpine:3.22 (musl)"

ta_log "OK: glibc binary ran inside a musl container; base untouched"
