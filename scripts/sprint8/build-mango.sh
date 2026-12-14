#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# build-mango.sh - build the real MangoWC compositor from source.
#
# Runs inside an Alpine container (edge, so scenefx-0.5/wlroots-0.20 match the
# versions used by the guest root). The produced binary is a dynamically linked
# musl ELF that lands at /usr/bin/mango after assemble-guest-root.sh installs it.
#
# Environment:
#   TINYALPINE_MANGO_REPO  git URL (default https://github.com/mangowm/mango)
#   TINYALPINE_MANGO_REF   branch/tag to build (default main)
#   TINYALPINE_MANGO_SRC   checkout dir (default /tmp/mango-src)
#   TINYALPINE_MANGO_OUT   output dir for the `mango` binary (default /work/mango-out)
set -eu
export PATH=/usr/sbin:/usr/bin:/sbin:/bin

REPO_URL=${TINYALPINE_MANGO_REPO:-https://github.com/mangowm/mango}
REF=${TINYALPINE_MANGO_REF:-main}
SRC=${TINYALPINE_MANGO_SRC:-/tmp/mango-src}
OUT=${TINYALPINE_MANGO_OUT:-/work/mango-out}

echo "[mango] installing build dependencies"
apk add --no-cache \
    build-base pkgconf meson ninja git file linux-headers \
    wlroots0.20-dev scenefx-dev libinput-dev pixman-dev libdrm-dev \
    wayland-dev wayland-protocols libxkbcommon-dev mesa-dev \
    pango-dev cairo-dev xkeyboard-config \
    cjson-dev libdisplay-info-dev libliftoff-dev pcre2-dev >/dev/null

echo "[mango] fetching $REPO_URL ($REF)"
rm -rf "$SRC"
git clone --depth 1 --branch "$REF" "$REPO_URL" "$SRC"
git -C "$SRC" log -1 --oneline

# The xwayland meson option exists on current main but is optional; only pass it
# when the checkout declares it so older tags keep building.
XWAYLAND_ARG=
if grep -q "option('xwayland'" "$SRC/meson_options.txt" 2>/dev/null; then
    XWAYLAND_ARG=-Dxwayland=disabled
fi

echo "[mango] configuring"
rm -rf "$SRC/build"
# shellcheck disable=SC2086
meson setup "$SRC/build" "$SRC" \
    --buildtype=release -Dprefix=/usr -Dstrip=true $XWAYLAND_ARG

echo "[mango] compiling"
meson compile -C "$SRC/build"

BIN="$SRC/build/mango"
[ -x "$BIN" ] || { echo "[mango] ERROR: $BIN was not produced" >&2; exit 1; }
file "$BIN"

mkdir -p "$OUT"
install -m755 "$BIN" "$OUT/mango"
echo "[mango] wrote $OUT/mango: $(ls -l "$OUT/mango" | awk '{print $5}') bytes"
