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
    alpine-baselayout busybox-static musl alpine-keys kmod \
    alsa-utils alsa-ucm-conf sof-firmware \
    foot htop btop runit seatd xkeyboard-config fontconfig ttf-dejavu util-linux \
    iw wpa_supplicant wireless-regdb iproute2 \
    squashfs-tools ca-certificates curl \
    wlroots0.20 scenefx libinput eudev libinput-udev \
    pango cairo mesa mesa-egl mesa-gbm \
    libxkbcommon pixman libdrm pcre2 cjson libdisplay-info libliftoff \
    eudev-libs >/dev/null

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
for bin in /usr/bin/foot /usr/bin/htop /usr/bin/btop /usr/sbin/iw \
           /sbin/wpa_supplicant /usr/bin/mksquashfs /usr/sbin/runsvdir \
           /usr/sbin/sv /usr/bin/curl /sbin/ip /usr/sbin/update-ca-certificates \
           /usr/bin/aplay /usr/bin/amixer /usr/sbin/alsactl; do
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
for b in tiny-sys tiny-persist tiny-apk tiny-net; do
    install -m755 "$CORE/$b" "$GR/usr/sbin/$b"
done
for b in tiny-launcher tiny-panel; do
    install -m755 "$DESK/$b" "$GR/usr/bin/$b"
done
# MangoWC is mandatory: fail closed instead of shipping a non-functional stub.
# CI downloads the real binary built by .github/workflows/build-artifacts.yml
# (job `mango`) and passes it through build-unified-iso.sh --mango.
MANGO_SRC=${TINYALPINE_MANGO:-$W/mango-build/mango}
if [ ! -x "$MANGO_SRC" ]; then
    echo "[guest] ERROR: mango binary not found or not executable: $MANGO_SRC" >&2
    echo "[guest] build it with scripts/sprint8/build-mango.sh or pass --mango FILE" >&2
    exit 1
fi
install -m755 "$MANGO_SRC" "$GR/usr/bin/mango"

echo "[guest] overlay"
cp -a "$W/rootfs-overlay/." "$GR/"
chmod 755 "$GR/etc/tinyalpine/rc.init" "$GR/usr/bin/tinyalpine-session"

# Kernel modules for hardware hotplug at runtime (Wi-Fi drivers, firmware
# helpers...). init-media.sh already loads what the initramfs carries; here the
# full module tree lands in /lib/modules/$(uname -r) so busybox modprobe can
# resolve modules.alias/modules.dep after switch_root. .ko.zst is decompressed
# because modprobe/insmod cannot read zstd-compressed modules.
MODULES_SRC=${TINYALPINE_MODULES_DIR:-}
if [ -n "$MODULES_SRC" ] && [ -d "$MODULES_SRC" ]; then
    ver_dir=$(find "$MODULES_SRC" -mindepth 1 -maxdepth 1 -type d | head -1 | sed 's#.*/##')
    if [ -n "$ver_dir" ]; then
        dest_root="$GR/lib/modules/$ver_dir"
        mkdir -p "$dest_root"
        ( cd "$MODULES_SRC/$ver_dir" && find . -type f ) | while read -r rel; do
            src="$MODULES_SRC/$ver_dir/$rel"
            case "$rel" in
                *.ko.zst)
                    dst="$dest_root/${rel%.zst}"
                    mkdir -p "$(dirname "$dst")"
                    zstd -dc "$src" > "$dst" 2>/dev/null || true ;;
                *.ko|modules.dep|modules.alias|modules.builtin|modules.order|modules.devname|modules.softdep)
                    dst="$dest_root/$rel"
                    mkdir -p "$(dirname "$dst")"
                    cp "$src" "$dst" ;;
            esac
        done
        echo "[guest] kernel modules: $(find "$dest_root" -name '*.ko' | wc -l) modules in /lib/modules/$ver_dir"
    fi
fi

echo "[guest] busybox applets"
if [ -f "$GR/bin/busybox.static" ]; then
    cp "$GR/bin/busybox.static" "$GR/bin/busybox"
elif [ -f /bin/busybox.static ]; then
    cp /bin/busybox.static "$GR/bin/busybox"
else
    cp /bin/busybox "$GR/bin/busybox"
fi
chmod 755 "$GR/bin/busybox"
# modprobe-ta is the on-demand loader that honours the exclusions; install it
# as /sbin/modprobe so every caller goes through it (it execs busybox modprobe).
if [ -x "$GR/sbin/modprobe-ta" ]; then
    if [ -e "$GR/sbin/modprobe" ] || [ -L "$GR/sbin/modprobe" ]; then
        mv "$GR/sbin/modprobe" "$GR/sbin/modprobe.kmod" 2>/dev/null || true
    fi
    ln -sfn modprobe-ta "$GR/sbin/modprobe"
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
