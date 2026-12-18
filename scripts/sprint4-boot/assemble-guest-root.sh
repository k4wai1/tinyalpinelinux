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
# TinyAlpine has two guest profiles:
#   server  - headless: no compositor, no graphics/audio stack, no MangoWC.
#          Just what boots, brings up the network and serves SSH.
#   desktop - the full Wayland stack (MangoWC, foot, mesa, ALSA...).
GUEST_MODE=${TINYALPINE_MODE:-}
if [ -z "$GUEST_MODE" ] && [ -f "$W/mode" ]; then
    GUEST_MODE=$(head -1 "$W/mode")
fi
GUEST_MODE=${GUEST_MODE:-desktop}

if [ "$GUEST_MODE" = "server" ]; then
    # The server profile needs nothing from edge (no wlroots/scenefx); staying
    # on stable v3.22 keeps the firmware packages that still ship iwlwifi-105
    # for the Intel Centrino Wireless-N 105 of the reference laptop.
    REPOS="--repository https://dl-cdn.alpinelinux.org/alpine/v3.22/main \
--repository https://dl-cdn.alpinelinux.org/alpine/v3.22/community"
    SERVER_PKGS="alpine-baselayout busybox-static musl alpine-keys kmod \
        dropbear runit iw wpa_supplicant wireless-regdb iproute2 \
        squashfs-tools ca-certificates curl eudev util-linux \
        linux-firmware-rtl_nic"
    # shellcheck disable=SC2086
    apk --root "$GR" --initdb --arch x86_64 --keys-dir /etc/apk/keys --no-scripts \
        $REPOS add --no-cache $SERVER_PKGS >/dev/null
else
# eudev + libinput-udev are required so wlroots' libinput backend can enumerate
# /dev/input devices; without a running udevd libinput sees none.
apk --root "$GR" --initdb --arch x86_64 --keys-dir /etc/apk/keys --no-scripts \
    $REPOS add --no-cache \
    alpine-baselayout busybox-static musl alpine-keys kmod \
    dropbear \
    alsa-utils alsa-ucm-conf sof-firmware \
    foot htop btop runit seatd xkeyboard-config fontconfig ttf-dejavu util-linux \
    iw wpa_supplicant wireless-regdb iproute2 \
    squashfs-tools ca-certificates curl \
    wlroots0.20 scenefx libinput eudev libinput-udev \
    pango cairo mesa mesa-egl mesa-gbm \
    libxkbcommon pixman libdrm pcre2 cjson libdisplay-info libliftoff \
    eudev-libs >/dev/null
fi

# Preconfigure the guest's own package sources: stable v3.22 main+community.
# Edge stays commented so a runtime `apk add` cannot pull an incompatible
# userspace; the build-time $REPOS above may still reach edge for wlroots/
# scenefx, but the resulting guest root advertises only stable repositories.
mkdir -p "$GR/etc/apk"
cat > "$GR/etc/apk/repositories" <<'EOF'
https://dl-cdn.alpinelinux.org/alpine/v3.22/main
https://dl-cdn.alpinelinux.org/alpine/v3.22/community
# https://dl-cdn.alpinelinux.org/alpine/edge/main
# https://dl-cdn.alpinelinux.org/alpine/edge/community
EOF

# Fail closed if a package resolved to a stub or landed somewhere unexpected:
# every tool the Sprint 8 desktop/network stack calls must be a real executable.
# runit ships its tools in /usr/sbin (runsvdir, sv, runsv...), so link them into
# /sbin as well for scripts that expect the classic runit paths.
echo "[guest] verifying required binaries"
mkdir -p "$GR/sbin"
for tool in runsvdir sv runsv; do
    if [ -x "$GR/usr/sbin/$tool" ] && [ ! -e "$GR/sbin/$tool" ]; then
        ln -sfn "/usr/sbin/$tool" "$GR/sbin/$tool"
    fi
done
missing=
if [ "$GUEST_MODE" = "server" ]; then
    REQUIRED_BINS="/usr/sbin/iw /sbin/wpa_supplicant /usr/sbin/runsvdir \
           /usr/sbin/sv /usr/bin/curl /sbin/ip /usr/sbin/update-ca-certificates \
           /usr/sbin/dropbear /usr/bin/dropbearkey"
