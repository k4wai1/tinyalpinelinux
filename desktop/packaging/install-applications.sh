#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Install the TinyAlpine system TUI launchers. The entries invoke the
# core-rs binaries inside `foot -e`; this script does not build them.
# Run as root from the repository root.
#
#   desktop/packaging/install-applications.sh
#
# DESTDIR is honoured for image builds. `tiny-launcher` scans
# /etc/tinyalpine/applications before XDG_DATA_DIRS.

set -eu

src=$(CDPATH= cd -- "$(dirname "$0")/../applications" && pwd -P)
dest=${DESTDIR:-}/etc/tinyalpine/applications

if [ ! -d "$src" ]; then
    echo "install-applications: no existe $src" >&2
    exit 1
fi

install -d "$dest"
for entry in tiny-apk tiny-persist tiny-net tiny-sys; do
    install -m 0644 "$src/$entry.desktop" "$dest/$entry.desktop"
done

echo "install-applications: entradas instaladas en $dest"
