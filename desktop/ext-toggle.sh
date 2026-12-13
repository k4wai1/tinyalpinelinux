#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# ext-toggle — attach or detach a prebuilt SquashFS extension at runtime.
#
#   ext-toggle <id> <on|off> <image.sqfs>
#
# This is the default hook invoked by tiny-panel in extension_mode=list.
# It mounts read-only under /run/tinyalpine/lower/<id> so tools can inspect or
# use it immediately. IMPORTANT: a lowerdir already used by the boot overlay
# cannot be changed live; init applies the enabled list from
# /etc/tinyalpine/extensions.conf at the next boot. This hook never copies
# extension contents into RAM.
#
# Requires root and losetup/mount (BusyBox or util-linux). No systemd.

set -eu

if [ "$#" -ne 3 ]; then
    echo "uso: $0 <id> <on|off> <imagen.sqfs>" >&2
    exit 2
fi

id=$1
state=$2
image=$3
base=/run/tinyalpine/lower
point=$base/$id
loopfile=$base/.$id.loop

case "$id" in
    *[!A-Za-z0-9._-]*|'')
        echo "ext-toggle: id inválido: $id" >&2
        exit 2
        ;;
esac

if [ "$(id -u)" -ne 0 ]; then
    echo "ext-toggle: se requiere root" >&2
    exit 1
fi

case "$state" in
    off)
        if mountpoint -q "$point" 2>/dev/null; then
            umount "$point"
        fi
        if [ -f "$loopfile" ]; then
            losetup -d "$(cat "$loopfile")" 2>/dev/null || true
            rm -f "$loopfile"
        fi
        rmdir "$point" 2>/dev/null || true
        echo "ext-toggle: $id desactivada"
        ;;
    on)
        if [ ! -f "$image" ]; then
            echo "ext-toggle: imagen no encontrada: $image" >&2
            exit 1
        fi
        mkdir -p "$point"
        if mountpoint -q "$point" 2>/dev/null; then
            echo "ext-toggle: $id ya estaba montada"
            exit 0
        fi
        loop=$(losetup -f --show -r "$image")
        printf '%s\n' "$loop" >"$loopfile"
        if ! mount -t squashfs -o ro,nosuid,nodev "$loop" "$point"; then
            losetup -d "$loop" 2>/dev/null || true
            rm -f "$loopfile"
            rmdir "$point" 2>/dev/null || true
            echo "ext-toggle: fallo al montar $image" >&2
            exit 1
        fi
        echo "ext-toggle: $id activa en $point (aplicada al próximo arranque)"
        ;;
    *)
        echo "ext-toggle: estado inválido: $state (usa on|off)" >&2
        exit 2
        ;;
esac
