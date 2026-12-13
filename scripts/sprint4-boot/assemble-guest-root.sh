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
CORE=$W/target-core/x86_64-unknown-linux-musl/release
DESK=$W/target-desktop/x86_64-unknown-linux-musl/release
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
    libxkbcommon pixman libdrm pcre2 cjson libdisplay-info libliftoff \
    eudev-libs >/dev/null

echo "[guest] TinyAlpine binaries"
install -d "$GR/sbin" "$GR/usr/sbin" "$GR/usr/bin" "$GR/usr/lib/tinyalpine"
install -m755 "$CORE/init" "$GR/sbin/init"
for b in tiny-sys tiny-persist tiny-apk tiny-net; do
    install -m755 "$CORE/$b" "$GR/usr/sbin/$b"
done
for b in tiny-launcher tiny-panel; do
    install -m755 "$DESK/$b" "$GR/usr/bin/$b"
done
install -m755 "$W/mango-build/mango" "$GR/usr/bin/mango"

echo "[guest] overlay"
cp -a "$W/rootfs-overlay/." "$GR/"
chmod 755 "$GR/etc/tinyalpine/rc.init" "$GR/usr/bin/tinyalpine-session"

echo "[guest] busybox applets"
if [ -f "$GR/bin/busybox.static" ]; then
    cp "$GR/bin/busybox.static" "$GR/bin/busybox"
else
    cp /bin/busybox.static "$GR/bin/busybox"
fi
"$GR/bin/busybox" --install -s "$GR/bin" >/dev/null 2>&1 || true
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
