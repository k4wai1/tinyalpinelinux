#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Install the TinyAlpine visual identity without modifying assets/.
# Run as root from the repository root after `cargo build --release`.
#
# The canonical SVG stays in assets/icon.svg; this script copies it into the
# hicolor icon theme and optionally rasterises it if rsvg-convert is present.

set -eu

src=${1:-assets/icon.svg}
icons=${DESTDIR:-}/usr/share/icons/hicolor
apps=${DESTDIR:-}/usr/share/applications
prefix=${PREFIX:-/usr}

if [ ! -f "$src" ]; then
    echo "install-icon: no existe $src" >&2
    exit 1
fi

install -d "$icons/scalable/apps" "$icons/128x128/apps" "$apps"
install -m 0644 "$src" "$icons/scalable/apps/tinyalpine.svg"
install -m 0644 "$(dirname "$0")/../packaging/tinyalpine-launcher.desktop" \
    "$apps/tinyalpine-launcher.desktop"

if command -v rsvg-convert >/dev/null 2>&1; then
    rsvg-convert -w 128 -h 128 "$src" >"$icons/128x128/apps/tinyalpine.png"
fi

echo "install-icon: icono instalado en $icons"
echo "install-icon: recuerda ejecutar 'gtk-update-icon-cache' si tu entorno lo usa"
