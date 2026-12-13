#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# TinyAlpine Wayland session — no systemd, no logind, no display manager.
#
# Starts MangoWC, then the tiny-panel layer-shell bar. The launcher is started
# on demand by MangoWC's SUPER+d binding (set TINYALPINE_PRELOAD_LAUNCHER=1 to
# keep a resident instance instead). Run from a tty, from PID 1 or from a
# simple getty; this script only needs a writable XDG_RUNTIME_DIR.
#
# Environment overrides:
#   MANGO_BIN, MANGO_CONFIG, PANEL_BIN, PANEL_CONFIG,
#   LAUNCHER_BIN, LAUNCHER_CONFIG, TINYALPINE_LOG_DIR,
#   TINYALPINE_PRELOAD_LAUNCHER=1

set -eu

umask 077

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

MANGO_BIN=${MANGO_BIN:-mango}
MANGO_CONFIG=${MANGO_CONFIG:-/etc/tinyalpine/mango/config.conf}
PANEL_BIN=${PANEL_BIN:-tiny-panel}
PANEL_CONFIG=${PANEL_CONFIG:-/etc/tinyalpine/desktop.conf}
LAUNCHER_BIN=${LAUNCHER_BIN:-tiny-launcher}
LAUNCHER_CONFIG=${LAUNCHER_CONFIG:-/etc/tinyalpine/launcher.conf}
TINYALPINE_PRELOAD_LAUNCHER=${TINYALPINE_PRELOAD_LAUNCHER:-0}

PATH=${PATH:-/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin}
export PATH

if [ ! -f "$MANGO_CONFIG" ]; then
    for candidate in \
        "$script_dir/mangowc/config.conf" \
        "${XDG_CONFIG_HOME:-$HOME/.config}/mango/config.conf" \
        /etc/mango/config.conf
    do
        if [ -f "$candidate" ]; then
            MANGO_CONFIG=$candidate
            break
        fi
    done
fi
if [ -f "$script_dir/tinyalpine-desktop.conf" ] && [ ! -f "$PANEL_CONFIG" ]; then
    PANEL_CONFIG=$script_dir/tinyalpine-desktop.conf
fi
if [ -f "$script_dir/tinyalpine-launcher.conf" ] && [ ! -f "$LAUNCHER_CONFIG" ]; then
    LAUNCHER_CONFIG=$script_dir/tinyalpine-launcher.conf
fi

if ! command -v "$MANGO_BIN" >/dev/null 2>&1; then
    echo "tinyalpine-session: no se encontró el compositor: $MANGO_BIN" >&2
    exit 1
fi
if ! command -v "$PANEL_BIN" >/dev/null 2>&1; then
    echo "tinyalpine-session: no se encontró el panel: $PANEL_BIN" >&2
    exit 1
fi
if ! command -v "$LAUNCHER_BIN" >/dev/null 2>&1; then
    echo "tinyalpine-session: aviso: launcher ausente: $LAUNCHER_BIN" >&2
fi

if [ -z "${XDG_RUNTIME_DIR:-}" ] || [ ! -d "${XDG_RUNTIME_DIR}" ]; then
    XDG_RUNTIME_DIR="/run/user/$(id -u)"
    mkdir -p "$XDG_RUNTIME_DIR"
    chmod 700 "$XDG_RUNTIME_DIR"
fi
export XDG_RUNTIME_DIR

log_dir=${TINYALPINE_LOG_DIR:-/var/log/tinyalpine}
if ! mkdir -p "$log_dir" 2>/dev/null || [ ! -w "$log_dir" ]; then
    log_dir="$XDG_RUNTIME_DIR/tinyalpine"
    mkdir -p "$log_dir"
fi
session_log="$log_dir/session.log"
exec >>"$session_log" 2>&1

echo "--- tinyalpine-session $(date -u '+%Y-%m-%dT%H:%M:%SZ') ---"
echo "config=$MANGO_CONFIG panel=$PANEL_CONFIG launcher=$LAUNCHER_CONFIG"

export XDG_SESSION_TYPE=wayland
export XDG_CURRENT_DESKTOP=MangoWC
export XDG_SESSION_DESKTOP=mango
export XDG_SESSION_CLASS=user
export MOZ_ENABLE_WAYLAND=1
export QT_QPA_PLATFORM=wayland
export SDL_VIDEODRIVER=wayland
export GDK_BACKEND=wayland
export XKB_DEFAULT_LAYOUT=${XKB_DEFAULT_LAYOUT:-us}
export XCURSOR_SIZE=${XCURSOR_SIZE:-16}

panel_pid=
launcher_pid=

cleanup() {
    if [ -n "$launcher_pid" ] && kill -0 "$launcher_pid" 2>/dev/null; then
        kill "$launcher_pid" 2>/dev/null || true
    fi
    if [ -n "$panel_pid" ] && kill -0 "$panel_pid" 2>/dev/null; then
        kill "$panel_pid" 2>/dev/null || true
        wait "$panel_pid" 2>/dev/null || true
    fi
}
trap cleanup EXIT INT TERM

before_sockets=$(ls "$XDG_RUNTIME_DIR"/wayland-* 2>/dev/null || true)

"$MANGO_BIN" -c "$MANGO_CONFIG" &
mango_pid=$!

# Wait for the compositor to publish its Wayland socket. MangoWC sets
# WAYLAND_DISPLAY for its own children, but this shell needs it explicitly
# to start the panel.
WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-}
attempt=0
while [ -z "$WAYLAND_DISPLAY" ] && [ "$attempt" -lt 100 ]; do
    if ! kill -0 "$mango_pid" 2>/dev/null; then
        echo "tinyalpine-session: el compositor terminó durante el arranque" >&2
        exit 1
    fi
    for socket in "$XDG_RUNTIME_DIR"/wayland-*; do
        [ -S "$socket" ] || continue
        case "$before_sockets" in
            *"$socket"*) continue ;;
        esac
        WAYLAND_DISPLAY=${socket##*/}
        break
    done
    if [ -z "$WAYLAND_DISPLAY" ]; then
        attempt=$((attempt + 1))
        sleep 0.1
    fi
done
if [ -z "$WAYLAND_DISPLAY" ]; then
    WAYLAND_DISPLAY=wayland-0
fi
export WAYLAND_DISPLAY
echo "WAYLAND_DISPLAY=$WAYLAND_DISPLAY"

"$PANEL_BIN" --config "$PANEL_CONFIG" &
panel_pid=$!

if [ "$TINYALPINE_PRELOAD_LAUNCHER" = "1" ]; then
    if command -v "$LAUNCHER_BIN" >/dev/null 2>&1; then
        "$LAUNCHER_BIN" --config "$LAUNCHER_CONFIG" &
        launcher_pid=$!
    fi
fi

wait "$mango_pid" || status=$?
status=${status:-0}
echo "tinyalpine-session: compositor terminó con estado $status"
exit "$status"
