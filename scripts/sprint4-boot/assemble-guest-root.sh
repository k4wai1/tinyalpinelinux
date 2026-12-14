#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# assemble-guest-root.sh - reference recipe for the TinyAlpine Sprint 4 guest
# root that is squashed into root.sqfs (and therefore into the medium ISO).
#
# Run inside an Alpine 3.22 environment (chroot or `docker run alpine:3.22`)
# with network access to dl-cdn.alpinelinux.org. It mirrors the Docker/`apk
# --root` flow used to build the verified guest root; it is committed for
# reproducibility and was not re-run end-to-end after being written.
#
# Environment:
#   TINYALPINE_SPRINT4     work dir (default /work)
#   TINYALPINE_GUEST_ROOT  target root (default $TINYALPINE_SPRINT4/guest-root)
set -eu
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
# shellcheck source=lib-guard.sh
. "$SCRIPT_DIR/lib-guard.sh"
W=${TINYALPINE_SPRINT4:-/work}
GR=${TINYALPINE_GUEST_ROOT:-$W/guest-root}
CORE=${TINYALPINE_CORE_DIR:-$W/target-core/x86_64-unknown-linux-musl/release}
DESK=${TINYALPINE_DESKTOP_DIR:-$W/target-desktop/x86_64-unknown-linux-musl/release}
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
REPOS="--repository https://dl-cdn.alpinelinux.org/alpine/v3.22/main \
--repository https://dl-cdn.alpinelinux.org/alpine/v3.22/community \
--repository https://dl-cdn.alpinelinux.org/alpine/edge/main \
--repository https://dl-cdn.alpinelinux.org/alpine/edge/community"

if ! ta_guard_rm_root "$GR"; then
    echo "[guest] refusing unsafe TINYALPINE_GUEST_ROOT: $GR" >&2
    exit 1
fi
rm -rf -- "$GR"
mkdir -p "$GR"
echo "[guest] installing packages"
# eudev + libinput-udev are required so wlroots' libinput backend can enumerate
# /dev/input devices; without a running udevd libinput sees none.
apk --root "$GR" --initdb --arch x86_64 --keys-dir /etc/apk/keys --no-scripts \
    $REPOS add --no-cache \
    alpine-baselayout busybox-static musl \
    foot seatd xkeyboard-config fontconfig ttf-dejavu util-linux \
    wlroots0.20 scenefx libinput eudev libinput-udev \
    pango cairo mesa mesa-egl mesa-gbm \
    libxkbcommon pixman libdrm pcre2 cjson libdisplay-info libliftoff \
    eudev-libs >/dev/null

# libinput only enumerates /dev/input when the udev database exists, which
# needs a running udevd. Fail closed if the package did not land where the
# session launcher expects it; also provide a /sbin/udevd symlink for any
# alternative location so rc.init's candidate list finds it.
if [ ! -x "$GR/sbin/udevd" ]; then
    udevd_path=
    for candidate in /usr/sbin/udevd /lib/udev/udevd /usr/lib/udev/udevd /bin/udevd; do
        if [ -x "$GR$candidate" ]; then
            udevd_path=$candidate
            break
        fi
    done
    if [ -n "$udevd_path" ]; then
        mkdir -p "$GR/sbin"
        ln -sfn "$udevd_path" "$GR/sbin/udevd"
        echo "[guest] linked /sbin/udevd -> $udevd_path"
    else
        echo "[guest] ERROR: eudev did not install a udevd binary" >&2
        exit 1
    fi
fi
echo "[guest] udevd: $(ls -l "$GR/sbin/udevd" | sed "s#$GR##")"
for candidate in /bin/udevadm /usr/bin/udevadm /sbin/udevadm; do
    [ -x "$GR$candidate" ] && { echo "[guest] udevadm: $candidate"; break; }
done

echo "[guest] TinyAlpine binaries"
install -d "$GR/sbin" "$GR/usr/sbin" "$GR/usr/bin" "$GR/usr/lib/tinyalpine"
install -m755 "$CORE/init" "$GR/sbin/init"
for b in tiny-sys tiny-persist tiny-apk tiny-net; do
    install -m755 "$CORE/$b" "$GR/usr/sbin/$b"
done
for b in tiny-launcher tiny-panel; do
    install -m755 "$DESK/$b" "$GR/usr/bin/$b"
done
MANGO_SRC=${TINYALPINE_MANGO:-$W/mango-build/mango}
if [ -x "$MANGO_SRC" ]; then
    install -m755 "$MANGO_SRC" "$GR/usr/bin/mango"
elif [ "${TINYALPINE_ALLOW_NO_MANGO:-0}" = "1" ]; then
    echo "[guest] WARN: mango binary missing ($MANGO_SRC); installing a stub"
    {
        echo '#!/bin/sh'
        echo 'echo "mango was not built into this CI image" >&2'
        echo 'exit 1'
    } > "$GR/usr/bin/mango"
    chmod 755 "$GR/usr/bin/mango"
else
    echo "[guest] ERROR: mango binary not found: $MANGO_SRC" >&2
    echo "[guest] set TINYALPINE_MANGO or TINYALPINE_ALLOW_NO_MANGO=1" >&2
    exit 1
fi

echo "[guest] overlay"
cp -a "$W/rootfs-overlay/." "$GR/"
chmod 755 "$GR/etc/tinyalpine/rc.init" "$GR/usr/bin/tinyalpine-session"

echo "[guest] busybox applets"
if [ -f "$GR/bin/busybox.static" ]; then
    cp "$GR/bin/busybox.static" "$GR/bin/busybox"
elif [ -f /bin/busybox.static ]; then
    cp /bin/busybox.static "$GR/bin/busybox"
else
    cp /bin/busybox "$GR/bin/busybox"
fi
chmod 755 "$GR/bin/busybox"
# Create applets as *relative* symlinks. `busybox --install -s "$GR/bin"`
# would bake the host path into the link target, which does not exist inside
# the guest root (all applets would disappear after boot).
if [ -x "$GR/bin/busybox" ]; then
    for applet in $("$GR/bin/busybox" --list 2>/dev/null); do
        [ "$applet" = busybox ] && continue
        ln -sfn busybox "$GR/bin/$applet"
    done
fi
ln -sfn busybox "$GR/bin/sh"

echo "[guest] filesystem skeleton"
mkdir -p "$GR/dev" "$GR/proc" "$GR/sys" "$GR/tmp" "$GR/run" "$GR/mnt/test" \
         "$GR/newroot" "$GR/var/log" "$GR/var/cache" "$GR/var/lib" "$GR/root" "$GR/home"
chmod 1777 "$GR/tmp"
ln -sfn /run "$GR/var/run" 2>/dev/null || true
[ -e "$GR/etc/mtab" ] || ln -sfn /proc/mounts "$GR/etc/mtab"
grep -q '^seatd:' "$GR/etc/group" 2>/dev/null || echo 'seatd:x:100:' >> "$GR/etc/group"
grep -q '^seatd:' "$GR/etc/passwd" 2>/dev/null || \
    echo 'seatd:x:100:100:seatd:/var/lib/seatd:/sbin/nologin' >> "$GR/etc/passwd"
mkdir -p "$GR/var/lib/seatd"
chown 100:100 "$GR/var/lib/seatd" 2>/dev/null || true

echo "[guest] done: $(du -sh "$GR" | cut -f1)"