else
    REQUIRED_BINS="/usr/bin/foot /usr/bin/htop /usr/bin/btop /usr/sbin/iw \
           /sbin/wpa_supplicant /usr/bin/mksquashfs /usr/sbin/runsvdir \
           /usr/sbin/sv /usr/bin/curl /sbin/ip /usr/sbin/update-ca-certificates \
           /usr/bin/aplay /usr/bin/amixer /usr/sbin/alsactl /usr/sbin/dropbear \
           /usr/bin/dropbearkey"
fi
for bin in $REQUIRED_BINS; do
    if [ ! -x "$GR$bin" ]; then
        echo "[guest] ERROR: missing executable: $bin" >&2
        missing=1
    fi
done
if [ ! -f "$GR/etc/ssl/certs/ca-certificates.crt" ]; then
    echo "[guest] ERROR: missing ca-certificates bundle" >&2
    missing=1
fi
if [ -n "$missing" ]; then
    exit 1
fi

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
for b in tiny-sys tiny-persist tiny-apk tiny-net tiny-mod-trigger; do
    install -m755 "$CORE/$b" "$GR/usr/sbin/$b"
done
if [ "$GUEST_MODE" != "server" ]; then
    for b in tiny-launcher tiny-panel; do
        install -m755 "$DESK/$b" "$GR/usr/bin/$b"
    done
fi
# MangoWC is mandatory: fail closed instead of shipping a non-functional stub.
# CI downloads the real binary built by .github/workflows/build-artifacts.yml
# (job `mango`) and passes it through build-unified-iso.sh --mango.
MANGO_SRC=${TINYALPINE_MANGO:-$W/mango-build/mango}
if [ "$GUEST_MODE" = "server" ]; then
    echo "[guest] server profile: no MangoWC/desktop binaries"
elif [ ! -x "$MANGO_SRC" ]; then
    echo "[guest] ERROR: mango binary not found or not executable: $MANGO_SRC" >&2
    echo "[guest] build it with scripts/sprint8/build-mango.sh or pass --mango FILE" >&2
    exit 1
else
    install -m755 "$MANGO_SRC" "$GR/usr/bin/mango"
fi

echo "[guest] overlay"
cp -a "$W/rootfs-overlay/." "$GR/"
chmod 755 "$GR/etc/tinyalpine/rc.init"
[ -e "$GR/usr/bin/tinyalpine-session" ] && chmod 755 "$GR/usr/bin/tinyalpine-session" || true

# Kernel modules travel in all-modules.sqfs (built by build-unified-iso.sh and
# linked into /lib/modules/<ver> at boot), not inside root.sqfs, so they are not
# duplicated here.

echo "[guest] busybox applets"
if [ -f "$GR/bin/busybox.static" ]; then
    cp "$GR/bin/busybox.static" "$GR/bin/busybox"
elif [ -f /bin/busybox.static ]; then
    cp /bin/busybox.static "$GR/bin/busybox"
else
    cp /bin/busybox "$GR/bin/busybox"
fi
chmod 755 "$GR/bin/busybox"
# modprobe: every public path must go through modprobe-ta so the exclusion
# rules cannot be bypassed. The real kmod binary lives in a private path
# (/usr/lib/kmod-impl/modprobe) that only the wrapper calls; kmod picks its
# subcommand from argv[0], hence the exact name.
#   /sbin/modprobe      -> modprobe-ta   (PATH lookup)
#   /usr/lib/kmod/modprobe -> modprobe-ta (legacy path used by older images)
#   /bin/modprobe       -> modprobe-ta   (BusyBox applet link replaced)
# Kernel modules are zstd-compressed and kmod is built with +ZSTD.
if [ -x "$GR/sbin/modprobe-ta" ]; then
    mkdir -p "$GR/usr/lib/kmod-impl" "$GR/usr/lib/kmod"
    ln -sfn /bin/kmod "$GR/usr/lib/kmod-impl/modprobe"
    ln -sfn /bin/kmod "$GR/usr/lib/kmod-impl/modinfo"
    if [ -e "$GR/sbin/modprobe" ] && [ ! -L "$GR/sbin/modprobe" ]; then
        mv "$GR/sbin/modprobe" "$GR/sbin/modprobe.upstream" 2>/dev/null || true
    fi
    ln -sfn modprobe-ta "$GR/sbin/modprobe"
    ln -sfn ../../sbin/modprobe-ta "$GR/usr/lib/kmod/modprobe"
    [ -e "$GR/bin/modprobe" ] && rm -f "$GR/bin/modprobe"
    ln -sfn ../sbin/modprobe-ta "$GR/bin/modprobe"
fi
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
